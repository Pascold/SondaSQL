//! Export window: shown rows as CSV or `INSERT` statements, to a file or
//! the clipboard.

use std::path::Path;

use egui::RichText;
use sondasql_core::export::{self, CsvOptions};
use sondasql_core::ResultSet;

use crate::app::SondaApp;
use crate::i18n::{t, tf};

use super::theme;

/// Export format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Csv,
    Sql,
}

/// Choices that stay for the next export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportOptions {
    pub format: Format,
    pub csv: CsvOptions,
    pub rows_per_insert: usize,
    pub with_database: bool,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            format: Format::Csv,
            csv: CsvOptions::default(),
            rows_per_insert: 100,
            with_database: true,
        }
    }
}

/// An open export window.
pub struct ExportDialog {
    pub result: ResultSet,
    /// Database of the rows, for qualified `INSERT` statements.
    pub database: Option<String>,
    /// Table name in `INSERT` statements and the file name.
    pub table: String,
    /// Driver id, for the SQL dialect.
    pub driver: String,
    /// What is exported, for example "testdb.customers, rows 1–1000".
    pub what: String,
    message: Option<(bool, String)>,
}

impl ExportDialog {
    pub fn new(
        result: ResultSet,
        database: Option<String>,
        table: String,
        driver: String,
        what: String,
    ) -> Self {
        Self {
            result,
            database,
            table,
            driver,
            what,
            message: None,
        }
    }

    fn render(&self, options: &ExportOptions) -> Option<String> {
        match options.format {
            Format::Csv => Some(export::csv(&self.result, &options.csv)),
            Format::Sql => {
                let driver = crate::drivers::find(&self.driver)?;
                let database = self.database.as_deref().filter(|_| options.with_database);
                Some(export::inserts(
                    driver.dialect(),
                    database,
                    self.table.trim(),
                    &self.result,
                    options.rows_per_insert,
                ))
            }
        }
    }
}

/// A file name from a table name: letters, digits, `-`, `_` and `.`.
fn file_name(table: &str, format: Format) -> String {
    let base: String = table
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || "-_.".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    let base = if base.is_empty() {
        "export".into()
    } else {
        base
    };
    match format {
        Format::Csv => format!("{base}.csv"),
        Format::Sql => format!("{base}.sql"),
    }
}

fn write(path: &Path, text: &str) -> std::io::Result<()> {
    std::fs::write(path, text.as_bytes())
}

impl SondaApp {
    pub(crate) fn export_window(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.export else {
            return;
        };
        let options = &mut self.export_options;
        let mut open = true;
        let mut close = false;
        egui::Window::new(t("export.title"))
            .id(egui::Id::unique("export"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(440.0)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(RichText::new(&dialog.what).strong());
                ui.label(
                    RichText::new(tf(
                        "export.rows",
                        &[
                            ("rows", &dialog.result.rows.len()),
                            ("columns", &dialog.result.columns.len()),
                        ],
                    ))
                    .weak(),
                );
                ui.add_space(8.0);
                egui::Grid::new("export-grid")
                    .num_columns(2)
                    .spacing([12.0, 8.0])
                    .show(ui, |ui| {
                        ui.label(t("export.format"));
                        ui.horizontal(|ui| {
                            ui.radio_value(&mut options.format, Format::Csv, "CSV");
                            ui.radio_value(&mut options.format, Format::Sql, "SQL INSERT");
                        });
                        ui.end_row();
                        match options.format {
                            Format::Csv => csv_options(ui, &mut options.csv),
                            Format::Sql => sql_options(ui, dialog, options),
                        }
                    });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button(t("export.to_file")).clicked() {
                        dialog.message = save_to_file(dialog, options);
                    }
                    if ui.button(t("export.to_clipboard")).clicked() {
                        if let Some(text) = dialog.render(options) {
                            ui.ctx().copy_text(text);
                            dialog.message = Some((
                                true,
                                tf("export.copied", &[("rows", &dialog.result.rows.len())]),
                            ));
                        }
                    }
                    if ui.button(t("common.close")).clicked() {
                        close = true;
                    }
                });
                if let Some((ok, message)) = &dialog.message {
                    let color = if *ok {
                        theme::OK_COLOR
                    } else {
                        theme::ERROR_COLOR
                    };
                    ui.add(egui::Label::new(RichText::new(message).color(color)).wrap());
                }
            });
        if !open || close {
            self.export = None;
        }
    }
}

