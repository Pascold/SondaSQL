//! The result grid shared by the Data and Query tabs: only the visible
//! rows are drawn, cells and rows can be selected and copied.

use std::collections::BTreeSet;
use std::hash::Hash;

use egui::{RichText, Sense};
use egui_extras::{Column as GridColumn, TableBuilder};
use sondasql_core::{ResultSet, SortOrder};

use crate::clipboard;
use crate::i18n::t;

/// Longest text shown in a cell; the full value is copied.
const CELL_CHARS: usize = 200;

/// Selection of a grid.
#[derive(Debug, Default)]
pub struct GridState {
    cell: Option<(usize, usize)>,
    rows: BTreeSet<usize>,
    anchor: Option<usize>,
    scroll_to_top: bool,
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

impl GridState {
    /// New rows arrived: forget the selection and scroll to the top.
    pub fn reset(&mut self) {
        *self = Self {
            scroll_to_top: true,
            ..Self::default()
        };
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

    fn copy_text(&self, result: &ResultSet, what: Copy) -> Option<String> {
        let rows = &result.rows;
        match what {
            Copy::Cell(row, column) => Some(clipboard::cell(rows.get(row)?.get(column)?)),
            Copy::Row(row) => Some(clipboard::rows(None, [rows.get(row)?.as_slice()])),
            Copy::All => {
                let header: Vec<String> = result.columns.iter().map(|c| c.name.clone()).collect();
                Some(clipboard::rows(
                    Some(&header),
                    rows.iter().map(Vec::as_slice),
                ))
            }
            Copy::Selection => {
                if !self.rows.is_empty() {
                    let selected = self.rows.iter().filter_map(|&i| rows.get(i));
                    Some(clipboard::rows(None, selected.map(Vec::as_slice)))
                } else {
                    let (row, column) = self.cell?;
                    self.copy_text(result, Copy::Cell(row, column))
                }
            }
        }
    }
}

/// Draws `result` and handles selection and copying (also Ctrl+C). Row
/// numbers start at `first_number`. With `sortable`, returns the column whose
/// header was clicked; `sort` marks the sorted column.
pub fn show(
    ui: &mut egui::Ui,
    id_salt: impl Hash + std::fmt::Debug,
    result: &ResultSet,
    state: &mut GridState,
    first_number: u64,
    sortable: bool,
    sort: Option<&SortOrder>,
) -> Option<String> {
    let events = table(ui, id_salt, result, state, first_number, sortable, sort);
    let mut sort_by = None;
    for event in events {
        match event {
            GridEvent::Cell(row, column) => {
                state.cell = Some((row, column));
                state.rows.clear();
                state.anchor = None;
            }
            GridEvent::RowNumber(row, modifiers) => state.click_row(row, modifiers),
            GridEvent::Copy(what) => {
                if let Some(text) = state.copy_text(result, what) {
                    ui.ctx().copy_text(text);
                }
            }
            GridEvent::Sort(column) => sort_by = Some(column),
        }
    }
    // Ctrl+C copies the selection unless a text field has the focus.
    let copy = ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy)));
    if copy && ui.memory(|m| m.focused().is_none()) {
        if let Some(text) = state.copy_text(result, Copy::Selection) {
            ui.ctx().copy_text(text);
        }
    }
    sort_by
}

/// Width a column starts with, from its name and the first rows.
fn initial_width(ui: &egui::Ui, result: &ResultSet, column: usize) -> f32 {
    let chars = result
        .rows
        .iter()
        .take(50)
        .filter_map(|row| row.get(column))
        .map(|value| value.to_cell_text(40).chars().count())
        .chain(std::iter::once(
            result.columns[column].name.chars().count() + 2,
        ))
        .max()
        .unwrap_or(8);
    let char_width = ui.text_style_height(&egui::TextStyle::Body) * 0.55;
    (chars as f32 * char_width + 16.0).clamp(50.0, 320.0)
}

