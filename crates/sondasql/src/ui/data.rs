//! Data tab: the rows of a table or view, page by page, with sorting and a
//! `WHERE` filter. The grid itself is shared with the Query tab.

use std::time::Duration;

use egui::{Key, RichText};
use sondasql_core::{Page, PageQuery, SortOrder};

use crate::i18n::{t, tf};
use crate::worker::{ConnId, RequestId};

use super::grid::{self, GridState};
use super::theme;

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
            grid: GridState::default(),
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
        self.grid.reset();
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
}

/// Draws the Data tab and returns what has to be loaded.
pub fn show(ui: &mut egui::Ui, view: &mut DataView, page_size: u32) -> Vec<DataRequest> {
    let mut requests = Vec::new();
    toolbar(ui, view, page_size, &mut requests);
    if let Some(error) = &view.error {
        ui.add(egui::Label::new(RichText::new(error).color(theme::ERROR_COLOR)).wrap());
    }
    ui.separator();
    match &view.page {
        Some(page) => {
            let id = ("data", view.conn, &view.database, &view.table);
            let first = view.offset + 1;
            let sort = view.order.as_ref();
            if let Some(column) = grid::show(ui, id, &page.rows, &mut view.grid, first, true, sort)
            {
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
}
