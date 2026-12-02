//! Settings window: language, theme and rows per page. Changes apply and
//! are saved at once.

use egui::RichText;

use crate::app::{Action, SondaApp};
use crate::i18n::{t, tf};
use sondasql_core::config::{self, Theme};

use super::{language_choices, theme_label};

impl SondaApp {
    pub(crate) fn settings_window(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        if !self.settings_open {
            return;
        }
        let mut open = true;
        let mut close = false;
        egui::Window::new(t("settings.title"))
            .id(egui::Id::unique("settings"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(380.0)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(RichText::new(t("settings.appearance")).strong());
                ui.add_space(4.0);
                egui::Grid::new("settings-grid")
                    .num_columns(2)
                    .spacing([12.0, 8.0])
                    .show(ui, |ui| {
                        ui.label(t("settings.language"));
                        let current = language_choices()
                            .find(|(language, _)| *language == self.config.language)
                            .map_or("", |(_, label)| label);
                        egui::ComboBox::from_id_salt("settings-language")
                            .selected_text(current)
                            .width(200.0)
                            .show_ui(ui, |ui| {
                                for (language, label) in language_choices() {
                                    if ui
                                        .selectable_label(self.config.language == language, label)
                                        .clicked()
                                    {
                                        actions.push(Action::SetLanguage(language));
                                    }
                                }
                            });
                        ui.end_row();

                        ui.label(t("settings.theme"));
                        ui.horizontal(|ui| {
                            for theme in Theme::ALL {
                                if ui
                                    .radio(self.config.theme == theme, theme_label(theme))
                                    .clicked()
                                {
                                    actions.push(Action::SetTheme(theme));
                                }
                            }
                        });
                        ui.end_row();

                        ui.label(t("settings.page_size"));
                        let mut size = self.config.page_size;
                        let (min, max) = config::PAGE_SIZES;
                        let field = egui::DragValue::new(&mut size).range(min..=max).speed(10);
                        if ui
                            .add(field)
                            .on_hover_text(t("settings.page_size_hint"))
                            .changed()
                        {
                            actions.push(Action::SetPageSize(size));
                        }
                        ui.end_row();
                    });

                ui.add_space(8.0);
                let location = match &self.paths {
                    Some(paths) => tf(
                        "settings.saved_in",
                        &[("path", &paths.config_file().display())],
                    ),
                    None => t("settings.no_folder").to_owned(),
                };
                ui.add(egui::Label::new(RichText::new(location).weak().small()).wrap());
                ui.add_space(8.0);
                // Only as high as the button, so the window keeps its size.
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), 0.0),
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| {
                        if ui.button(t("common.close")).clicked() {
                            close = true;
                        }
                    },
                );
            });
        self.settings_open = open && !close;
    }
}
