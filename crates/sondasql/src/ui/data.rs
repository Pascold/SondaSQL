//! Data tab: the rows of a table or view, page by page, with sorting and a
//! `WHERE` filter, and for tables with a primary key editing: changed cells,
//! new and deleted rows are saved as `UPDATE`, `INSERT` and `DELETE`
//! statements after a preview.

use std::collections::BTreeMap;
use std::time::Duration;

use egui::{Key, RichText};
use sondasql_core::edit::RowEdit;
use sondasql_core::{Page, PageQuery, SortOrder, Value};

use crate::i18n::{t, tf};
use sondasql_core::worker::{ConnId, RequestId};

use super::grid::{self, GridEdits, GridState};
use super::{query, theme};

/// Whether and how rows of the table can be edited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyState {
    /// Asking the server for the primary key.
    Loading(RequestId),
    /// Edits find their row by these columns.
    Primary(Vec<String>),
    /// No usable primary key: read-only.
    NoKey,
    /// Views are read-only.
    View,
    Failed(String),
}

/// The rows of one table.
pub struct DataView {
    pub conn: ConnId,
    pub database: String,
    pub table: String,
    pub offset: u64,
    pub order: Option<SortOrder>,
    /// The filter field as typed.
    pub filter: String,
    /// The filter of the shown page.
    pub applied_filter: String,
    pub page: Option<Page>,
    pub elapsed: Option<Duration>,
    pub loading: Option<RequestId>,
    pub error: Option<String>,
    pub key: KeyState,
    pub edits: GridEdits,
    /// Statements waiting for confirmation.
    pub preview: Option<Vec<String>>,
    pub saving: Option<RequestId>,
    pub save_error: Option<String>,
    /// Shown after a successful save.
    pub saved: Option<usize>,
    grid: GridState,
}

/// What the Data tab asks for while it is drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataRequest {
    ApplyFilter,
    ClearFilter,
    First,
    Previous,
    Next,
    Sort(String),
    AddRow,
    DeleteRows,
    /// Build the statements and show them.
    Preview,
    /// Run the previewed statements.
    Save,
    ClosePreview,
    Discard,
    /// Open the export window with the shown rows.
    Export,
}

impl DataView {
    pub fn new(conn: ConnId, database: String, table: String, key: KeyState) -> Self {
        Self {
            conn,
            database,
            table,
            offset: 0,
            order: None,
            filter: String::new(),
            applied_filter: String::new(),
            page: None,
            elapsed: None,
            loading: None,
            error: None,
            key,
            edits: GridEdits::default(),
            preview: None,
            saving: None,
            save_error: None,
            saved: None,
            grid: GridState::default(),
        }
    }

    pub fn is_for(&self, conn: ConnId, database: &str, table: &str) -> bool {
        self.conn == conn && self.database == database && self.table == table
    }

    /// Unsaved changes exist.
    pub fn has_edits(&self) -> bool {
        !self.edits.is_empty()
    }

    pub fn query(&self, page_size: u32) -> PageQuery {
        PageQuery {
            database: self.database.clone(),
            table: self.table.clone(),
            filter: (!self.applied_filter.is_empty()).then(|| self.applied_filter.clone()),
            order: self.order.clone(),
            offset: self.offset,
            limit: u64::from(page_size),
        }
    }

    /// A new page arrived; changes to the old one are gone.
    pub fn show_page(&mut self, page: Page, elapsed: Duration) {
        self.page = Some(page);
        self.elapsed = Some(elapsed);
        self.error = None;
        self.edits.clear();
        self.grid.reset();
    }

    /// The primary key is known: editing is possible with one.
    pub fn set_key(&mut self, key: KeyState) {
        self.edits.enabled = matches!(key, KeyState::Primary(_));
        self.key = key;
    }

