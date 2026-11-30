//! Data tab: the rows of a table or view, page by page, with sorting, a
//! `WHERE` filter and copying. Only the visible rows of the grid are drawn.

use std::collections::BTreeSet;
use std::time::Duration;

use egui::{Key, RichText, Sense};
use egui_extras::{Column as GridColumn, TableBuilder};
use sondasql_core::{Page, PageQuery, SortOrder};

use crate::clipboard;
use crate::i18n::{t, tf};
use crate::worker::{ConnId, RequestId};

use super::theme;

/// Longest text shown in a cell; the full value is copied.
const CELL_CHARS: usize = 200;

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
    cell: Option<(usize, usize)>,
    rows: BTreeSet<usize>,
    anchor: Option<usize>,
    scroll_to_top: bool,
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
}

/// What to copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Copy {
    Cell(usize, usize),
    Row(usize),
    Selection,
    All,
}

/// Clicks in the grid, applied after it is drawn.
enum GridEvent {
    Cell(usize, usize),
    RowNumber(usize, egui::Modifiers),
    Copy(Copy),
    Sort(String),
}

impl DataView {
    pub fn new(conn: ConnId, database: String, table: String) -> Self {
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
            cell: None,
            rows: BTreeSet::new(),
            anchor: None,
            scroll_to_top: false,
        }
    }

    pub fn is_for(&self, conn: ConnId, database: &str, table: &str) -> bool {
        self.conn == conn && self.database == database && self.table == table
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

    /// A new page arrived.
    pub fn show_page(&mut self, page: Page, elapsed: Duration) {
        self.page = Some(page);
        self.elapsed = Some(elapsed);
        self.error = None;
        self.cell = None;
        self.rows.clear();
        self.anchor = None;
        self.scroll_to_top = true;
    }

    /// Applies a request; returns true when the page has to be loaded.
    pub fn apply(&mut self, request: DataRequest, page_size: u32) -> bool {
        let page_size = u64::from(page_size);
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
        }
        true
    }

    fn click_row(&mut self, row: usize, modifiers: egui::Modifiers) {
        self.cell = None;
        match (modifiers.shift, self.anchor) {
            (true, Some(anchor)) => {
                let (from, to) = (anchor.min(row), anchor.max(row));
                if !modifiers.command {
                    self.rows.clear();
                }
                self.rows.extend(from..=to);
            }
            _ if modifiers.command => {
                if !self.rows.remove(&row) {
                    self.rows.insert(row);
                }
                self.anchor = Some(row);
            }
            _ => {
                self.rows.clear();
                self.rows.insert(row);
                self.anchor = Some(row);
            }
        }
    }

    fn copy_text(&self, what: Copy) -> Option<String> {
        let page = self.page.as_ref()?;
        let rows = &page.rows.rows;
        let header: Vec<String> = page.rows.columns.iter().map(|c| c.name.clone()).collect();
        match what {
            Copy::Cell(row, column) => Some(clipboard::cell(rows.get(row)?.get(column)?)),
            Copy::Row(row) => Some(clipboard::rows(None, [rows.get(row)?.as_slice()])),
            Copy::All => Some(clipboard::rows(
                Some(&header),
                rows.iter().map(Vec::as_slice),
            )),
            Copy::Selection => {
                if !self.rows.is_empty() {
                    let selected = self.rows.iter().filter_map(|&i| rows.get(i));
                    Some(clipboard::rows(None, selected.map(Vec::as_slice)))
                } else {
                    let (row, column) = self.cell?;
                    self.copy_text(Copy::Cell(row, column))
                }
            }
        }
    }
}

/// Draws the Data tab and returns what has to be loaded.
pub fn show(ui: &mut egui::Ui, view: &mut DataView, page_size: u32) -> Vec<DataRequest> {
    let mut requests = Vec::new();
    toolbar(ui, view, page_size, &mut requests);
    if let Some(error) = &view.error {
        ui.add(egui::Label::new(RichText::new(error).color(theme::ERROR_COLOR)).wrap());
    }
    ui.separator();

    let events = grid(ui, view);
    for event in events {
        match event {
            GridEvent::Cell(row, column) => {
                view.cell = Some((row, column));
                view.rows.clear();
                view.anchor = None;
            }
            GridEvent::RowNumber(row, modifiers) => view.click_row(row, modifiers),
            GridEvent::Copy(what) => {
                if let Some(text) = view.copy_text(what) {
                    ui.ctx().copy_text(text);
                }
            }
            GridEvent::Sort(column) => requests.push(DataRequest::Sort(column)),
        }
    }

    // Ctrl+C copies the selection unless a text field has the focus.
    let copy = ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy)));
    if copy && ui.memory(|m| m.focused().is_none()) {
        if let Some(text) = view.copy_text(Copy::Selection) {
            ui.ctx().copy_text(text);
        }
    }
    requests
}

