//! Application state and the eframe entry point.

use std::sync::Arc;

use crate::config::{self, AppConfig, ConfigError, Language, Theme};
use crate::history::History;
use crate::i18n::{self, t, tf};
use crate::paths::AppPaths;
use crate::secrets::KeyringStore;
use crate::ui::export::{ExportDialog, ExportOptions};
use crate::ui::history::HistoryWindow;
use crate::ui::sessions::SessionManager;
use crate::ui::tree::Connections;
use crate::worker::{Command, Event, Worker};

const LOGO: &[u8] = include_bytes!("../../../assets/icon/sondasql-128.png");

/// Something the user asked for. The UI collects actions while drawing and
/// the app applies them afterwards, so drawing never mutates the state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    OpenSessionManager,
    OpenHistory,
    /// Show the Query tab of the current connection.
    ShowQuery,
    /// F5: reload what the selected tree node shows.
    Refresh,
    /// Close the connection of the selected tree node.
    Disconnect,
    OpenSettings,
    OpenAbout,
    /// `None` follows the system language.
    SetLanguage(Option<Language>),
    SetTheme(Theme),
    /// Rows per page in the Data tab.
    SetPageSize(u32),
    Quit,
}

/// A message in the status bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub text: String,
    pub error: bool,
}

pub struct SondaApp {
    /// `None` when no data folder could be determined; settings then only
    /// last until the app closes.
    pub(crate) paths: Option<AppPaths>,
    pub(crate) config: AppConfig,
    pub(crate) notice: Option<Notice>,
    pub(crate) settings_open: bool,
    pub(crate) about_open: bool,
    pub(crate) logo: Option<egui::TextureHandle>,
    /// `None` if the background runtime could not start.
    worker: Option<Worker>,
    pub(crate) sessions: SessionManager,
    pub(crate) connections: Connections,
    /// The open export window, if any.
    pub(crate) export: Option<ExportDialog>,
    pub(crate) export_options: ExportOptions,
    pub(crate) history: History,
    pub(crate) history_window: HistoryWindow,
}

impl SondaApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        // Messages about an unreadable file are shown in the system language.
        i18n::set_language(i18n::system_language());
        let paths = AppPaths::detect();
        let (config, notice) = match &paths {
            Some(paths) => load_config(&paths.config_file()),
            None => {
                tracing::warn!("no data folder found; settings are not saved");
                (AppConfig::default(), None)
            }
        };
        i18n::set_language(config.language.unwrap_or_else(i18n::system_language));

        let ctx = cc.egui_ctx.clone();
        let (worker, notice) =
            match Worker::start(Arc::new(KeyringStore), move || ctx.request_repaint()) {
                Ok(worker) => (Some(worker), notice),
                Err(error) => {
                    tracing::error!("cannot start the background runtime: {error}");
                    let text = tf("status.worker_failed", &[("error", &error)]);
                    (None, Some(Notice { text, error: true }))
                }
            };

        let paths_history = paths.as_ref().map(AppPaths::history_file);
        let mut app = Self {
            paths,
            config,
            notice,
            settings_open: false,
            about_open: false,
            logo: load_logo(&cc.egui_ctx),
            worker,
            sessions: SessionManager::default(),
            connections: Connections::default(),
            export: None,
            export_options: ExportOptions::default(),
            history: History::load(paths_history),
            history_window: HistoryWindow::default(),
        };
        crate::ui::theme::apply_style(&cc.egui_ctx);
        app.apply_theme(&cc.egui_ctx);
        // Like other clients, start where a connection is chosen.
        app.open_session_manager();
        app
    }

    /// Hands work to the background runtime.
    pub(crate) fn send(&mut self, command: Command) {
        match &self.worker {
            Some(worker) => worker.send(command),
            None => {
                self.notice = Some(Notice {
                    text: t("status.worker_missing").to_owned(),
                    error: true,
                });
            }
        }
    }

    fn process_events(&mut self) {
        let Some(worker) = &self.worker else {
            return;
        };
        let events: Vec<_> = worker.events().collect();
        for event in events {
            match event {
                Event::ConnectionTested { .. }
                | Event::PasswordLoaded { .. }
                | Event::PasswordStored { .. } => self.session_event(event),
                other => self.tree_event(other),
            }
        }
    }

    fn apply_theme(&self, ctx: &egui::Context) {
        ctx.set_theme(match self.config.theme {
            Theme::Dark => egui::ThemePreference::Dark,
            Theme::Light => egui::ThemePreference::Light,
            Theme::System => egui::ThemePreference::System,
        });
    }

    pub(crate) fn save_config(&mut self) {
        let Some(paths) = &self.paths else {
            return;
        };
        if let Err(error) = self.config.save(&paths.config_file()) {
            tracing::error!("cannot save the settings: {error}");
            self.notice = Some(Notice {
                text: tf("status.config_save_failed", &[("error", &error)]),
                error: true,
            });
        }
    }

    fn apply(&mut self, ctx: &egui::Context, action: Action) {
        match action {
            Action::OpenSettings => self.settings_open = true,
            Action::OpenAbout => self.about_open = true,
            Action::OpenSessionManager => self.open_session_manager(),
            Action::OpenHistory => self.history_window.open = true,
            Action::ShowQuery => {
                self.show_query_tab();
            }
            Action::Refresh => self.refresh(),
            Action::Disconnect => self.disconnect_selected(),
            Action::SetLanguage(language) => {
                self.config.language = language;
                i18n::set_language(language.unwrap_or_else(i18n::system_language));
                self.save_config();
            }
            Action::SetPageSize(size) => {
                self.config.page_size = size;
                self.save_config();
            }
            Action::SetTheme(theme) => {
                self.config.theme = theme;
                self.apply_theme(ctx);
                self.save_config();
            }
            Action::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
        }
    }
}

