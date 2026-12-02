//! History window: search the statements run before and put one back into
//! the editor.

use egui::RichText;

use crate::app::{Notice, SondaApp};
use crate::i18n::{t, tf};
use sondasql_core::history;

use super::theme;

/// State of the history window.
#[derive(Default)]
pub struct HistoryWindow {
    pub open: bool,
    filter: String,
    confirm_clear: bool,
}

impl SondaApp {
    pub(crate) fn history_window(&mut self, ctx: &egui::Context) {
        if !self.history_window.open {
            return;
        }
        let mut open = true;
        let mut insert = None;
        let mut clear = false;
        let now = history::now();
        let window = &mut self.history_window;
        let entries = &self.history;
        egui::Window::new(t("history.title"))
            .id(egui::Id::unique("history"))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_size([640.0, 420.0])
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut window.filter)
                            .hint_text(t("history.filter"))
                            .desired_width(320.0),
                    );
                    ui.label(
                        RichText::new(tf("history.count", &[("count", &entries.len())])).weak(),
                    );
                    if window.confirm_clear {
                        let button = egui::Button::new(
                            RichText::new(t("history.clear_confirm")).color(theme::ERROR_COLOR),
                        );
                        if ui.add(button).clicked() {
                            clear = true;
                            window.confirm_clear = false;
                        }
                        if ui.button(t("common.cancel")).clicked() {
                            window.confirm_clear = false;
                        }
                    } else if ui
                        .add_enabled(!entries.is_empty(), egui::Button::new(t("history.clear")))
                        .clicked()
                    {
                        window.confirm_clear = true;
                    }
                });
                ui.label(RichText::new(t("history.hint")).weak().small());
                ui.separator();
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let mut any = false;
                        for entry in entries.search(&window.filter).take(500) {
                            any = true;
                            let (key, amount) = history::age(now, entry.time);
                            let place = match &entry.database {
                                Some(database) => format!("{} / {database}", entry.session),
                                None => entry.session.clone(),
                            };
                            ui.label(
                                RichText::new(format!("{} · {place}", tf(key, &[("n", &amount)])))
                                    .weak()
                                    .small(),
                            );
                            let first_line = entry.sql.lines().next().unwrap_or_default();
                            let more = entry.sql.lines().count() > 1;
                            let text = if more {
                                format!("{first_line} …")
                            } else {
                                first_line.to_owned()
                            };
                            let response = ui
                                .add(
                                    egui::Label::new(RichText::new(text).monospace())
                                        .truncate()
                                        .sense(egui::Sense::click()),
                                )
                                .on_hover_text(&entry.sql);
                            if response.clicked() {
                                insert = Some(entry.sql.clone());
                            }
                            ui.add_space(4.0);
                        }
                        if !any {
                            ui.label(RichText::new(t("history.empty")).weak());
                        }
                    });
            });
        self.history_window.open = open;
        if clear {
            self.history.clear();
            self.save_history();
        }
        if let Some(sql) = insert {
            self.insert_into_editor(&sql);
        }
    }

    /// Writes the history file; a failure shows in the status bar.
    pub(crate) fn save_history(&mut self) {
        if let Err(error) = self.history.save() {
            tracing::error!("cannot save the query history: {error}");
            self.notice = Some(Notice {
                text: tf("history.save_failed", &[("error", &error)]),
                error: true,
            });
        }
    }
}