fn toolbar(
    ui: &mut egui::Ui,
    view: &mut DataView,
    page_size: u32,
    requests: &mut Vec<DataRequest>,
) {
    ui.horizontal(|ui| {
        ui.label(RichText::new("WHERE").monospace().strong());
        let field = egui::TextEdit::singleline(&mut view.filter)
            .hint_text(t("data.filter_hint"))
            .font(egui::TextStyle::Monospace)
            .desired_width((ui.available_width() * 0.45).clamp(160.0, 520.0));
        let response = ui.add(field);
        if response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            requests.push(DataRequest::ApplyFilter);
        }
        if ui.button(t("data.apply")).clicked() {
            requests.push(DataRequest::ApplyFilter);
        }
        if !view.applied_filter.is_empty() && ui.button(t("data.clear")).clicked() {
            requests.push(DataRequest::ClearFilter);
        }
        ui.separator();

        let has_more = view.page.as_ref().is_some_and(|p| p.has_more);
        if ui
            .add_enabled(view.offset > 0, egui::Button::new(t("data.first")))
            .clicked()
        {
            requests.push(DataRequest::First);
        }
        if ui
            .add_enabled(view.offset > 0, egui::Button::new(t("data.previous")))
            .clicked()
        {
            requests.push(DataRequest::Previous);
        }
        if ui
            .add_enabled(has_more, egui::Button::new(t("data.next")))
            .clicked()
        {
            requests.push(DataRequest::Next);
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
        if view.loading.is_some() {
            ui.spinner();
        }
    });
}

/// Width a column starts with, from its name and the first rows.
fn initial_width(ui: &egui::Ui, page: &Page, column: usize) -> f32 {
    let chars = page
        .rows
        .rows
        .iter()
        .take(50)
        .filter_map(|row| row.get(column))
        .map(|value| value.to_cell_text(40).chars().count())
        .chain(std::iter::once(
            page.rows.columns[column].name.chars().count() + 2,
        ))
        .max()
        .unwrap_or(8);
    let char_width = ui.text_style_height(&egui::TextStyle::Body) * 0.55;
    (chars as f32 * char_width + 16.0).clamp(50.0, 320.0)
}

fn grid(ui: &mut egui::Ui, view: &mut DataView) -> Vec<GridEvent> {
    let mut events = Vec::new();
    let Some(page) = &view.page else {
        if view.loading.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(t("tree.loading"));
            });
        }
        return events;
    };
    let columns = &page.rows.columns;
    let rows = &page.rows.rows;
    let row_height = ui.text_style_height(&egui::TextStyle::Body) + 6.0;
    let selection_fill = ui.visuals().selection.bg_fill.gamma_multiply(0.6);
    let null_color = ui.visuals().weak_text_color();
    let widths: Vec<f32> = (0..columns.len())
        .map(|i| initial_width(ui, page, i))
        .collect();
    let scroll_to_top = std::mem::take(&mut view.scroll_to_top);

    egui::ScrollArea::horizontal()
        .id_salt("data-horizontal")
        .show(ui, |ui| {
            let mut table = TableBuilder::new(ui)
                .id_salt(("data-grid", view.conn, &view.database, &view.table))
                .striped(true)
                .sense(Sense::click())
                .resizable(true)
                .auto_shrink([false, false])
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                .column(GridColumn::auto().at_least(40.0));
            for width in &widths {
                table = table.column(GridColumn::initial(*width).at_least(40.0).clip(true));
            }
            if scroll_to_top {
                table = table.vertical_scroll_offset(0.0);
            }
            table
                .header(row_height, |mut header| {
                    header.col(|ui| {
                        ui.label(RichText::new("#").weak());
                    });
                    for column in columns {
                        header.col(|ui| {
                            let sorted = view
                                .order
                                .as_ref()
                                .filter(|order| order.column == column.name)
                                .map(|order| order.descending);
                            if let Some(descending) = sorted {
                                sort_marker(ui, descending);
                            }
                            let label = egui::Label::new(RichText::new(&column.name).strong())
                                .sense(Sense::click())
                                .selectable(false)
                                .truncate();
                            let response = ui.add(label).on_hover_text(format!(
                                "{}\n{}",
                                column.type_name,
                                t("data.sort_hint")
                            ));
                            if response.clicked() {
                                events.push(GridEvent::Sort(column.name.clone()));
                            }
                        });
                    }
                })
                .body(|body| {
                    // Whole cells react to clicks, not just their text.
                    body.rows(row_height, rows.len(), |mut row| {
                        let index = row.index();
                        row.set_selected(view.rows.contains(&index));
                        let (_, response) = row.col(|ui| {
                            let number = (view.offset + index as u64 + 1).to_string();
                            ui.add(
                                egui::Label::new(RichText::new(number).weak()).selectable(false),
                            );
                        });
                        if response.clicked() {
                            let modifiers = click_modifiers(&response.ctx);
                            events.push(GridEvent::RowNumber(index, modifiers));
                        }
                        copy_menu(&response, index, None, &mut events);
                        for (column, value) in rows[index].iter().enumerate() {
                            let (_, response) = row.col(|ui| {
                                if view.cell == Some((index, column)) {
                                    ui.painter().rect_filled(ui.max_rect(), 2.0, selection_fill);
                                }
                                let text = if value.is_null() {
                                    RichText::new("NULL").italics().color(null_color)
                                } else {
                                    RichText::new(value.to_cell_text(CELL_CHARS))
                                };
                                let label = egui::Label::new(text).selectable(false).truncate();
                                if value.is_number() {
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| ui.add(label),
                                    );
                                } else {
                                    ui.add(label);
                                }
                            });
                            if response.clicked() {
                                events.push(GridEvent::Cell(index, column));
                            }
                            copy_menu(&response, index, Some(column), &mut events);
                        }
                    });
                });
        });
    events
}