fn csv_options(ui: &mut egui::Ui, csv: &mut CsvOptions) {
    ui.label(t("export.delimiter"));
    ui.horizontal(|ui| {
        ui.radio_value(&mut csv.delimiter, ',', t("export.comma"));
        ui.radio_value(&mut csv.delimiter, ';', t("export.semicolon"));
        ui.radio_value(&mut csv.delimiter, '\t', t("export.tab"));
    });
    ui.end_row();

    ui.label("");
    ui.checkbox(&mut csv.header, t("export.header"));
    ui.end_row();

    ui.label("");
    let mut null_word = csv.null == "NULL";
    if ui.checkbox(&mut null_word, t("export.null_word")).changed() {
        csv.null = if null_word {
            "NULL".into()
        } else {
            String::new()
        };
    }
    ui.end_row();

    ui.label("");
    ui.checkbox(&mut csv.bom, t("export.bom"))
        .on_hover_text(t("export.bom_hint"));
    ui.end_row();
}

fn sql_options(ui: &mut egui::Ui, dialog: &mut ExportDialog, options: &mut ExportOptions) {
    ui.label(t("export.table"));
    ui.text_edit_singleline(&mut dialog.table);
    ui.end_row();

    ui.label(t("export.rows_per_insert"));
    ui.add(egui::DragValue::new(&mut options.rows_per_insert).range(1..=10_000));
    ui.end_row();

    if let Some(database) = &dialog.database {
        ui.label("");
        ui.checkbox(
            &mut options.with_database,
            tf("export.with_database", &[("database", database)]),
        );
        ui.end_row();
    }
}

/// Asks for a file and writes the export; the answer for the window.
fn save_to_file(dialog: &ExportDialog, options: &ExportOptions) -> Option<(bool, String)> {
    let text = dialog.render(options)?;
    let (filter, extension) = match options.format {
        Format::Csv => ("CSV", "csv"),
        Format::Sql => ("SQL", "sql"),
    };
    let path = rfd::FileDialog::new()
        .set_title(t("export.title"))
        .set_file_name(file_name(&dialog.table, options.format))
        .add_filter(filter, &[extension])
        .save_file()?;
    Some(match write(&path, &text) {
        Ok(()) => (
            true,
            tf(
                "export.saved",
                &[
                    ("rows", &dialog.result.rows.len()),
                    ("path", &path.display()),
                ],
            ),
        ),
        Err(error) => (
            false,
            tf(
                "export.failed",
                &[("path", &path.display()), ("error", &error)],
            ),
        ),
    })
}

#[cfg(test)]
mod tests {
    use sondasql_core::{Column, Value};

    use super::*;

    fn dialog() -> ExportDialog {
        ExportDialog::new(
            ResultSet {
                columns: vec![Column {
                    name: "id".into(),
                    type_name: "INT".into(),
                }],
                rows: vec![vec![Value::Int(1)], vec![Value::Null]],
            },
            Some("testdb".into()),
            "orders".into(),
            "mysql".into(),
            "testdb.orders".into(),
        )
    }

    #[test]
    fn file_names_are_safe() {
        assert_eq!(file_name("orders", Format::Csv), "orders.csv");
        assert_eq!(file_name("a/b:c", Format::Sql), "a_b_c.sql");
        assert_eq!(file_name("zażółć", Format::Csv), "zażółć.csv");
        assert_eq!(file_name("", Format::Csv), "export.csv");
    }

    #[test]
    fn rendering_follows_the_options() {
        let dialog = dialog();
        let mut options = ExportOptions::default();
        assert_eq!(dialog.render(&options).unwrap(), "id\r\n1\r\n\r\n");
        options.format = Format::Sql;
        assert_eq!(
            dialog.render(&options).unwrap(),
            "INSERT INTO `testdb`.`orders` (`id`) VALUES\n  (1),\n  (NULL);\n"
        );
        options.with_database = false;
        options.rows_per_insert = 1;
        assert_eq!(
            dialog.render(&options).unwrap(),
            "INSERT INTO `orders` (`id`) VALUES\n  (1);\nINSERT INTO `orders` (`id`) VALUES\n  (NULL);\n"
        );
    }

    #[test]
    fn files_are_written() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.csv");
        write(&path, "a,b\r\n").unwrap();
        assert_eq!(std::fs::read_to_string(path).unwrap(), "a,b\r\n");
    }
}
