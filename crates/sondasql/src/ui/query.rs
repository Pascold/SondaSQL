//! Query tab: an SQL editor with highlighting and line numbers, running all
//! statements, the selection or the statement under the cursor, and the
//! results of every statement.

use std::time::{Duration, Instant};

use egui::text::{CCursor, CCursorRange, LayoutJob, TextFormat};
use egui::{Color32, Key, Modifiers, RichText};
use sondasql_core::QueryOutcome;

use crate::i18n::{t, tf};
use sondasql_core::sql::complete::{self, Names, Suggestions};
use sondasql_core::sql::split::{self, Statement};
use sondasql_core::sql::tokens::{tokenize, TokenKind};
use sondasql_core::worker::{ConnId, RequestId};

use super::grid::{self, GridState};
use super::theme;

/// Most rows kept of one result; the rest is counted, not stored.
pub const MAX_QUERY_ROWS: usize = 100_000;

/// What to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunMode {
    /// Every statement (F9).
    All,
    /// The selected text, or the current statement without a selection
    /// (Ctrl+F9).
    Selection,
    /// The statement under the cursor (Ctrl+Enter).
    Current,
}

/// What the Query tab asks for while it is drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueryRequest {
    Run(RunMode),
    Cancel,
    /// Open the export window with result number `k` (counted from 0).
    Export(usize),
    OpenHistory,
    /// Load the table and column names of a database for completion.
    LoadNames(String),
}

/// A statement as it is sent, with the editor line it starts on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunStatement {
    pub text: String,
    /// Editor line, counted from 0.
    pub line: usize,
}

/// A finished statement.
pub struct DoneStatement {
    pub index: usize,
    pub outcomes: Vec<QueryOutcome>,
    pub elapsed: Duration,
}

/// Why a run stopped early.
pub struct RunError {
    /// Editor line of the error, counted from 0.
    pub line: usize,
    pub message: String,
}

/// One press of Run and what came back.
pub struct QueryRun {
    pub request: RequestId,
    pub database: Option<String>,
    pub statements: Vec<RunStatement>,
    pub done: Vec<DoneStatement>,
    pub error: Option<RunError>,
    pub running: bool,
    pub cancel_requested: bool,
    pub cancelled: bool,
    pub cancel_error: Option<String>,
    started: Instant,
    finished: Option<Duration>,
    grids: Vec<GridState>,
}

/// Which result is shown below the editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResultTab {
    Rows(usize),
    Messages,
}

/// The query editor of one connection.
pub struct QueryEditor {
    pub conn: ConnId,
    pub text: String,
    /// Selected character range of the last frame (start, end).
    selection: (usize, usize),
    pub run: Option<QueryRun>,
    tab: ResultTab,
    /// Names for completion and the database they belong to.
    names: Option<(String, Names)>,
    /// The names asked for and not come yet.
    names_request: Option<(RequestId, String)>,
    /// The names are out of date and loaded again when shown.
    names_stale: bool,
    popup: Option<Popup>,
}

/// The completion list under the cursor.
struct Popup {
    suggestions: Suggestions,
    selected: usize,
    /// Opened with Ctrl+Space: stays open without a prefix.
    explicit: bool,
}

impl QueryRun {
    pub fn new(
        request: RequestId,
        database: Option<String>,
        statements: Vec<RunStatement>,
    ) -> Self {
        Self {
            request,
            database,
            statements,
            done: Vec::new(),
            error: None,
            running: true,
            cancel_requested: false,
            cancelled: false,
            cancel_error: None,
            started: Instant::now(),
            finished: None,
            grids: Vec::new(),
        }
    }

    /// Every result with rows: (statement, outcome) indices.
    fn row_results(&self) -> Vec<(usize, usize)> {
        self.done
            .iter()
            .enumerate()
            .flat_map(|(d, done)| {
                done.outcomes
                    .iter()
                    .enumerate()
                    .filter(|(_, outcome)| matches!(outcome, QueryOutcome::Rows { .. }))
                    .map(move |(o, _)| (d, o))
            })
            .collect()
    }
}

impl QueryEditor {
    pub fn new(conn: ConnId) -> Self {
        Self {
            conn,
            text: String::new(),
            selection: (0, 0),
            run: None,
            tab: ResultTab::Messages,
            names: None,
            names_request: None,
            names_stale: false,
            popup: None,
        }
    }