    /// Applies a request that only changes this view; returns true when the
    /// page has to be loaded. Paging, sorting and filtering wait until the
    /// changes are saved or discarded.
    pub fn apply(&mut self, request: DataRequest, page_size: u32) -> bool {
        let page_size = u64::from(page_size);
        let navigation = matches!(
            request,
            DataRequest::ApplyFilter
                | DataRequest::ClearFilter
                | DataRequest::First
                | DataRequest::Previous
                | DataRequest::Next
                | DataRequest::Sort(_)
        );
        if navigation && self.has_edits() {
            return false;
        }
        match request {
            DataRequest::ApplyFilter => {
                self.applied_filter = self.filter.trim().to_owned();
                self.offset = 0;
            }
            DataRequest::ClearFilter => {
                self.filter.clear();
                self.applied_filter.clear();
                self.offset = 0;
            }
            DataRequest::First => self.offset = 0,
            DataRequest::Previous => self.offset = self.offset.saturating_sub(page_size),
            DataRequest::Next => {
                if !self.page.as_ref().is_some_and(|p| p.has_more) {
                    return false;
                }
                self.offset += page_size;
            }
            DataRequest::Sort(column) => {
                // Ascending, descending, then back to the server's order.
                self.order = match self.order.take() {
                    Some(order) if order.column == column && !order.descending => Some(SortOrder {
                        column,
                        descending: true,
                    }),
                    Some(order) if order.column == column => None,
                    _ => Some(SortOrder {
                        column,
                        descending: false,
                    }),
                };
                self.offset = 0;
            }
            DataRequest::AddRow => {
                if let Some(page) = &self.page {
                    self.edits.add_row(page.rows.columns.len());
                }
                return false;
            }
            DataRequest::DeleteRows => {
                if let Some(page) = &self.page {
                    let rows = self.grid.selected_rows();
                    self.edits.toggle_delete(page.rows.rows.len(), &rows);
                }
                return false;
            }
            DataRequest::Discard => {
                self.edits.clear();
                self.save_error = None;
                return false;
            }
            DataRequest::ClosePreview => {
                self.preview = None;
                return false;
            }
            // Handled by the app, which knows the database's dialect.
            DataRequest::Preview | DataRequest::Save | DataRequest::Export => return false,
        }
        self.saved = None;
        true
    }

    /// The pending changes as row edits: deletions first (so a new row may
    /// reuse a deleted key), then updates, then new rows.
    pub fn row_edits(&self) -> Result<Vec<RowEdit>, String> {
        let KeyState::Primary(key_columns) = &self.key else {
            return Err(t("edit.no_key").to_owned());
        };
        let Some(page) = &self.page else {
            return Ok(Vec::new());
        };
        let columns: Vec<&str> = page.rows.columns.iter().map(|c| c.name.as_str()).collect();
        let key_indexes: Vec<usize> = key_columns
            .iter()
            .map(|name| {
                columns
                    .iter()
                    .position(|c| c == name)
                    .ok_or_else(|| tf("edit.key_missing", &[("column", name)]))
            })
            .collect::<Result<_, _>>()?;
        let key_of = |row: usize| -> Vec<(String, Value)> {
            key_indexes
                .iter()
                .map(|&i| (columns[i].to_owned(), page.rows.rows[row][i].clone()))
                .collect()
        };

        let mut edits = Vec::new();
        for &row in &self.edits.deleted {
            edits.push(RowEdit::Delete { key: key_of(row) });
        }
        let mut updates: BTreeMap<usize, Vec<(String, Value)>> = BTreeMap::new();
        for (&(row, column), value) in &self.edits.changed {
            if !self.edits.deleted.contains(&row) {
                updates
                    .entry(row)
                    .or_default()
                    .push((columns[column].to_owned(), value.clone()));
            }
        }
        for (row, set) in updates {
            edits.push(RowEdit::Update {
                key: key_of(row),
                set,
            });
        }
        for cells in &self.edits.inserted {
            let values = cells
                .iter()
                .enumerate()
                .filter_map(|(i, cell)| cell.clone().map(|v| (columns[i].to_owned(), v)))
                .collect();
            edits.push(RowEdit::Insert { values });
        }
        Ok(edits)
    }
}

