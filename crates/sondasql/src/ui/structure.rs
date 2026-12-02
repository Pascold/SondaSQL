//! Structure tab: columns, indexes, foreign keys and the `CREATE` statement
//! of a table, view or routine. The lists use the result grid, so they can
//! be selected and copied like data.

use egui::RichText;
use sondasql_core::{
    Column, ColumnInfo, ForeignKeyInfo, IndexInfo, ObjectKind, ResultSet, TableStructure, Value,
};

use crate::i18n::{t, tf};
use sondasql_core::worker::{ConnId, RequestId};

use super::grid::{self, GridState};
use super::{query, theme};

/// Parts of the Structure tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Columns,
    Indexes,
    ForeignKeys,
    Create,
}

/// The structure of one object.
pub struct StructureView {
    pub conn: ConnId,
    pub database: String,
    pub name: String,
    pub kind: ObjectKind,
    pub loading: Option<RequestId>,
    pub error: Option<String>,
    structure: Option<TableStructure>,
    /// Columns, indexes and foreign keys as grids.
    lists: [ResultSet; 3],
    grids: [GridState; 3],
    part: Part,
}

impl StructureView {
    pub fn new(conn: ConnId, database: String, name: String, kind: ObjectKind) -> Self {
        Self {
            conn,
            database,
            name,
            kind,
            loading: None,
            error: None,
            structure: None,
            lists: Default::default(),
            grids: Default::default(),
            part: if kind == ObjectKind::Table || kind == ObjectKind::View {
                Part::Columns
            } else {
                Part::Create
            },
        }
    }

    pub fn is_for(&self, conn: ConnId, database: &str, name: &str) -> bool {
        self.conn == conn && self.database == database && self.name == name
    }

    pub fn show_structure(&mut self, structure: TableStructure) {
        self.lists = [
            columns_list(&structure.columns),
            indexes_list(&structure.indexes),
            foreign_keys_list(&structure.foreign_keys, &self.database),
        ];
        for grid in &mut self.grids {
            grid.reset();
        }
        self.structure = Some(structure);
        self.error = None;
    }

    /// Parts the object has: routines only have their statement.
    fn parts(&self) -> Vec<Part> {
        match self.kind {
            ObjectKind::Table => vec![
                Part::Columns,
                Part::Indexes,
                Part::ForeignKeys,
                Part::Create,
            ],
            ObjectKind::View => vec![Part::Columns, Part::Create],
            ObjectKind::Procedure | ObjectKind::Function => vec![Part::Create],
        }
    }
}

fn text(value: &str) -> Value {
    Value::Text(value.to_owned())
}

fn list(headers: &[&str], rows: Vec<Vec<Value>>) -> ResultSet {
    ResultSet {
        columns: headers
            .iter()
            .map(|key| Column {
                name: t(key).to_owned(),
                type_name: String::new(),
            })
            .collect(),
        rows,
    }
}

fn columns_list(columns: &[ColumnInfo]) -> ResultSet {
    list(
        &[
            "structure.name",
            "structure.type",
            "structure.nullable",
            "structure.default",
            "structure.extra",
            "structure.collation",
            "structure.comment",
        ],
        columns
            .iter()
            .map(|column| {
                vec![
                    text(&column.name),
                    text(&column.data_type),
                    text(if column.nullable {
                        t("structure.yes")
                    } else {
                        t("structure.no")
                    }),
                    default_value(column),
                    text(&column.extra),
                    column.collation.as_deref().map_or(Value::Null, text),
                    text(&column.comment),
                ]
            })
            .collect(),
    )
}

/// The default as one text for both servers: MariaDB says `NULL` for a
/// nullable column without a default, MySQL gives no value. A column that
/// cannot be NULL and has no default shows nothing.
fn default_value(column: &ColumnInfo) -> Value {
    match column.default.as_deref() {
        Some(default) => text(default),
        None if column.nullable => text("NULL"),
        None => text(""),
    }
}

fn index_kind(index: &IndexInfo) -> &'static str {
    if index.primary {
        t("structure.primary")
    } else if index.method.eq_ignore_ascii_case("FULLTEXT") {
        "FULLTEXT"
    } else if index.method.eq_ignore_ascii_case("SPATIAL") {
        "SPATIAL"
    } else if index.unique {
        t("structure.unique")
    } else {
        t("structure.index")
    }
}

fn indexes_list(indexes: &[IndexInfo]) -> ResultSet {
    list(
        &[
            "structure.name",
            "structure.kind",
            "structure.columns",
            "structure.method",
        ],
        indexes
            .iter()
            .map(|index| {
                vec![
                    text(&index.name),
                    text(index_kind(index)),
                    text(&index.columns.join(", ")),
                    text(&index.method),
                ]
            })
            .collect(),
    )
}

/// `table (a, b)`, with the database only when it is another one.
fn reference(key: &ForeignKeyInfo, database: &str) -> String {
    let table = if key.referenced_database == database {
        key.referenced_table.clone()
    } else {
        format!("{}.{}", key.referenced_database, key.referenced_table)
    };
    format!("{table} ({})", key.referenced_columns.join(", "))
}

