//! The result grid shared by the Data, Query and Structure tabs: only the
//! visible rows are drawn, cells and rows can be selected and copied, and in
//! the Data tab cells can be edited and rows added and deleted.

use std::collections::{BTreeMap, BTreeSet};
use std::hash::Hash;

use egui::{Color32, Key, RichText, Sense};
use egui_extras::{Column as GridColumn, TableBuilder};
use sondasql_core::{ResultSet, SortOrder, Value};

use crate::i18n::t;
use sondasql_core::clipboard;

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

/// Changes to the rows of a grid that are not saved yet. Rows are counted
/// as shown: the loaded rows first, then the new ones.
#[derive(Debug, Default)]
pub struct GridEdits {
    /// Editing is possible (the table has a primary key).
    pub enabled: bool,
    /// New values of loaded rows, by (row, column).
    pub changed: BTreeMap<(usize, usize), Value>,
    /// Loaded rows to delete.
    pub deleted: BTreeSet<usize>,
    /// New rows; `None` keeps the column's default.
    pub inserted: Vec<Vec<Option<Value>>>,
    editing: Option<Editing>,
}

/// A cell being typed in.
#[derive(Debug)]
struct Editing {
    row: usize,
    column: usize,
    text: String,
    /// Give the field the keyboard focus in the next frame.
    focus: bool,
}

/// What to copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Copy {
    Cell(usize, usize),
    Row(usize),
    Selection,
    All,
}

/// Clicks and keys in the grid, applied after it is drawn.
enum GridEvent {
    Cell(usize, usize),
    RowNumber(usize, egui::Modifiers),
    Copy(Copy),
    Sort(String),
    StartEdit(usize, usize),
    Commit(String),
    CancelEdit,
    SetNull(usize, usize),
    SetDefault(usize, usize),
    Revert(usize, usize),
    ToggleDelete(usize),
}

impl GridState {
    /// New rows arrived: forget the selection and scroll to the top.
    pub fn reset(&mut self) {
        *self = Self {
            scroll_to_top: true,
            ..Self::default()
        };
    }