    pub fn is_running(&self) -> bool {
        self.run.as_ref().is_some_and(|run| run.running)
    }

    /// The statements `mode` runs, with their editor lines.
    pub fn statements(&self, mode: RunMode) -> Vec<RunStatement> {
        let (start, end) = (
            byte_index(&self.text, self.selection.0),
            byte_index(&self.text, self.selection.1),
        );
        let to_run = |statement: &Statement, line_offset: usize| RunStatement {
            text: statement.text.clone(),
            line: statement.line + line_offset,
        };
        match mode {
            RunMode::All => split::split(&self.text)
                .iter()
                .map(|s| to_run(s, 0))
                .collect(),
            RunMode::Selection if start < end => {
                let offset = self.text[..start].matches('\n').count();
                split::split(&self.text[start..end])
                    .iter()
                    .map(|s| to_run(s, offset))
                    .collect()
            }
            RunMode::Selection | RunMode::Current => {
                let statements = split::split(&self.text);
                split::statement_at(&statements, end)
                    .map(|s| to_run(s, 0))
                    .into_iter()
                    .collect()
            }
        }
    }

    /// A statement finished.
    pub fn statement_done(
        &mut self,
        request: RequestId,
        index: usize,
        result: Result<(Vec<QueryOutcome>, Duration), String>,
    ) {
        let Some(run) = self.run.as_mut().filter(|run| run.request == request) else {
            return;
        };
        match result {
            Ok((outcomes, elapsed)) => {
                let first_rows = run.row_results().is_empty();
                for outcome in &outcomes {
                    if matches!(outcome, QueryOutcome::Rows { .. }) {
                        run.grids.push(GridState::default());
                    }
                }
                let has_rows = outcomes
                    .iter()
                    .any(|o| matches!(o, QueryOutcome::Rows { .. }));
                run.done.push(DoneStatement {
                    index,
                    outcomes,
                    elapsed,
                });
                if first_rows && has_rows {
                    self.tab = ResultTab::Rows(0);
                }
            }
            Err(message) => {
                let base = run.statements.get(index).map_or(0, |s| s.line);
                let inner = split::error_line(&message).map_or(0, |line| line - 1);
                run.error = Some(RunError {
                    line: base + inner,
                    message,
                });
                if run.row_results().is_empty() {
                    self.tab = ResultTab::Messages;
                }
            }
        }
    }

    /// The run is over.
    pub fn finished(&mut self, request: RequestId, cancelled: bool) {
        if let Some(run) = self.run.as_mut().filter(|run| run.request == request) {
            run.running = false;
            run.cancelled = cancelled;
            run.finished = Some(run.started.elapsed());
        }
    }

    /// Adds `sql` as a statement at the end of the editor.
    pub fn append(&mut self, sql: &str) {
        if !self.text.is_empty() && !self.text.ends_with('\n') {
            self.text.push('\n');
        }
        let sql = sql.trim_end();
        self.text.push_str(sql);
        if !sql.ends_with(';') {
            self.text.push(';');
        }
        self.text.push('\n');
    }

    /// Result number `k` with rows of the last run, for exporting.
    pub fn result(&self, k: usize) -> Option<&sondasql_core::ResultSet> {
        let run = self.run.as_ref()?;
        let (d, o) = *run.row_results().get(k)?;
        match &run.done[d].outcomes[o] {
            QueryOutcome::Rows { rows, .. } => Some(rows),
            QueryOutcome::Affected { .. } => None,
        }
    }

    pub fn start(&mut self, run: QueryRun) {
        if run.statements.iter().any(|s| changes_names(&s.text)) {
            self.names_stale = true;
        }
        self.run = Some(run);
        self.tab = ResultTab::Messages;
    }

    /// Whether the names of `database` have to be loaded.
    fn wants_names(&self, database: &str) -> bool {
        let have = !self.names_stale && self.names.as_ref().is_some_and(|(d, _)| d == database);
        let asked = self
            .names_request
            .as_ref()
            .is_some_and(|(_, d)| d == database);
        !have && !asked
    }

    pub fn names_requested(&mut self, request: RequestId, database: &str) {
        self.names_request = Some((request, database.to_owned()));
        self.names_stale = false;
    }