fn foreign_keys_list(keys: &[ForeignKeyInfo], database: &str) -> ResultSet {
    list(
        &[
            "structure.name",
            "structure.columns",
            "structure.references",
            "structure.on_update",
            "structure.on_delete",
        ],
        keys.iter()
            .map(|key| {
                vec![
                    text(&key.name),
                    text(&key.columns.join(", ")),
                    text(&reference(key, database)),
                    text(&key.on_update),
                    text(&key.on_delete),
                ]
            })
            .collect(),
    )
}

/// Draws the Structure tab.
pub fn show(ui: &mut egui::Ui, view: &mut StructureView) {
    if let Some(error) = &view.error {
        ui.add(egui::Label::new(RichText::new(error).color(theme::ERROR_COLOR)).wrap());
    }
    let Some(structure) = &view.structure else {
        if view.loading.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(t("tree.loading"));
            });
        }
        return;
    };
    let labels: Vec<(Part, String)> = view
        .parts()
        .into_iter()
        .map(|part| {
            let label = match part {
                Part::Columns => tf(
                    "structure.tab_columns",
                    &[("count", &structure.columns.len())],
                ),
                Part::Indexes => tf(
                    "structure.tab_indexes",
                    &[("count", &structure.indexes.len())],
                ),
                Part::ForeignKeys => tf(
                    "structure.tab_foreign_keys",
                    &[("count", &structure.foreign_keys.len())],
                ),
                Part::Create => t("structure.tab_create").to_owned(),
            };
            (part, label)
        })
        .collect();
    let mut chosen = view.part;
    let loading = view.loading.is_some();
    ui.horizontal(|ui| {
        for (part, label) in labels {
            if ui.selectable_label(chosen == part, label).clicked() {
                chosen = part;
            }
        }
        if loading {
            ui.spinner();
        }
    });
    view.part = chosen;
    ui.separator();
    let list = match view.part {
        Part::Columns => 0,
        Part::Indexes => 1,
        Part::ForeignKeys => 2,
        Part::Create => {
            create_statement(ui, &structure.create_statement);
            return;
        }
    };
    if view.lists[list].rows.is_empty() {
        ui.label(RichText::new(t("structure.none")).weak());
        return;
    }
    let id = ("structure", view.conn, &view.database, &view.name, list);
    grid::show(
        ui,
        id,
        &view.lists[list],
        &mut view.grids[list],
        1,
        false,
        None,
        None,
    );
}

fn create_statement(ui: &mut egui::Ui, statement: &str) {
    if ui.button(t("structure.copy")).clicked() {
        ui.ctx().copy_text(statement.to_owned());
    }
    let dark = ui.visuals().dark_mode;
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    egui::ScrollArea::both()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, _wrap: f32| {
                let job = query::highlight(text.as_str(), &font, ui.visuals().text_color(), dark);
                ui.fonts_mut(|fonts| fonts.layout_job(job))
            };
            // Read-only, but the text can be selected and copied.
            let mut text = statement;
            ui.add(
                egui::TextEdit::multiline(&mut text)
                    .code_editor()
                    .desired_width(f32::INFINITY)
                    .layouter(&mut layouter),
            );
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn structure() -> TableStructure {
        TableStructure {
            columns: vec![ColumnInfo {
                name: "id".into(),
                data_type: "int(11)".into(),
                nullable: false,
                default: None,
                extra: "auto_increment".into(),
                collation: None,
                comment: String::new(),
            }],
            indexes: vec![IndexInfo {
                name: "PRIMARY".into(),
                primary: true,
                unique: true,
                method: "BTREE".into(),
                columns: vec!["id".into()],
            }],
            foreign_keys: vec![ForeignKeyInfo {
                name: "fk".into(),
                columns: vec!["a".into(), "b".into()],
                referenced_database: "other".into(),
                referenced_table: "parent".into(),
                referenced_columns: vec!["x".into(), "y".into()],
                on_update: "RESTRICT".into(),
                on_delete: "CASCADE".into(),
            }],
            create_statement: "CREATE TABLE t (id int)".into(),
        }
    }

    #[test]
    fn lists_are_built_from_the_structure() {
        let mut view = StructureView::new(1, "db".into(), "t".into(), ObjectKind::Table);
        view.show_structure(structure());
        assert_eq!(view.lists[0].rows[0][0], Value::Text("id".into()));
        assert_eq!(
            view.lists[0].rows[0][3],
            Value::Text(String::new()),
            "no default"
        );
        assert_eq!(view.lists[1].rows[0][2], Value::Text("id".into()));
        assert_eq!(
            view.lists[2].rows[0][2],
            Value::Text("other.parent (x, y)".into())
        );
        assert_eq!(view.lists[2].rows[0][1], Value::Text("a, b".into()));
    }

    #[test]
    fn parts_follow_the_kind() {
        let table = StructureView::new(1, "db".into(), "t".into(), ObjectKind::Table);
        assert_eq!(table.parts().len(), 4);
        assert_eq!(table.part, Part::Columns);
        let routine = StructureView::new(1, "db".into(), "p".into(), ObjectKind::Procedure);
        assert_eq!(routine.parts(), [Part::Create]);
        assert_eq!(routine.part, Part::Create);
        let view = StructureView::new(1, "db".into(), "v".into(), ObjectKind::View);
        assert_eq!(view.parts(), [Part::Columns, Part::Create]);
    }

    #[test]
    fn references_skip_the_own_database() {
        let key = &structure().foreign_keys[0];
        assert_eq!(reference(key, "other"), "parent (x, y)");
    }
}
