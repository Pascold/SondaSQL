//! Menu, status bar, windows and styling.

pub mod about;
pub mod data;
pub mod export;
pub mod grid;
pub mod history;
pub mod query;
pub mod sessions;
pub mod settings;
pub mod structure;
pub mod theme;
pub mod tree;

use egui::{Key, KeyboardShortcut, Modifiers, RichText};

use crate::app::{Action, SondaApp};
use crate::i18n::t;
use sondasql_core::config::{Language, Theme};

/// Ctrl+, (Cmd+, on macOS) opens the settings.
pub const SETTINGS_SHORTCUT: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND, Key::Comma);
/// Ctrl+Q (Cmd+Q on macOS) closes the app.
pub const QUIT_SHORTCUT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Q);
/// F5 reloads the selected tree node.
pub const REFRESH_SHORTCUT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::NONE, Key::F5);
/// Ctrl+O opens the session manager.
pub const SESSIONS_SHORTCUT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::O);
/// Ctrl+T shows the Query tab.
pub const QUERY_SHORTCUT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::T);
/// Ctrl+H opens the query history.
pub const HISTORY_SHORTCUT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::H);

/// Keyboard shortcuts that work everywhere in the window.
pub fn shortcuts(ctx: &egui::Context, actions: &mut Vec<Action>) {
    ctx.input_mut(|input| {
        if input.consume_shortcut(&SETTINGS_SHORTCUT) {
            actions.push(Action::OpenSettings);
        }
        if input.consume_shortcut(&REFRESH_SHORTCUT) {
            actions.push(Action::Refresh);
        }
        if input.consume_shortcut(&SESSIONS_SHORTCUT) {
            actions.push(Action::OpenSessionManager);
        }
        if input.consume_shortcut(&QUERY_SHORTCUT) {
            actions.push(Action::ShowQuery);
        }
        if input.consume_shortcut(&HISTORY_SHORTCUT) {
            actions.push(Action::OpenHistory);
        }
        if input.consume_shortcut(&QUIT_SHORTCUT) {
            actions.push(Action::Quit);
        }
    });
}

pub fn theme_label(theme: Theme) -> &'static str {
    match theme {
        Theme::Dark => t("theme.dark"),
        Theme::Light => t("theme.light"),
        Theme::System => t("theme.system"),
    }
}

/// Every language choice with its label: the system language first.
pub fn language_choices() -> impl Iterator<Item = (Option<Language>, &'static str)> {
    std::iter::once((None, t("language.system")))
        .chain(Language::ALL.map(|language| (Some(language), language.native_name())))
}