/// Draws the Data tab and returns what has to be done.
pub fn show(ui: &mut egui::Ui, view: &mut DataView, page_size: u32) -> Vec<DataRequest> {
    let mut requests = Vec::new();
    toolbar(ui, view, page_size, &mut requests);
    edit_bar(ui, view, &mut requests);
    for error in [&view.error, &view.save_error].into_iter().flatten() {
        ui.add(egui::Label::new(RichText::new(error).color(theme::ERROR_COLOR)).wrap());
    }
    ui.separator();
    match &view.page {
        Some(page) => {
            let id = ("data", view.conn, &view.database, &view.table);
            let first = view.offset + 1;
            let sortable = !view.has_edits();
            let sort = view.order.as_ref();
            let edits = Some(&mut view.edits);
            if let Some(column) = grid::show(
                ui,
                id,
                &page.rows,
                &mut view.grid,
                first,
                sortable,
                sort,
                edits,
            ) {
                requests.push(DataRequest::Sort(column));
            }
        }
        None if view.loading.is_some() => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(t("tree.loading"));
            });
        }
        None => {}
    }
    preview_window(ui.ctx(), view, &mut requests);
    requests
}

fn toolbar(
    ui: &mut egui::Ui,
    view: &mut DataView,
    page_size: u32,
    requests: &mut Vec<DataRequest>,
) {
    // Paging, sorting and filtering would throw away the changes.
    let free = !view.has_edits();
    let locked_hint = t("edit.locked_hint");
    ui.horizontal(|ui| {
        ui.label(RichText::new("WHERE").monospace().strong());
        let field = egui::TextEdit::singleline(&mut view.filter)
            .hint_text(t("data.filter_hint"))
            .font(egui::TextStyle::Monospace)
            .desired_width((ui.available_width() * 0.45).clamp(160.0, 520.0));
        let response = ui.add(field);
        if free && response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            requests.push(DataRequest::ApplyFilter);
        }
        if ui
            .add_enabled(free, egui::Button::new(t("data.apply")))
            .on_disabled_hover_text(locked_hint)
            .clicked()
        {
            requests.push(DataRequest::ApplyFilter);
        }
        if !view.applied_filter.is_empty()
            && ui
                .add_enabled(free, egui::Button::new(t("data.clear")))
                .on_disabled_hover_text(locked_hint)
                .clicked()
        {
            requests.push(DataRequest::ClearFilter);
        }
        ui.separator();

        let has_more = view.page.as_ref().is_some_and(|p| p.has_more);
        for (enabled, key, request) in [
            (view.offset > 0, "data.first", DataRequest::First),
            (view.offset > 0, "data.previous", DataRequest::Previous),
            (has_more, "data.next", DataRequest::Next),
        ] {
            if ui
                .add_enabled(free && enabled, egui::Button::new(t(key)))
                .on_disabled_hover_text(if free { "" } else { locked_hint })
                .clicked()
            {
                requests.push(request);
            }
        }

        if let Some(page) = &view.page {
            let count = page.rows.rows.len() as u64;
            let text = if count == 0 {
                t("data.no_rows").to_owned()
            } else {
                let key = if has_more {
                    "data.rows_more"
                } else {
                    "data.rows"
                };
                tf(
                    key,
                    &[("from", &(view.offset + 1)), ("to", &(view.offset + count))],
                )
            };
            ui.label(text)
                .on_hover_text(tf("data.page_size", &[("size", &page_size)]));
        }
        if let Some(elapsed) = view.elapsed {
            ui.label(
                RichText::new(tf(
                    "data.time",
                    &[("seconds", &format!("{:.3}", elapsed.as_secs_f64()))],
                ))
                .weak(),
            );
        }
        if let Some(page) = &view.page {
            ui.separator();
            if ui
                .add_enabled(
                    !page.rows.rows.is_empty(),
                    egui::Button::new(t("export.open")),
                )
                .on_hover_text(t("export.open_hint"))
                .clicked()
            {
                requests.push(DataRequest::Export);
            }
        }
        if view.loading.is_some() {
            ui.spinner();
        }
    });
}