    /// Selected rows, or the row of the selected cell.
    pub fn selected_rows(&self) -> Vec<usize> {
        if self.rows.is_empty() {
            self.cell.map(|(row, _)| row).into_iter().collect()
        } else {
            self.rows.iter().copied().collect()
        }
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

/// What a cell shows with the pending changes.
#[derive(Debug, PartialEq)]
enum Shown<'a> {
    Value(&'a Value),
    /// A new row's column left to its default.
    Default,
}

impl GridEdits {
    pub fn is_empty(&self) -> bool {
        self.changed.is_empty() && self.deleted.is_empty() && self.inserted.is_empty()
    }

    /// Rows that will be updated, inserted or deleted.
    pub fn row_count(&self) -> usize {
        let updated: BTreeSet<usize> = self
            .changed
            .keys()
            .map(|(row, _)| *row)
            .filter(|row| !self.deleted.contains(row))
            .collect();
        updated.len() + self.deleted.len() + self.inserted.len()
    }

    pub fn clear(&mut self) {
        let enabled = self.enabled;
        *self = Self {
            enabled,
            ..Self::default()
        };
    }

    /// Adds an empty row: every column keeps its default (an
    /// `AUTO_INCREMENT` key, for example) until a cell is edited.
    pub fn add_row(&mut self, columns: usize) {
        self.inserted.push(vec![None; columns]);
        self.editing = None;
    }

    /// Deletes loaded rows (or undoes their deletion) and drops new ones.
    pub fn toggle_delete(&mut self, loaded: usize, rows: &[usize]) {
        let mut new_rows: Vec<usize> = Vec::new();
        for &row in rows {
            if row < loaded {
                if !self.deleted.remove(&row) {
                    self.deleted.insert(row);
                }
            } else {
                new_rows.push(row - loaded);
            }
        }
        // From the back, so the other indexes stay valid.
        new_rows.sort_unstable();
        for index in new_rows.into_iter().rev() {
            if index < self.inserted.len() {
                self.inserted.remove(index);
            }
        }
        self.editing = None;
    }

    fn shown<'a>(&'a self, result: &'a ResultSet, row: usize, column: usize) -> Shown<'a> {
        let loaded = result.rows.len();
        if row < loaded {
            Shown::Value(
                self.changed
                    .get(&(row, column))
                    .unwrap_or(&result.rows[row][column]),
            )
        } else {
            match &self.inserted[row - loaded][column] {
                Some(value) => Shown::Value(value),
                None => Shown::Default,
            }
        }
    }

    /// Only text can be typed; binary values can be set to NULL.
    fn editable(&self, result: &ResultSet, row: usize, column: usize) -> bool {
        self.enabled
            && !self.deleted.contains(&row)
            && !matches!(
                result.rows.get(row).map(|r| &r[column]),
                Some(Value::Bytes(_))
            )
    }

    fn set(&mut self, result: &ResultSet, row: usize, column: usize, value: Option<Value>) {
        let loaded = result.rows.len();
        if row < loaded {
            let original = &result.rows[row][column];
            match value {
                Some(value) if !same(&value, original) => {
                    self.changed.insert((row, column), value);
                }
                _ => {
                    self.changed.remove(&(row, column));
                }
            }
        } else if let Some(cells) = self.inserted.get_mut(row - loaded) {
            cells[column] = value;
        }
    }

    fn start_edit(&mut self, result: &ResultSet, row: usize, column: usize) {
        if !self.editable(result, row, column) {
            return;
        }
        let text = match self.shown(result, row, column) {
            Shown::Value(Value::Null) | Shown::Default => String::new(),
            Shown::Value(value) => value.to_text(),
        };
        self.editing = Some(Editing {
            row,
            column,
            text,
            focus: true,
        });
    }

    fn apply(&mut self, result: &ResultSet, event: &GridEvent) {
        match *event {
            GridEvent::StartEdit(row, column) => self.start_edit(result, row, column),
            GridEvent::Commit(ref text) => {
                if let Some(editing) = self.editing.take() {
                    let value = Value::Text(text.clone());
                    self.set(result, editing.row, editing.column, Some(value));
                }
            }
            GridEvent::CancelEdit => self.editing = None,
            GridEvent::SetNull(row, column) => self.set(result, row, column, Some(Value::Null)),
            GridEvent::SetDefault(row, column) => self.set(result, row, column, None),
            GridEvent::Revert(row, column) => {
                self.changed.remove(&(row, column));
            }
            GridEvent::ToggleDelete(row) => self.toggle_delete(result.rows.len(), &[row]),
            _ => {}
        }
    }
}

/// Typed text equals a loaded value when it reads the same; NULL only
/// equals NULL.
fn same(new: &Value, original: &Value) -> bool {
    match (new, original) {
        (Value::Null, Value::Null) => true,
        (Value::Null, _) | (_, Value::Null) => false,
        (new, original) => new.to_text() == original.to_text(),
    }
}

/// Draws `result` and handles selection and copying (also Ctrl+C), and with
/// `edits` the editing of cells. Row numbers start at `first_number`. With
/// `sortable`, returns the column whose header was clicked; `sort` marks
/// the sorted column.
#[allow(clippy::too_many_arguments)]
pub fn show(
    ui: &mut egui::Ui,
    id_salt: impl Hash + std::fmt::Debug,
    result: &ResultSet,
    state: &mut GridState,
    first_number: u64,
    sortable: bool,
    sort: Option<&SortOrder>,
    mut edits: Option<&mut GridEdits>,
) -> Option<String> {
    let typing = edits.as_ref().is_some_and(|e| e.editing.is_some());
    // F2 or Enter edits the selected cell.
    if let (Some(edits), Some((row, column)), false) = (edits.as_deref_mut(), state.cell, typing) {
        // Asked before `input_mut`: egui's context must not be locked twice.
        let nothing_focused = ui.memory(|m| m.focused().is_none());
        let key = ui.input_mut(|i| {
            i.consume_key(egui::Modifiers::NONE, Key::F2)
                || (nothing_focused && i.consume_key(egui::Modifiers::NONE, Key::Enter))
        });
        if key {
            edits.start_edit(result, row, column);
        }
    }

    let events = table(
        ui,
        id_salt,
        result,
        state,
        first_number,
        sortable,
        sort,
        edits.as_deref_mut(),
    );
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
            other => {
                if let Some(edits) = edits.as_deref_mut() {
                    edits.apply(result, &other);
                }
            }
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

/// Background tints of pending changes.
struct Tints {
    changed: Color32,
    deleted: Color32,
    inserted: Color32,
}

impl Tints {
    fn new(dark: bool) -> Self {
        let alpha = if dark { 60 } else { 70 };
        Self {
            changed: Color32::from_rgba_unmultiplied(0xE6, 0xA2, 0x17, alpha),
            deleted: Color32::from_rgba_unmultiplied(0xE0, 0x4F, 0x4F, alpha),
            inserted: Color32::from_rgba_unmultiplied(0x3D, 0xB8, 0x5C, alpha),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn table(
    ui: &mut egui::Ui,
    id_salt: impl Hash + std::fmt::Debug,
    result: &ResultSet,
    state: &mut GridState,
    first_number: u64,
    sortable: bool,
    sort: Option<&SortOrder>,
    mut edits: Option<&mut GridEdits>,
) -> Vec<GridEvent> {
    let mut events = Vec::new();
    let columns = &result.columns;
    let loaded = result.rows.len();
    let total = loaded + edits.as_ref().map_or(0, |e| e.inserted.len());
    let row_height = ui.text_style_height(&egui::TextStyle::Body) + 6.0;
    let selection_fill = ui.visuals().selection.bg_fill.gamma_multiply(0.6);
    let weak = ui.visuals().weak_text_color();
    let tints = Tints::new(ui.visuals().dark_mode);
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
                    body.rows(row_height, total, |mut row| {
                        let index = row.index();
                        let new_row = index >= loaded;
                        let deleted = edits.as_ref().is_some_and(|e| e.deleted.contains(&index));
                        row.set_selected(state.rows.contains(&index));
                        let (_, response) = row.col(|ui| {
                            if new_row || deleted {
                                let tint = if deleted {
                                    tints.deleted
                                } else {
                                    tints.inserted
                                };
                                ui.painter().rect_filled(ui.max_rect(), 0.0, tint);
                            }
                            let number = if new_row {
                                "*".to_owned()
                            } else {
                                (first_number + index as u64).to_string()
                            };
                            ui.add(
                                egui::Label::new(RichText::new(number).weak()).selectable(false),
                            );
                        });
                        if response.clicked() {
                            let modifiers = click_modifiers(&response.ctx);
                            events.push(GridEvent::RowNumber(index, modifiers));
                        }
                        let editable_rows = edits.as_ref().is_some_and(|e| e.enabled);
                        row_menu(
                            &response,
                            index,
                            None,
                            editable_rows,
                            new_row,
                            deleted,
                            &mut events,
                        );
                        for column in 0..columns.len() {
                            let typing = edits
                                .as_deref_mut()
                                .and_then(|e| e.editing.as_mut())
                                .filter(|e| e.row == index && e.column == column);
                            if let Some(editing) = typing {
                                row.col(|ui| editor_cell(ui, editing, &mut events));
                                continue;
                            }
                            let shown = match edits.as_deref() {
                                Some(edits) => edits.shown(result, index, column),
                                None => Shown::Value(&result.rows[index][column]),
                            };
                            let changed = edits
                                .as_ref()
                                .is_some_and(|e| e.changed.contains_key(&(index, column)));
                            let (_, response) = row.col(|ui| {
                                let tint = if deleted {
                                    Some(tints.deleted)
                                } else if new_row {
                                    Some(tints.inserted)
                                } else if changed {
                                    Some(tints.changed)
                                } else {
                                    None
                                };
                                if let Some(tint) = tint {
                                    ui.painter().rect_filled(ui.max_rect(), 0.0, tint);
                                }
                                if state.cell == Some((index, column)) {
                                    ui.painter().rect_filled(ui.max_rect(), 2.0, selection_fill);
                                }
                                let (text, number) = match shown {
                                    Shown::Default => {
                                        (RichText::new("DEFAULT").italics().color(weak), false)
                                    }
                                    Shown::Value(value) if value.is_null() => {
                                        (RichText::new("NULL").italics().color(weak), false)
                                    }
                                    Shown::Value(value) => (
                                        RichText::new(value.to_cell_text(CELL_CHARS)),
                                        value.is_number(),
                                    ),
                                };
                                let text = if deleted { text.strikethrough() } else { text };
                                let label = egui::Label::new(text).selectable(false).truncate();
                                if number {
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
                            if editable_rows && response.double_clicked() {
                                events.push(GridEvent::StartEdit(index, column));
                            }
                            row_menu(
                                &response,
                                index,
                                Some((column, changed)),
                                editable_rows,
                                new_row,
                                deleted,
                                &mut events,
                            );
                        }
                    });
                });
        });
    events
}

/// A text field in place of a cell: Enter or leaving it keeps the text,
/// Esc throws it away.
fn editor_cell(ui: &mut egui::Ui, editing: &mut Editing, events: &mut Vec<GridEvent>) {
    let response = ui.add(
        egui::TextEdit::singleline(&mut editing.text)
            .desired_width(f32::INFINITY)
            .margin(egui::Margin::symmetric(2, 0)),
    );
    if std::mem::take(&mut editing.focus) {
        response.request_focus();
    }
    if response.lost_focus() {
        if ui.input(|i| i.key_pressed(Key::Escape)) {
            events.push(GridEvent::CancelEdit);
        } else {
            events.push(GridEvent::Commit(editing.text.clone()));
        }
    }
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

/// Context menu of a cell (`cell` = column and whether it was changed) or
/// a row number: copying, and with editing the changes.
fn row_menu(
    response: &egui::Response,
    row: usize,
    cell: Option<(usize, bool)>,
    editable: bool,
    new_row: bool,
    deleted: bool,
    events: &mut Vec<GridEvent>,
) {
    response.context_menu(|ui| {
        if let Some((column, changed)) = cell {
            if editable && !deleted {
                if ui.button(t("edit.edit_value")).clicked() {
                    events.push(GridEvent::StartEdit(row, column));
                }
                if ui.button(t("edit.set_null")).clicked() {
                    events.push(GridEvent::SetNull(row, column));
                }
                if new_row && ui.button(t("edit.set_default")).clicked() {
                    events.push(GridEvent::SetDefault(row, column));
                }
                if changed && ui.button(t("edit.revert_value")).clicked() {
                    events.push(GridEvent::Revert(row, column));
                }
                ui.separator();
            }
            if !new_row && ui.button(t("data.copy_value")).clicked() {
                events.push(GridEvent::Copy(Copy::Cell(row, column)));
            }
        }
        if !new_row {
            if ui.button(t("data.copy_row")).clicked() {
                events.push(GridEvent::Copy(Copy::Row(row)));
            }
            if ui.button(t("data.copy_selection")).clicked() {
                events.push(GridEvent::Copy(Copy::Selection));
            }
            if ui.button(t("data.copy_all")).clicked() {
                events.push(GridEvent::Copy(Copy::All));
            }
        }
        if editable {
            ui.separator();
            let label = if deleted {
                t("edit.restore_row")
            } else {
                t("edit.delete_row")
            };
            if ui.button(label).clicked() {
                events.push(GridEvent::ToggleDelete(row));
            }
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

    #[test]
    fn editing_cells() {
        let result = result();
        let mut edits = GridEdits {
            enabled: true,
            ..GridEdits::default()
        };
        edits.start_edit(&result, 0, 1);
        assert_eq!(edits.editing.as_ref().unwrap().text, "n1");
        edits.apply(&result, &GridEvent::Commit("new".into()));
        assert_eq!(edits.changed[&(0, 1)], Value::Text("new".into()));
        // Typing the old value again undoes the change.
        edits.start_edit(&result, 0, 1);
        edits.apply(&result, &GridEvent::Commit("n1".into()));
        assert!(edits.changed.is_empty());
        edits.apply(&result, &GridEvent::SetNull(1, 0));
        assert_eq!(edits.changed[&(1, 0)], Value::Null);
        edits.apply(&result, &GridEvent::Revert(1, 0));
        assert!(edits.is_empty());
        // Esc keeps the old value.
        edits.start_edit(&result, 2, 1);
        edits.apply(&result, &GridEvent::CancelEdit);
        assert!(edits.is_empty() && edits.editing.is_none());
    }

    #[test]
    fn adding_and_deleting_rows() {
        let result = result();
        let mut edits = GridEdits {
            enabled: true,
            ..GridEdits::default()
        };
        edits.add_row(2);
        assert!(edits.editing.is_none());
        edits.start_edit(&result, 5, 0);
        edits.apply(&result, &GridEvent::Commit("7".into()));
        assert_eq!(edits.inserted[0], vec![Some(Value::Text("7".into())), None]);
        assert_eq!(edits.shown(&result, 5, 1), Shown::Default);
        edits.apply(&result, &GridEvent::SetDefault(5, 0));
        assert_eq!(edits.inserted[0][0], None);
        edits.add_row(2);
        edits.apply(&result, &GridEvent::ToggleDelete(1));
        assert_eq!(edits.row_count(), 3, "two new rows and one deleted");
        // Deleting new rows drops them; deleting a deleted row restores it.
        edits.toggle_delete(5, &[5, 6, 1]);
        assert!(edits.is_empty());
        edits.apply(&result, &GridEvent::SetNull(3, 1));
        edits.toggle_delete(5, &[3]);
        assert_eq!(edits.row_count(), 1, "a deleted row is not also updated");
        edits.clear();
        assert!(edits.enabled && edits.is_empty());
    }

    #[test]
    fn binary_cells_are_not_typed_in() {
        let result = ResultSet {
            columns: result().columns,
            rows: vec![vec![Value::Bytes(vec![1]), Value::Null]],
        };
        let mut edits = GridEdits {
            enabled: true,
            ..GridEdits::default()
        };
        edits.start_edit(&result, 0, 0);
        assert!(edits.editing.is_none());
        edits.start_edit(&result, 0, 1);
        assert_eq!(
            edits.editing.as_ref().unwrap().text,
            "",
            "NULL edits as empty"
        );
        let disabled = GridEdits::default();
        assert!(!disabled.editable(&result, 0, 1));
    }
}