    pub fn names_loaded(
        &mut self,
        request: RequestId,
        database: String,
        result: Result<Vec<(String, String)>, String>,
    ) {
        if self.names_request.as_ref().map(|(r, _)| *r) != Some(request) {
            return;
        }
        self.names_request = None;
        match result {
            Ok(columns) => self.names = Some((database, Names::from_columns(columns))),
            Err(error) => {
                tracing::warn!("cannot load names of {database} for completion: {error}");
                // Keywords still complete; the names are not asked for
                // again until F5.
                if self.names.as_ref().is_none_or(|(d, _)| *d != database) {
                    self.names = Some((database, Names::default()));
                }
            }
        }
    }

    /// F5: loads the names again.
    pub fn forget_names(&mut self) {
        self.names_stale = true;
    }

    fn names_of(&self, database: Option<&str>) -> Names {
        match (&self.names, database) {
            (Some((d, names)), Some(database)) if d == database => names.clone(),
            _ => Names::default(),
        }
    }

    /// Puts suggestion `index` in place of the word and moves the cursor
    /// after it.
    fn accept(&mut self, ctx: &egui::Context, index: usize) {
        let Some(popup) = self.popup.take() else {
            return;
        };
        let Some(item) = popup.suggestions.items.get(index) else {
            return;
        };
        let (text, cursor) = complete::apply(&self.text, &popup.suggestions, item);
        let chars = text[..cursor].chars().count();
        self.text = text;
        self.selection = (chars, chars);
        let id = text_id(self.conn);
        let mut state = egui::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(CCursorRange::one(CCursor::new(chars))));
        state.store(ctx, id);
        ctx.memory_mut(|memory| memory.request_focus(id));
    }
}

/// Whether a statement can add, rename or remove tables or columns.
fn changes_names(sql: &str) -> bool {
    let first = sql
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    matches!(first.as_str(), "CREATE" | "ALTER" | "DROP" | "RENAME")
}

/// Id of the editor's text field.
fn text_id(conn: ConnId) -> egui::Id {
    egui::Id::unique(("query-text", conn))
}

/// Byte offset of character `index` in `text`.
fn byte_index(text: &str, index: usize) -> usize {
    text.char_indices()
        .nth(index)
        .map_or(text.len(), |(b, _)| b)
}

/// Draws the Query tab; `database` is where statements run.
pub fn show(
    ui: &mut egui::Ui,
    editor: &mut QueryEditor,
    database: Option<&str>,
) -> Vec<QueryRequest> {
    let mut requests = Vec::new();
    let running = editor.is_running();
    if let Some(database) = database.filter(|d| editor.wants_names(d)) {
        requests.push(QueryRequest::LoadNames(database.to_owned()));
    }

    // The completion list takes its keys before anything else.
    let mut accept = None;
    let mut open = false;
    ui.input_mut(|input| {
        if let Some(popup) = editor.popup.as_mut() {
            let count = popup.suggestions.items.len();
            if input.consume_key(Modifiers::NONE, Key::Escape) {
                editor.popup = None;
            } else if input.consume_key(Modifiers::NONE, Key::ArrowDown) {
                popup.selected = (popup.selected + 1) % count;
            } else if input.consume_key(Modifiers::NONE, Key::ArrowUp) {
                popup.selected = (popup.selected + count - 1) % count;
            } else if input.consume_key(Modifiers::NONE, Key::Enter)
                || input.consume_key(Modifiers::NONE, Key::Tab)
            {
                accept = Some(popup.selected);
            }
        }
        if input.consume_key(Modifiers::COMMAND, Key::Space) {
            open = true;
        }
    });
    if let Some(index) = accept {
        editor.accept(ui.ctx(), index);
    }
    if open {
        let cursor = byte_index(&editor.text, editor.selection.1);
        let names = editor.names_of(database);
        editor.popup =
            complete::suggest(&editor.text, cursor, &names, true).map(|suggestions| Popup {
                suggestions,
                selected: 0,
                explicit: true,
            });
    }

    // The editor's shortcuts work while the tab is shown.
    ui.input_mut(|input| {
        if input.consume_key(Modifiers::COMMAND, Key::F9) {
            requests.push(QueryRequest::Run(RunMode::Selection));
        }
        if input.consume_key(Modifiers::NONE, Key::F9) {
            requests.push(QueryRequest::Run(RunMode::All));
        }
        if input.consume_key(Modifiers::COMMAND, Key::Enter) {
            requests.push(QueryRequest::Run(RunMode::Current));
        }
        if running && input.consume_key(Modifiers::NONE, Key::Escape) {
            requests.push(QueryRequest::Cancel);
        }
    });

    ui.horizontal_wrapped(|ui| {
        for (mode, key, shortcut) in [
            (RunMode::All, "query.run_all", "F9"),
            (RunMode::Selection, "query.run_selection", "Ctrl+F9"),
            (RunMode::Current, "query.run_current", "Ctrl+Enter"),
        ] {
            if ui
                .add_enabled(!running, egui::Button::new(t(key)))
                .on_hover_text(shortcut)
                .clicked()
            {
                requests.push(QueryRequest::Run(mode));
            }
        }
        let cancel_enabled = running && !editor.run.as_ref().is_some_and(|r| r.cancel_requested);
        if ui
            .add_enabled(cancel_enabled, egui::Button::new(t("query.cancel")))
            .on_hover_text("Esc")
            .clicked()
        {
            requests.push(QueryRequest::Cancel);
        }
        if ui
            .button(t("history.open"))
            .on_hover_text(t("history.open_hint"))
            .clicked()
        {
            requests.push(QueryRequest::OpenHistory);
        }
        ui.separator();
        let database = database.map_or_else(|| t("query.no_database").to_owned(), str::to_owned);
        ui.label(RichText::new(tf("query.database", &[("database", &database)])).weak());
    });

    egui::Panel::top(egui::Id::unique(("query-editor-panel", editor.conn)))
        .resizable(true)
        .default_size(260.0)
        .min_size(80.0)
        .show(ui, |ui| editor_area(ui, editor, database));
    egui::CentralPanel::default().show(ui, |ui| results(ui, editor, &mut requests));
    if editor.is_running() {
        // Keep the elapsed time ticking.
        ui.ctx().request_repaint_after(Duration::from_millis(200));
    }
    requests
}