fn edit_bar(ui: &mut egui::Ui, view: &DataView, requests: &mut Vec<DataRequest>) {
    ui.horizontal(|ui| match &view.key {
        KeyState::Loading(_) => {
            ui.spinner();
            ui.label(RichText::new(t("edit.checking_key")).weak());
        }
        KeyState::NoKey => {
            ui.label(RichText::new(t("edit.no_key")).weak());
        }
        KeyState::View => {
            ui.label(RichText::new(t("edit.view")).weak());
        }
        KeyState::Failed(error) => {
            ui.label(
                RichText::new(tf("edit.key_failed", &[("error", error)])).color(theme::ERROR_COLOR),
            );
        }
        KeyState::Primary(columns) => {
            let loaded = view.page.is_some() && view.saving.is_none();
            if ui
                .add_enabled(loaded, egui::Button::new(t("edit.add_row")))
                .clicked()
            {
                requests.push(DataRequest::AddRow);
            }
            if ui
                .add_enabled(loaded, egui::Button::new(t("edit.delete_rows")))
                .on_hover_text(t("edit.delete_rows_hint"))
                .clicked()
            {
                requests.push(DataRequest::DeleteRows);
            }
            ui.separator();
            let count = view.edits.row_count();
            let save =
                egui::Button::new(RichText::new(tf("edit.save", &[("count", &count)])).strong());
            if ui
                .add_enabled(count > 0 && loaded, save)
                .on_hover_text(t("edit.save_hint"))
                .clicked()
            {
                requests.push(DataRequest::Preview);
            }
            if ui
                .add_enabled(count > 0 && loaded, egui::Button::new(t("edit.discard")))
                .clicked()
            {
                requests.push(DataRequest::Discard);
            }
            if view.saving.is_some() {
                ui.spinner();
            }
            // Only until the next change, so it never sits next to new edits.
            if let Some(saved) = view
                .saved
                .filter(|_| count == 0 && view.save_error.is_none())
            {
                ui.label(
                    RichText::new(tf("edit.saved", &[("count", &saved)])).color(theme::OK_COLOR),
                );
            }
            ui.separator();
            ui.label(RichText::new(tf("edit.key", &[("columns", &columns.join(", "))])).weak())
                .on_hover_text(t("edit.how"));
        }
    });
}

/// The statements before they run.
fn preview_window(ctx: &egui::Context, view: &DataView, requests: &mut Vec<DataRequest>) {
    let Some(statements) = &view.preview else {
        return;
    };
    let mut close = false;
    let modal = egui::Modal::new(egui::Id::unique("save-preview")).show(ctx, |ui| {
        ui.set_max_width(760.0);
        ui.heading(tf("edit.preview_title", &[("count", &statements.len())]));
        ui.label(t("edit.preview_text"));
        ui.add_space(6.0);
        let script: String = statements.iter().map(|s| format!("{s};\n")).collect();
        let dark = ui.visuals().dark_mode;
        let font = egui::TextStyle::Monospace.resolve(ui.style());
        egui::ScrollArea::both()
            .max_height(360.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, _wrap: f32| {
                    let job =
                        query::highlight(text.as_str(), &font, ui.visuals().text_color(), dark);
                    ui.fonts_mut(|fonts| fonts.layout_job(job))
                };
                let mut text = script.as_str();
                ui.add(
                    egui::TextEdit::multiline(&mut text)
                        .code_editor()
                        .desired_width(f32::INFINITY)
                        .layouter(&mut layouter),
                );
            });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let saving = view.saving.is_some();
            let save = egui::Button::new(RichText::new(t("edit.run")).strong());
            if ui.add_enabled(!saving, save).clicked() {
                requests.push(DataRequest::Save);
            }
            if ui
                .add_enabled(!saving, egui::Button::new(t("common.cancel")))
                .clicked()
            {
                close = true;
            }
            if ui.button(t("structure.copy")).clicked() {
                ui.ctx().copy_text(script.clone());
            }
            if saving {
                ui.spinner();
            }
        });
    });
    if close || (modal.should_close() && view.saving.is_none()) {
        requests.push(DataRequest::ClosePreview);
    }
}

#[cfg(test)]
mod tests {
    use sondasql_core::{Column, ResultSet};

    use super::*;