fn table(
    ui: &mut egui::Ui,
    id_salt: impl Hash + std::fmt::Debug,
    result: &ResultSet,
    state: &mut GridState,
    first_number: u64,
    sortable: bool,
    sort: Option<&SortOrder>,
) -> Vec<GridEvent> {
    let mut events = Vec::new();
    let columns = &result.columns;
    let rows = &result.rows;
    let row_height = ui.text_style_height(&egui::TextStyle::Body) + 6.0;
    let selection_fill = ui.visuals().selection.bg_fill.gamma_multiply(0.6);
    let null_color = ui.visuals().weak_text_color();
    let widths: Vec<f32> = (0..columns.len())
        .map(|i| initial_width(ui, result, i))
        .collect();
    let scroll_to_top = std::mem::take(&mut state.scroll_to_top);

    egui::ScrollArea::horizontal()
        .id_salt(("grid-horizontal", &id_salt))
        .show(ui, |ui| {
            let mut table = TableBuilder::new(ui)
                .id_salt(("grid", &id_salt))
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
                            let sorted = sort
                                .filter(|order| order.column == column.name)
                                .map(|order| order.descending);
                            if let Some(descending) = sorted {
                                sort_marker(ui, descending);
                            }
                            let label = egui::Label::new(RichText::new(&column.name).strong())
                                .sense(Sense::click())
                                .selectable(false)
                                .truncate();
                            let hover = if sortable {
                                format!("{}\n{}", column.type_name, t("data.sort_hint"))
                            } else {
                                column.type_name.clone()
                            };
                            let response = ui.add(label).on_hover_text(hover);
                            if sortable && response.clicked() {
                                events.push(GridEvent::Sort(column.name.clone()));
                            }
                        });
                    }
                })
                .body(|body| {
                    // Whole cells react to clicks, not just their text.
                    body.rows(row_height, rows.len(), |mut row| {
                        let index = row.index();
                        row.set_selected(state.rows.contains(&index));
                        let (_, response) = row.col(|ui| {
                            let number = (first_number + index as u64).to_string();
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
                                if state.cell == Some((index, column)) {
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
    use sondasql_core::{Column, Value};

    use super::*;

    fn result() -> ResultSet {
        ResultSet {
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
        }
    }

    #[test]
    fn row_selection_with_modifiers() {
        let mut state = GridState::default();
        let none = egui::Modifiers::NONE;
        state.click_row(1, none);
        state.click_row(3, egui::Modifiers::SHIFT);
        assert_eq!(state.rows.iter().copied().collect::<Vec<_>>(), [1, 2, 3]);
        state.click_row(2, egui::Modifiers::COMMAND);
        assert_eq!(state.rows.iter().copied().collect::<Vec<_>>(), [1, 3]);
        state.click_row(4, none);
        assert_eq!(state.rows.iter().copied().collect::<Vec<_>>(), [4]);
    }

    #[test]
    fn copying() {
        let result = result();
        let mut state = GridState::default();
        assert_eq!(state.copy_text(&result, Copy::Cell(0, 1)).unwrap(), "n1");
        assert_eq!(state.copy_text(&result, Copy::Row(1)).unwrap(), "2\tn2\n");
        assert!(state
            .copy_text(&result, Copy::All)
            .unwrap()
            .starts_with("id\tname\n1\tn1\n"));
        assert_eq!(state.copy_text(&result, Copy::Selection), None);
        state.cell = Some((4, 0));
        assert_eq!(state.copy_text(&result, Copy::Selection).unwrap(), "5");
        state.click_row(0, egui::Modifiers::NONE);
        state.click_row(2, egui::Modifiers::SHIFT);
        assert_eq!(
            state.copy_text(&result, Copy::Selection).unwrap(),
            "1\tn1\n2\tn2\n3\tn3\n"
        );
        assert_eq!(state.copy_text(&result, Copy::Cell(99, 0)), None);
    }

    #[test]
    fn reset_forgets_the_selection() {
        let mut state = GridState::default();
        state.click_row(2, egui::Modifiers::NONE);
        state.reset();
        assert!(state.rows.is_empty());
        assert!(state.scroll_to_top);
    }
}