fn editor_area(ui: &mut egui::Ui, editor: &mut QueryEditor, database: Option<&str>) {
    let dark = ui.visuals().dark_mode;
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    egui::ScrollArea::both()
        .id_salt(("query-editor", editor.conn))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.horizontal_top(|ui| {
                let lines = editor.text.split('\n').count();
                let width = lines.to_string().len();
                let numbers: Vec<String> = (1..=lines).map(|n| format!("{n:>width$}")).collect();
                ui.add(
                    egui::Label::new(
                        RichText::new(numbers.join("\n"))
                            .font(font.clone())
                            .color(ui.visuals().weak_text_color()),
                    )
                    .selectable(false),
                );
                let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, _wrap: f32| {
                    let job = highlight(text.as_str(), &font, ui.visuals().text_color(), dark);
                    ui.fonts_mut(|fonts| fonts.layout_job(job))
                };
                let output = egui::TextEdit::multiline(&mut editor.text)
                    .id(text_id(editor.conn))
                    .code_editor()
                    .frame(egui::Frame::NONE)
                    .margin(egui::Margin::ZERO)
                    .desired_width(f32::INFINITY)
                    .desired_rows(10)
                    .lock_focus(true)
                    .hint_text(t("query.hint"))
                    .layouter(&mut layouter)
                    .show(ui);
                if let Some(range) = output.cursor_range {
                    let sorted = range.as_sorted_char_range();
                    editor.selection = (sorted.start.0, sorted.end.0);
                }
                update_popup(editor, &output, database);
                completion_popup(ui, editor, &output);
            });
        });
}

/// Opens the completion list after `table.`, follows the typing while it
/// is open and closes it when the cursor leaves the word.
fn update_popup(
    editor: &mut QueryEditor,
    output: &egui::text_edit::TextEditOutput,
    database: Option<&str>,
) {
    let (start, end) = editor.selection;
    let cursor = byte_index(&editor.text, end);
    if start != end {
        editor.popup = None;
        return;
    }
    let explicit = editor.popup.as_ref().map(|p| p.explicit);
    let changed = output.response.changed();
    match explicit {
        Some(explicit) if changed => {
            let selected = editor.popup.as_ref().map_or(0, |p| p.selected);
            let names = editor.names_of(database);
            editor.popup =
                complete::suggest(&editor.text, cursor, &names, explicit).map(|suggestions| {
                    Popup {
                        selected: selected.min(suggestions.items.len() - 1),
                        suggestions,
                        explicit,
                    }
                });
        }
        Some(_) => {
            let moved = editor
                .popup
                .as_ref()
                .is_some_and(|p| p.suggestions.end != cursor);
            if moved {
                editor.popup = None;
            }
        }
        None if changed && after_dot(&editor.text[..cursor]) => {
            let names = editor.names_of(database);
            editor.popup =
                complete::suggest(&editor.text, cursor, &names, false).map(|suggestions| Popup {
                    suggestions,
                    selected: 0,
                    explicit: false,
                });
        }
        None => {}
    }
}