/// Modifier keys held during the latest click. Read from the click event,
/// because keys pressed and released within one frame are already up again
/// in the current modifier state.
fn click_modifiers(ctx: &egui::Context) -> egui::Modifiers {
    ctx.input(|input| {
        input
            .events
            .iter()
            .rev()
            .find_map(|event| match event {
                egui::Event::PointerButton {
                    button: egui::PointerButton::Primary,
                    modifiers,
                    ..
                } => Some(*modifiers),
                _ => None,
            })
            .unwrap_or(input.modifiers)
    })
}

/// A small triangle before a sorted column name: pointing up for ascending,
/// down for descending. Drawn, because the default fonts lack arrows.
fn sort_marker(ui: &mut egui::Ui, descending: bool) {
    let size = ui.text_style_height(&egui::TextStyle::Body) * 0.6;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    let color = ui.visuals().strong_text_color();
    let (top, bottom) = (rect.top() + size * 0.15, rect.bottom() - size * 0.15);
    let points = if descending {
        vec![
            egui::pos2(rect.left(), top),
            egui::pos2(rect.right(), top),
            egui::pos2(rect.center().x, bottom),
        ]
    } else {
        vec![
            egui::pos2(rect.left(), bottom),
            egui::pos2(rect.right(), bottom),
            egui::pos2(rect.center().x, top),
        ]
    };
    ui.painter().add(egui::Shape::convex_polygon(
        points,
        color,
        egui::Stroke::NONE,
    ));
}

fn copy_menu(
    response: &egui::Response,
    row: usize,
    column: Option<usize>,
    events: &mut Vec<GridEvent>,
) {
    response.context_menu(|ui| {
        if let Some(column) = column {
            if ui.button(t("data.copy_value")).clicked() {
                events.push(GridEvent::Copy(Copy::Cell(row, column)));
            }
        }
        if ui.button(t("data.copy_row")).clicked() {
            events.push(GridEvent::Copy(Copy::Row(row)));
        }
        if ui.button(t("data.copy_selection")).clicked() {
            events.push(GridEvent::Copy(Copy::Selection));
        }
        if ui.button(t("data.copy_all")).clicked() {
            events.push(GridEvent::Copy(Copy::All));
        }
    });
}

#[cfg(test)]
mod tests {
    use sondasql_core::{Column, ResultSet, Value};

    use super::*;

    fn view_with_rows() -> DataView {
        let mut view = DataView::new(1, "db".into(), "t".into());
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
    fn row_selection_with_modifiers() {
        let mut view = view_with_rows();
        let none = egui::Modifiers::NONE;
        view.click_row(1, none);
        view.click_row(3, egui::Modifiers::SHIFT);
        assert_eq!(view.rows.iter().copied().collect::<Vec<_>>(), [1, 2, 3]);
        view.click_row(2, egui::Modifiers::COMMAND);
        assert_eq!(view.rows.iter().copied().collect::<Vec<_>>(), [1, 3]);
        view.click_row(4, none);
        assert_eq!(view.rows.iter().copied().collect::<Vec<_>>(), [4]);
    }

    #[test]
    fn copying() {
        let mut view = view_with_rows();
        assert_eq!(view.copy_text(Copy::Cell(0, 1)).unwrap(), "n1");
        assert_eq!(view.copy_text(Copy::Row(1)).unwrap(), "2\tn2\n");
        assert!(view
            .copy_text(Copy::All)
            .unwrap()
            .starts_with("id\tname\n1\tn1\n"));
        assert_eq!(view.copy_text(Copy::Selection), None, "nothing selected");
        view.cell = Some((4, 0));
        assert_eq!(view.copy_text(Copy::Selection).unwrap(), "5");
        view.click_row(0, egui::Modifiers::NONE);
        view.click_row(2, egui::Modifiers::SHIFT);
        assert_eq!(
            view.copy_text(Copy::Selection).unwrap(),
            "1\tn1\n2\tn2\n3\tn3\n"
        );
        assert_eq!(view.copy_text(Copy::Cell(99, 0)), None);
    }
}