    fn view_with_rows() -> DataView {
        let mut view = DataView::new(1, "db".into(), "t".into(), KeyState::Loading(1));
        view.show_page(
            Page {
                rows: ResultSet {
                    columns: vec![
                        Column {
                            name: "id".into(),
                            type_name: "INT".into(),
                        },
                        Column {
                            name: "name".into(),
                            type_name: "VARCHAR".into(),
                        },
                    ],
                    rows: (1..=5)
                        .map(|i| vec![Value::Int(i), Value::Text(format!("n{i}"))])
                        .collect(),
                },
                has_more: true,
            },
            Duration::from_millis(5),
        );
        view
    }

    #[test]
    fn sorting_cycles_and_resets_the_offset() {
        let mut view = view_with_rows();
        view.offset = 2000;
        assert!(view.apply(DataRequest::Sort("id".into()), 1000));
        assert!(!view.order.as_ref().unwrap().descending);
        assert_eq!(view.offset, 0);
        view.apply(DataRequest::Sort("id".into()), 1000);
        assert!(view.order.as_ref().unwrap().descending);
        view.apply(DataRequest::Sort("id".into()), 1000);
        assert!(view.order.is_none());
        view.apply(DataRequest::Sort("id".into()), 1000);
        view.apply(DataRequest::Sort("name".into()), 1000);
        assert_eq!(view.order.as_ref().unwrap().column, "name");
        assert!(!view.order.as_ref().unwrap().descending);
    }

    #[test]
    fn paging() {
        let mut view = view_with_rows();
        assert!(view.apply(DataRequest::Next, 100));
        assert!(view.apply(DataRequest::Next, 100));
        assert_eq!(view.offset, 200);
        view.apply(DataRequest::Previous, 150);
        assert_eq!(view.offset, 50);
        view.apply(DataRequest::Previous, 150);
        assert_eq!(view.offset, 0);
        view.page.as_mut().unwrap().has_more = false;
        assert!(!view.apply(DataRequest::Next, 100), "no next page");
        assert_eq!(view.offset, 0);
    }

    #[test]
    fn filter_is_trimmed_and_cleared() {
        let mut view = view_with_rows();
        view.filter = "  id > 3 ".into();
        view.offset = 10;
        view.apply(DataRequest::ApplyFilter, 100);
        assert_eq!(view.query(100).filter.as_deref(), Some("id > 3"));
        assert_eq!(view.offset, 0);
        view.apply(DataRequest::ClearFilter, 100);
        assert_eq!(view.query(100).filter, None);
        assert!(view.filter.is_empty());
    }

    #[test]
    fn editing_needs_a_primary_key() {
        let mut view = view_with_rows();
        assert!(!view.edits.enabled);
        view.set_key(KeyState::NoKey);
        assert!(!view.edits.enabled);
        assert!(view.row_edits().is_err());
        view.set_key(KeyState::Primary(vec!["id".into()]));
        assert!(view.edits.enabled);
        view.set_key(KeyState::Primary(vec!["missing".into()]));
        view.apply(DataRequest::AddRow, 100);
        assert!(view.row_edits().is_err(), "key column not in the page");
    }

    #[test]
    fn edits_become_row_edits_and_lock_navigation() {
        let mut view = view_with_rows();
        view.set_key(KeyState::Primary(vec!["id".into()]));
        view.edits
            .changed
            .insert((1, 1), Value::Text("changed".into()));
        view.edits.changed.insert((3, 1), Value::Null);
        view.edits.deleted.insert(3);
        view.edits
            .inserted
            .push(vec![None, Some(Value::Text("new".into()))]);

        assert!(!view.apply(DataRequest::Next, 100), "locked while editing");
        assert_eq!(view.offset, 0);

        let edits = view.row_edits().unwrap();
        assert_eq!(
            edits,
            vec![
                RowEdit::Delete {
                    key: vec![("id".into(), Value::Int(4))]
                },
                RowEdit::Update {
                    key: vec![("id".into(), Value::Int(2))],
                    set: vec![("name".into(), Value::Text("changed".into()))]
                },
                RowEdit::Insert {
                    values: vec![("name".into(), Value::Text("new".into()))]
                },
            ]
        );
        view.apply(DataRequest::Discard, 100);
        assert!(!view.has_edits());
        assert!(view.apply(DataRequest::Next, 100));
    }
}