/// Whether the word being typed follows a dot, as in `orders.st`. Fast
/// typing can bring the dot and the next letters in one frame.
fn after_dot(before_cursor: &str) -> bool {
    before_cursor
        .trim_end_matches(|c: char| c.is_alphanumeric() || c == '_' || c == '$')
        .ends_with('.')
}

/// The completion list under the word being completed.
fn completion_popup(
    ui: &egui::Ui,
    editor: &mut QueryEditor,
    output: &egui::text_edit::TextEditOutput,
) {
    let Some(popup) = &editor.popup else {
        return;
    };
    let start = editor.text[..popup.suggestions.start].chars().count();
    let pos = output.galley_pos
        + output
            .galley
            .pos_from_cursor(CCursor::new(start))
            .left_bottom()
            .to_vec2();
    let mut clicked = None;
    egui::Area::new(egui::Id::unique(("query-completion", editor.conn)))
        .order(egui::Order::Foreground)
        .fixed_pos(pos)
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_min_width(220.0);
                egui::ScrollArea::vertical()
                    .max_height(240.0)
                    .show(ui, |ui| {
                        for (index, item) in popup.suggestions.items.iter().enumerate() {
                            let selected = index == popup.selected;
                            ui.horizontal(|ui| {
                                let response = ui.selectable_label(
                                    selected,
                                    RichText::new(&item.label).monospace(),
                                );
                                ui.label(RichText::new(t(kind_key(item.kind))).weak().small());
                                if selected {
                                    response.scroll_to_me(None);
                                }
                                if response.clicked() {
                                    clicked = Some(index);
                                }
                            });
                        }
                    });
                ui.label(RichText::new(t("query.complete_hint")).weak().small());
            });
        });
    if let Some(index) = clicked {
        editor.accept(ui.ctx(), index);
    }
}

fn kind_key(kind: complete::Kind) -> &'static str {
    match kind {
        complete::Kind::Table => "query.complete_table",
        complete::Kind::Column => "query.complete_column",
        complete::Kind::Keyword => "query.complete_keyword",
    }
}

/// Colors of the token kinds.
fn token_color(kind: TokenKind, text: Color32, dark: bool) -> Color32 {
    let rgb = |r, g, b| Color32::from_rgb(r, g, b);
    match (kind, dark) {
        (TokenKind::Keyword, true) => rgb(0x56, 0x9C, 0xD6),
        (TokenKind::Keyword, false) => rgb(0x00, 0x33, 0xB3),
        (TokenKind::String, true) => rgb(0xCE, 0x91, 0x78),
        (TokenKind::String, false) => rgb(0xA3, 0x15, 0x15),
        (TokenKind::Number, true) => rgb(0xB5, 0xCE, 0xA8),
        (TokenKind::Number, false) => rgb(0x09, 0x86, 0x58),
        (TokenKind::Comment, true) => rgb(0x6A, 0x99, 0x55),
        (TokenKind::Comment, false) => rgb(0x00, 0x80, 0x00),
        (TokenKind::QuotedIdentifier, true) => rgb(0x9C, 0xDC, 0xFE),
        (TokenKind::QuotedIdentifier, false) => rgb(0x00, 0x10, 0x80),
        (TokenKind::Variable, true) => rgb(0xC5, 0x86, 0xC0),
        (TokenKind::Variable, false) => rgb(0xAF, 0x00, 0xDB),
        _ => text,
    }
}

/// The text with its tokens colored, never wrapped.
pub(crate) fn highlight(
    text: &str,
    font: &egui::FontId,
    text_color: Color32,
    dark: bool,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = f32::INFINITY;
    for token in tokenize(text) {
        let color = token_color(token.kind, text_color, dark);
        job.append(
            &text[token.start..token.end],
            0.0,
            TextFormat::simple(font.clone(), color),
        );
    }
    job
}