/// Loads `config.toml`. A file that cannot be read is kept as
/// `config.toml.bak` and the defaults are used, with a notice for the
/// status bar.
fn load_config(path: &std::path::Path) -> (AppConfig, Option<Notice>) {
    match AppConfig::load(path) {
        Ok(config) => (config, None),
        Err(error) => {
            tracing::error!("cannot read {}: {error}", path.display());
            let text = match &error {
                ConfigError::Parse(_) | ConfigError::TooNew(_) => match config::back_up(path) {
                    Ok(backup) => tf(
                        "status.config_backup",
                        &[("error", &error), ("backup", &backup.display())],
                    ),
                    Err(_) => tf("status.config_unreadable", &[("error", &error)]),
                },
                _ => tf("status.config_unreadable", &[("error", &error)]),
            };
            (AppConfig::default(), Some(Notice { text, error: true }))
        }
    }
}

/// The application icon as a texture for the welcome screen and the About
/// window. The PNG is embedded and valid; should decoding fail, the logo is
/// simply not shown.
fn load_logo(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let icon = eframe::icon_data::from_png_bytes(LOGO).ok()?;
    let size = [icon.width as usize, icon.height as usize];
    let image = egui::ColorImage::from_rgba_unmultiplied(size, &icon.rgba);
    Some(ctx.load_texture("logo", image, egui::TextureOptions::LINEAR))
}

impl eframe::App for SondaApp {
    /// Only the window size and position are persisted (by eframe, in
    /// `window.ron`); the UI state always starts fresh.
    fn persist_egui_memory(&self) -> bool {
        false
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let mut actions = Vec::new();
        self.process_events();

        crate::ui::shortcuts(&ctx, &mut actions);
        self.menu_bar(ui, &mut actions);
        self.status_bar(ui);
        if self.connections.list.is_empty() {
            self.welcome(ui, &mut actions);
        } else {
            self.connections_view(ui);
        }
        self.session_manager(&ctx);
        self.settings_window(&ctx, &mut actions);
        self.about_window(&ctx);
        self.export_window(&ctx);
        self.history_window(&ctx);

        for action in actions {
            self.apply(&ctx, action);
        }
    }
}