impl SondaApp {
    pub(crate) fn menu_bar(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        egui::Panel::top("menu-bar").show(ui, |ui| {
            egui::MenuBar::new().ui(ui, |ui| {
                ui.menu_button(t("menu.file"), |ui| {
                    let sessions = egui::Button::new(t("menu.sessions"))
                        .shortcut_text(ui.ctx().format_shortcut(&SESSIONS_SHORTCUT));
                    if ui.add(sessions).clicked() {
                        actions.push(Action::OpenSessionManager);
                    }
                    let connected = self.connections.current().is_some();
                    if ui
                        .add_enabled(connected, egui::Button::new(t("menu.disconnect")))
                        .clicked()
                    {
                        actions.push(Action::Disconnect);
                    }
                    ui.separator();
                    let settings = egui::Button::new(t("menu.settings"))
                        .shortcut_text(ui.ctx().format_shortcut(&SETTINGS_SHORTCUT));
                    if ui.add(settings).clicked() {
                        actions.push(Action::OpenSettings);
                    }
                    ui.separator();
                    let quit = egui::Button::new(t("menu.quit"))
                        .shortcut_text(ui.ctx().format_shortcut(&QUIT_SHORTCUT));
                    if ui.add(quit).clicked() {
                        actions.push(Action::Quit);
                    }
                });
                ui.menu_button(t("menu.view"), |ui| {
                    let refresh = egui::Button::new(t("menu.refresh"))
                        .shortcut_text(ui.ctx().format_shortcut(&REFRESH_SHORTCUT));
                    if ui
                        .add_enabled(self.connections.selected.is_some(), refresh)
                        .clicked()
                    {
                        actions.push(Action::Refresh);
                    }
                    let connected = self.connections.current().is_some();
                    let query = egui::Button::new(t("menu.query"))
                        .shortcut_text(ui.ctx().format_shortcut(&QUERY_SHORTCUT));
                    if ui.add_enabled(connected, query).clicked() {
                        actions.push(Action::ShowQuery);
                    }
                    let history = egui::Button::new(t("history.menu"))
                        .shortcut_text(ui.ctx().format_shortcut(&HISTORY_SHORTCUT));
                    if ui.add(history).clicked() {
                        actions.push(Action::OpenHistory);
                    }
                    ui.separator();
                    ui.menu_button(t("menu.theme"), |ui| {
                        for theme in Theme::ALL {
                            if ui
                                .radio(self.config.theme == theme, theme_label(theme))
                                .clicked()
                            {
                                actions.push(Action::SetTheme(theme));
                            }
                        }
                    });
                    ui.menu_button(t("menu.language"), |ui| {
                        for (language, label) in language_choices() {
                            if ui.radio(self.config.language == language, label).clicked() {
                                actions.push(Action::SetLanguage(language));
                            }
                        }
                    });
                });
                ui.menu_button(t("menu.help"), |ui| {
                    if ui.button(t("menu.repository")).clicked() {
                        ui.ctx()
                            .open_url(egui::OpenUrl::new_tab(crate::REPOSITORY_URL));
                    }
                    if ui.button(t("menu.report_bug")).clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(format!(
                            "{}/issues/new/choose",
                            crate::REPOSITORY_URL
                        )));
                    }
                    ui.separator();
                    if ui.button(t("menu.about")).clicked() {
                        actions.push(Action::OpenAbout);
                    }
                });
            });
        });
    }

    /// Bottom bar: connection state, the latest message and the version.
    pub(crate) fn status_bar(&self, ui: &mut egui::Ui) {
        egui::Panel::bottom("status-bar").show(ui, |ui| {
            ui.horizontal(|ui| {
                let size = ui.text_style_height(&egui::TextStyle::Body) * 0.6;
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
                let status = self.connection_status();
                let color = if status.is_some() {
                    theme::OK_COLOR
                } else {
                    theme::IDLE_COLOR
                };
                ui.painter().circle_filled(rect.center(), size / 2.0, color);
                match status {
                    Some(text) => ui.label(text),
                    None => ui.label(t("status.not_connected")),
                };

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!("{} v{}", crate::APP_NAME, crate::VERSION)).weak(),
                    );
                    if let Some(notice) = &self.notice {
                        ui.separator();
                        let color = if notice.error {
                            theme::ERROR_COLOR
                        } else {
                            ui.visuals().text_color()
                        };
                        ui.add(
                            egui::Label::new(RichText::new(&notice.text).color(color)).truncate(),
                        )
                        .on_hover_text(&notice.text);
                    }
                });
            });
        });
    }

    /// Shown while no session is open.
    pub(crate) fn welcome(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        egui::CentralPanel::default().show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space((ui.available_height() * 0.25).max(16.0));
                if let Some(logo) = &self.logo {
                    ui.add(egui::Image::new(logo).fit_to_exact_size(egui::vec2(96.0, 96.0)));
                    ui.add_space(8.0);
                }
                ui.label(RichText::new(crate::APP_NAME).strong().size(28.0));
                ui.label(t("welcome.tagline"));
                ui.add_space(16.0);
                let button = egui::Button::new(RichText::new(t("menu.sessions")).size(16.0))
                    .min_size(egui::vec2(220.0, 32.0));
                if ui.add(button).clicked() {
                    actions.push(Action::OpenSessionManager);
                }
                ui.add_space(12.0);
                ui.label(RichText::new(t("welcome.hint")).weak());
            });
        });
    }
}