fn results(ui: &mut egui::Ui, editor: &mut QueryEditor, requests: &mut Vec<QueryRequest>) {
    let Some(run) = editor.run.as_mut() else {
        ui.label(RichText::new(t("query.shortcuts")).weak());
        return;
    };
    status_line(ui, run);
    if let Some(error) = &run.error {
        let text = tf(
            "query.error",
            &[("line", &(error.line + 1)), ("message", &error.message)],
        );
        ui.add(egui::Label::new(RichText::new(text).color(theme::ERROR_COLOR)).wrap());
    }
    if let Some(error) = &run.cancel_error {
        let text = tf("query.cancel_failed", &[("error", error)]);
        ui.add(egui::Label::new(RichText::new(text).color(theme::ERROR_COLOR)).wrap());
    }

    let row_results = run.row_results();
    ui.horizontal_wrapped(|ui| {
        for (k, &(d, o)) in row_results.iter().enumerate() {
            let count = match &run.done[d].outcomes[o] {
                QueryOutcome::Rows { total, .. } => *total,
                QueryOutcome::Affected { .. } => 0,
            };
            let label = tf(
                "query.result_tab",
                &[("number", &(k + 1)), ("rows", &count)],
            );
            if ui
                .selectable_label(editor.tab == ResultTab::Rows(k), label)
                .clicked()
            {
                editor.tab = ResultTab::Rows(k);
            }
        }
        if ui
            .selectable_label(editor.tab == ResultTab::Messages, t("query.messages"))
            .clicked()
        {
            editor.tab = ResultTab::Messages;
        }
        if let ResultTab::Rows(k) = editor.tab {
            ui.separator();
            if ui
                .button(t("export.open"))
                .on_hover_text(t("export.open_hint"))
                .clicked()
            {
                requests.push(QueryRequest::Export(k));
            }
        }
    });
    ui.separator();

    match editor.tab {
        ResultTab::Rows(k) if k < row_results.len() => {
            let (d, o) = row_results[k];
            if let QueryOutcome::Rows {
                rows,
                truncated,
                total,
            } = &run.done[d].outcomes[o]
            {
                if *truncated {
                    ui.label(
                        RichText::new(tf(
                            "query.truncated",
                            &[("shown", &rows.rows.len()), ("total", total)],
                        ))
                        .color(theme::WARNING_COLOR),
                    );
                }
                let id = ("query-result", editor.conn, run.request, k);
                grid::show(ui, id, rows, &mut run.grids[k], 1, false, None, None);
            }
        }
        _ => messages(ui, run),
    }
}

fn status_line(ui: &mut egui::Ui, run: &QueryRun) {
    ui.horizontal(|ui| {
        let seconds = |d: Duration| format!("{:.3}", d.as_secs_f64());
        if run.running {
            ui.spinner();
            let current = (run.done.len() + 1).min(run.statements.len());
            ui.label(tf(
                "query.running",
                &[
                    ("current", &current),
                    ("count", &run.statements.len()),
                    ("seconds", &seconds(run.started.elapsed())),
                ],
            ));
            if run.cancel_requested {
                ui.label(RichText::new(t("query.cancelling")).weak());
            }
        } else {
            let total = run.finished.unwrap_or_default();
            let key = if run.cancelled {
                "query.cancelled"
            } else {
                "query.finished"
            };
            ui.label(tf(
                key,
                &[
                    ("done", &run.done.len()),
                    ("count", &run.statements.len()),
                    ("seconds", &seconds(total)),
                ],
            ));
        }
    });
}

fn messages(ui: &mut egui::Ui, run: &QueryRun) {
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if run.statements.is_empty() {
                ui.label(RichText::new(t("query.nothing")).weak());
            }
            for done in &run.done {
                let line = run.statements.get(done.index).map_or(0, |s| s.line) + 1;
                let seconds = format!("{:.3}", done.elapsed.as_secs_f64());
                for outcome in &done.outcomes {
                    let text = match outcome {
                        QueryOutcome::Rows { total, .. } => tf(
                            "query.message_rows",
                            &[("line", &line), ("rows", total), ("seconds", &seconds)],
                        ),
                        QueryOutcome::Affected {
                            rows,
                            last_insert_id,
                            warnings,
                        } => {
                            let mut text = tf(
                                "query.message_affected",
                                &[("line", &line), ("rows", rows), ("seconds", &seconds)],
                            );
                            if let Some(id) = last_insert_id {
                                text.push_str(&tf("query.message_insert_id", &[("id", id)]));
                            }
                            if *warnings > 0 {
                                text.push_str(&tf(
                                    "query.message_warnings",
                                    &[("warnings", warnings)],
                                ));
                            }
                            text
                        }
                    };
                    ui.label(RichText::new(text).monospace());
                }
            }
            if let Some(error) = &run.error {
                let text = tf(
                    "query.error",
                    &[("line", &(error.line + 1)), ("message", &error.message)],
                );
                ui.label(RichText::new(text).monospace().color(theme::ERROR_COLOR));
            }
        });
}

#[cfg(test)]
mod tests {
    use sondasql_core::ResultSet;

    use super::*;

    fn editor(text: &str, selection: (usize, usize)) -> QueryEditor {
        let mut editor = QueryEditor::new(1);
        editor.text = text.into();
        editor.selection = selection;
        editor
    }

    fn texts(statements: Vec<RunStatement>) -> Vec<(String, usize)> {
        statements.into_iter().map(|s| (s.text, s.line)).collect()
    }

    #[test]
    fn completion_opens_after_a_dot() {
        assert!(after_dot("SELECT orders."));
        assert!(after_dot("SELECT orders.st"));
        assert!(!after_dot("SELECT st"));
        assert!(!after_dot("SELECT orders. "));
        assert!(changes_names("  alter TABLE t ADD c INT"));
        assert!(!changes_names("SELECT 1"));
    }

    #[test]
    fn what_runs() {
        let text = "SELECT 1;\nSELECT 'ż';\n\nSELECT\n 3;";
        let all = editor(text, (0, 0));
        assert_eq!(
            texts(all.statements(RunMode::All)),
            [
                ("SELECT 1".to_owned(), 0),
                ("SELECT 'ż'".to_owned(), 1),
                ("SELECT\n 3".to_owned(), 3)
            ]
        );
        // Cursor in the second statement (character offsets).
        let current = editor(text, (14, 14));
        assert_eq!(
            texts(current.statements(RunMode::Current)),
            [("SELECT 'ż'".to_owned(), 1)]
        );
        // Without a selection, Ctrl+F9 runs the current statement.
        assert_eq!(
            texts(current.statements(RunMode::Selection)),
            [("SELECT 'ż'".to_owned(), 1)]
        );
        // A selection of the last two lines keeps their line numbers.
        let start = text.chars().count() - "SELECT\n 3;".chars().count();
        let selected = editor(text, (start, text.chars().count()));
        assert_eq!(
            texts(selected.statements(RunMode::Selection)),
            [("SELECT\n 3".to_owned(), 3)]
        );
    }

    #[test]
    fn appending_statements() {
        let mut full = editor("SELECT 1", (0, 0));
        full.append("SELECT 2  ");
        full.append("SELECT 3;");
        assert_eq!(full.text, "SELECT 1\nSELECT 2;\nSELECT 3;\n");
        let mut empty = editor("", (0, 0));
        empty.append("SELECT 4");
        assert_eq!(empty.text, "SELECT 4;\n");
    }

    #[test]
    fn results_and_errors() {
        let mut editor = editor("x", (0, 0));
        let statements = vec![
            RunStatement {
                text: "SELECT 1".into(),
                line: 0,
            },
            RunStatement {
                text: "SELECT\nFRM".into(),
                line: 4,
            },
        ];
        editor.start(QueryRun::new(7, None, statements));
        let rows = QueryOutcome::Rows {
            rows: ResultSet::default(),
            truncated: false,
            total: 0,
        };
        editor.statement_done(7, 0, Ok((vec![rows], Duration::from_millis(1))));
        assert_eq!(editor.tab, ResultTab::Rows(0));
        // An answer to another run is ignored.
        editor.statement_done(6, 1, Err("old".into()));
        assert!(editor.run.as_ref().unwrap().error.is_none());
        editor.statement_done(7, 1, Err("syntax error near 'FRM' at line 2".into()));
        let error = editor.run.as_ref().unwrap().error.as_ref().unwrap();
        assert_eq!(error.line, 5, "statement line 4 + second line");
        assert_eq!(editor.run.as_ref().unwrap().row_results(), [(0, 0)]);
        assert!(editor.is_running());
        editor.finished(7, false);
        assert!(!editor.is_running());
    }
}
