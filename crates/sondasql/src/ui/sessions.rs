//! Session manager: the saved connections. Passwords go to the system
//! password store through the worker; everything else to `config.toml`.

use egui::RichText;
use sondasql_core::ServerInfo;

use crate::app::{Notice, SondaApp};
use crate::config::{self, AppConfig, Session};
use crate::drivers;
use crate::i18n::{t, tf};
use crate::worker::{Command, Event, RequestId};

use super::theme;

/// State of the session manager window.
#[derive(Default)]
pub struct SessionManager {
    pub open: bool,
    /// The session being edited.
    draft: Option<Draft>,
    /// What to do once unsaved changes are saved or discarded.
    pending: Option<Pending>,
    delete_confirm: bool,
    test: TestState,
    next_request: RequestId,
}

struct Draft {
    session: Session,
    /// Kept as text while typing; checked on save.
    port: String,
    password: String,
    password_state: PasswordState,
    /// The user typed in the password field since the last save.
    password_changed: bool,
    /// The saved version; `None` for a session that was never saved.
    original: Option<Session>,
    show_password: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PasswordState {
    Ready,
    /// Asked the password store, no answer yet.
    Loading,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Pending {
    Select(String),
    New,
    Close,
}

#[derive(Debug, Default)]
enum TestState {
    #[default]
    Idle,
    Running(RequestId),
    Done(Result<ServerInfo, String>),
}

/// What the window asks for while it is drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Request {
    Select(String),
    New,
    Duplicate,
    Save,
    Delete,
    Test,
    /// Connect with this session.
    Open,
    Close,
}

impl Draft {
    fn new(session: Session, original: Option<Session>) -> Self {
        Self {
            port: session.port.to_string(),
            session,
            password: String::new(),
            password_state: PasswordState::Ready,
            password_changed: false,
            original,
            show_password: false,
        }
    }

    /// The edited session, or the translation keys of what is wrong.
    fn build(&self) -> Result<Session, Vec<&'static str>> {
        let mut problems = Vec::new();
        let mut session = self.session.clone();
        session.name = session.name.trim().to_owned();
        session.host = session.host.trim().to_owned();
        session.database = session.database.trim().to_owned();
        if session.name.is_empty() {
            problems.push("sessions.problem_name");
        }
        if session.host.is_empty() {
            problems.push("sessions.problem_host");
        }
        match self.port.trim().parse::<u16>() {
            Ok(port) if port > 0 => session.port = port,
            _ => problems.push("sessions.problem_port"),
        }
        if session.user.is_empty() {
            problems.push("sessions.problem_user");
        }
        if problems.is_empty() {
            Ok(session)
        } else {
            Err(problems)
        }
    }

    fn dirty(&self) -> bool {
        let changed = match (&self.original, self.build()) {
            (Some(original), Ok(session)) => *original != session,
            _ => true,
        };
        changed || self.password_changed
    }
}

impl SessionManager {
    fn dirty(&self) -> bool {
        self.draft.as_ref().is_some_and(Draft::dirty)
    }

    fn draft_id(&self) -> Option<&str> {
        self.draft.as_ref().map(|d| d.session.id.as_str())
    }
}

impl SondaApp {
    /// Opens the window with the first session selected.
    pub(crate) fn open_session_manager(&mut self) {
        self.sessions.open = true;
        if self.sessions.draft.is_none() {
            if let Some(first) = self.config.sessions.first() {
                let id = first.id.clone();
                self.select_session(&id);
            }
        }
    }

    pub(crate) fn session_manager(&mut self, ctx: &egui::Context) {
        if !self.sessions.open {
            return;
        }
        let mut requests = Vec::new();
        let mut open = true;
        let config = &self.config;
        let manager = &mut self.sessions;
        let connecting = self.connections.connecting.is_some();
        egui::Window::new(t("sessions.title"))
            .id(egui::Id::unique("session-manager"))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_size([760.0, 440.0])
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .min_size([560.0, 360.0])
            .show(ctx, |ui| {
                egui::Panel::left("session-list")
                    .resizable(false)
                    .exact_size(210.0)
                    .show(ui, |ui| session_list(ui, config, manager, &mut requests));
                egui::CentralPanel::default().show(ui, |ui| {
                    session_form(ui, manager, connecting, &mut requests)
                });
            });
        if !open {
            requests.push(Request::Close);
        }
        for request in requests {
            self.handle_session_request(request);
        }
        self.unsaved_changes_modal(ctx);
        self.delete_session_modal(ctx);
    }

    fn handle_session_request(&mut self, request: Request) {
        match request {
            Request::Select(id) => self.leave_draft(Pending::Select(id)),
            Request::New => self.leave_draft(Pending::New),
            Request::Close => self.leave_draft(Pending::Close),
            Request::Duplicate => self.duplicate_session(),
            Request::Save => {
                self.save_session();
            }
            Request::Delete => {
                let saved = self
                    .sessions
                    .draft
                    .as_ref()
                    .is_some_and(|d| d.original.is_some());
                if saved {
                    self.sessions.delete_confirm = true;
                } else {
                    // A session that was never saved is simply dropped.
                    self.sessions.draft = None;
                    self.select_first_session();
                }
            }
            Request::Test => self.test_session(),
            Request::Open => self.open_session(),
        }
    }

    /// Saves pending changes, then connects with the session in the form.
    fn open_session(&mut self) {
        if self.connections.connecting.is_some() {
            return;
        }
        let Some(draft) = &self.sessions.draft else {
            return;
        };
        if draft.password_state == PasswordState::Loading || draft.build().is_err() {
            return;
        }
        if draft.dirty() && !self.save_session() {
            return;
        }
        let Some(draft) = &self.sessions.draft else {
            return;
        };
        let Some(session) = draft.original.clone() else {
            return;
        };
        let password = draft.password.clone();
        self.sessions.test = TestState::Idle;
        self.connect(session, &password);
    }

    /// Closes the window after a successful connect; changes are saved.
    pub(crate) fn close_session_manager(&mut self) {
        self.sessions.pending = None;
        self.perform(Pending::Close);
    }

    /// Shows why connecting failed below the form.
    pub(crate) fn session_connection_failed(&mut self, error: String) {
        self.sessions.test = TestState::Done(Err(error));
    }

    /// Does `next` now, or asks first when there are unsaved changes.
    fn leave_draft(&mut self, next: Pending) {
        if self.sessions.dirty() {
            self.sessions.pending = Some(next);
        } else {
            self.perform(next);
        }
    }

    fn perform(&mut self, next: Pending) {
        match next {
            Pending::Select(id) => self.select_session(&id),
            Pending::New => self.new_session(),
            Pending::Close => {
                self.sessions.open = false;
                self.sessions.draft = None;
                self.sessions.test = TestState::Idle;
            }
        }
    }

    fn select_first_session(&mut self) {
        if let Some(id) = self.config.sessions.first().map(|s| s.id.clone()) {
            self.select_session(&id);
        }
    }

    fn select_session(&mut self, id: &str) {
        let Some(session) = self.config.session(id).cloned() else {
            return;
        };
        let mut draft = Draft::new(session.clone(), Some(session.clone()));
        if session.save_password {
            draft.password_state = PasswordState::Loading;
            self.send(Command::LoadPassword {
                session: session.id.clone(),
            });
        }
        self.sessions.draft = Some(draft);
        self.sessions.test = TestState::Idle;
    }

    fn new_session(&mut self) {
        let driver = drivers::default();
        let session = Session {
            id: config::new_session_id(&self.config.sessions),
            name: t("sessions.new_name").to_owned(),
            driver: driver.id().to_owned(),
            port: driver.default_port(),
            ..Session::default()
        };
        self.sessions.draft = Some(Draft::new(session, None));
        self.sessions.test = TestState::Idle;
    }

    fn duplicate_session(&mut self) {
        let Some(draft) = &self.sessions.draft else {
            return;
        };
        let mut session = draft.session.clone();
        session.id = config::new_session_id(&self.config.sessions);
        session.name = tf("sessions.copy_name", &[("name", &draft.session.name)]);
        let password = draft.password.clone();
        let mut copy = Draft::new(session, None);
        copy.port = draft.port.clone();
        copy.password_changed = !password.is_empty();
        copy.password = password;
        self.sessions.draft = Some(copy);
        self.sessions.test = TestState::Idle;
    }

    /// Saves the draft: the session to `config.toml`, the password to the
    /// password store. Returns false if the draft is not valid.
    fn save_session(&mut self) -> bool {
        let Some(draft) = &self.sessions.draft else {
            return false;
        };
        let Ok(session) = draft.build() else {
            return false;
        };
        let password_command = if session.save_password {
            (draft.password_changed || draft.original.is_none()).then(|| Command::StorePassword {
                session: session.id.clone(),
                password: (!draft.password.is_empty()).then(|| draft.password.clone()),
            })
        } else {
            // The password is no longer kept.
            draft
                .original
                .as_ref()
                .is_some_and(|o| o.save_password)
                .then(|| Command::StorePassword {
                    session: session.id.clone(),
                    password: None,
                })
        };
        self.config.upsert_session(session.clone());
        self.save_config();
        if let Some(command) = password_command {
            self.send(command);
        }
        if let Some(draft) = &mut self.sessions.draft {
            draft.port = session.port.to_string();
            draft.session = session.clone();
            draft.original = Some(session);
            draft.password_changed = false;
        }
        true
    }

    fn delete_session(&mut self) {
        let Some(id) = self.sessions.draft_id().map(str::to_owned) else {
            return;
        };
        if self.config.remove_session(&id).is_some() {
            self.save_config();
            self.send(Command::StorePassword {
                session: id,
                password: None,
            });
        }
        self.sessions.draft = None;
        self.select_first_session();
    }

    fn test_session(&mut self) {
        let Some(draft) = &self.sessions.draft else {
            return;
        };
        let Ok(session) = draft.build() else {
            return;
        };
        let request = self.sessions.next_request;
        self.sessions.next_request += 1;
        let command = Command::TestConnection {
            request,
            driver: session.driver.clone(),
            params: session.connect_params(&draft.password),
        };
        self.sessions.test = TestState::Running(request);
        self.send(command);
    }

    /// Applies an answer from the worker to the session manager.
    pub(crate) fn session_event(&mut self, event: Event) {
        match event {
            Event::ConnectionTested { request, result } => {
                if matches!(self.sessions.test, TestState::Running(r) if r == request) {
                    self.sessions.test = TestState::Done(result);
                }
            }
            Event::PasswordLoaded { session, result } => {
                let Some(draft) = &mut self.sessions.draft else {
                    return;
                };
                if draft.session.id != session || draft.password_state != PasswordState::Loading {
                    return;
                }
                match result {
                    Ok(password) => {
                        draft.password = password.unwrap_or_default();
                        draft.password_state = PasswordState::Ready;
                    }
                    Err(error) => {
                        tracing::error!("cannot read a saved password: {error}");
                        draft.password_state = PasswordState::Failed(error);
                    }
                }
            }
            Event::PasswordStored { result, .. } => {
                if let Err(error) = result {
                    tracing::error!("cannot store a password: {error}");
                    self.notice = Some(Notice {
                        text: tf("status.password_store_failed", &[("error", &error)]),
                        error: true,
                    });
                }
            }
            // Open connections are handled by the tree.
            Event::Connected { .. }
            | Event::Databases { .. }
            | Event::Objects { .. }
            | Event::Page { .. } => {}
        }
    }

    fn unsaved_changes_modal(&mut self, ctx: &egui::Context) {
        let Some(next) = self.sessions.pending.clone() else {
            return;
        };
        let Some(draft) = &self.sessions.draft else {
            self.sessions.pending = None;
            return;
        };
        let valid = draft.build().is_ok();
        let name = draft.session.name.clone();
        let mut choice = None;
        let modal = egui::Modal::new(egui::Id::unique("unsaved-session")).show(ctx, |ui| {
            ui.set_max_width(420.0);
            ui.heading(tf("sessions.unsaved_title", &[("name", &name)]));
            ui.add_space(6.0);
            ui.label(t("sessions.unsaved_text"));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(valid, egui::Button::new(t("sessions.save")))
                    .clicked()
                {
                    choice = Some(true);
                }
                if ui.button(t("sessions.discard")).clicked() {
                    choice = Some(false);
                }
                if ui.button(t("common.cancel")).clicked() {
                    self.sessions.pending = None;
                }
            });
        });
        if modal.should_close() {
            self.sessions.pending = None;
        }
        if let Some(save) = choice {
            self.sessions.pending = None;
            if !save || self.save_session() {
                self.perform(next);
            }
        }
    }

    fn delete_session_modal(&mut self, ctx: &egui::Context) {
        if !self.sessions.delete_confirm {
            return;
        }
        let Some(draft) = &self.sessions.draft else {
            self.sessions.delete_confirm = false;
            return;
        };
        let name = draft.session.name.clone();
        let mut delete = false;
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::unique("delete-session")).show(ctx, |ui| {
            ui.set_max_width(420.0);
            ui.heading(tf("sessions.delete_title", &[("name", &name)]));
            ui.add_space(6.0);
            ui.label(t("sessions.delete_text"));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let button = egui::Button::new(
                    RichText::new(t("sessions.delete")).color(theme::ERROR_COLOR),
                );
                if ui.add(button).clicked() {
                    delete = true;
                }
                if ui.button(t("common.cancel")).clicked() {
                    close = true;
                }
            });
        });
        if delete {
            self.sessions.delete_confirm = false;
            self.delete_session();
        } else if close || modal.should_close() {
            self.sessions.delete_confirm = false;
        }
    }
}

fn session_list(
    ui: &mut egui::Ui,
    config: &AppConfig,
    manager: &SessionManager,
    requests: &mut Vec<Request>,
) {
    let draft = manager.draft.as_ref();
    let dirty = manager.dirty();
    egui::Panel::bottom("session-list-buttons")
        .show_separator_line(false)
        .show(ui, |ui| {
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                if ui.button(t("sessions.new")).clicked() {
                    requests.push(Request::New);
                }
                let can_duplicate = draft.is_some_and(|d| d.original.is_some()) && !dirty;
                if ui
                    .add_enabled(can_duplicate, egui::Button::new(t("sessions.duplicate")))
                    .on_disabled_hover_text(t("sessions.duplicate_hint"))
                    .clicked()
                {
                    requests.push(Request::Duplicate);
                }
                if ui
                    .add_enabled(draft.is_some(), egui::Button::new(t("sessions.delete")))
                    .clicked()
                {
                    requests.push(Request::Delete);
                }
            });
        });
    ui.label(RichText::new(t("sessions.list")).strong());
    ui.add_space(4.0);
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // Full-width rows with the names on the left.
            ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
                for session in &config.sessions {
                    let selected = draft.is_some_and(|d| d.session.id == session.id);
                    let label = if selected && dirty {
                        format!("{} *", session.name)
                    } else {
                        session.name.clone()
                    };
                    let response = ui.selectable_label(selected, label);
                    if response.clicked() && !selected {
                        requests.push(Request::Select(session.id.clone()));
                    }
                    // A double click opens the session, as in other clients.
                    if response.double_clicked() && selected {
                        requests.push(Request::Open);
                    }
                }
                if let Some(draft) = draft.filter(|d| d.original.is_none()) {
                    let label = RichText::new(format!("{} *", draft.session.name)).italics();
                    let _ = ui.selectable_label(true, label);
                }
            });
            if config.sessions.is_empty() && draft.is_none() {
                ui.label(RichText::new(t("sessions.empty")).weak());
            }
        });
}

fn session_form(
    ui: &mut egui::Ui,
    manager: &mut SessionManager,
    connecting: bool,
    requests: &mut Vec<Request>,
) {
    let Some(draft) = manager.draft.as_mut() else {
        ui.centered_and_justified(|ui| {
            ui.label(RichText::new(t("sessions.none_selected")).weak());
        });
        return;
    };
    egui::ScrollArea::vertical().show(ui, |ui| {
        egui::Grid::new("session-form")
            .num_columns(2)
            .spacing([12.0, 8.0])
            .show(ui, |ui| form_fields(ui, draft));

        if let PasswordState::Failed(error) = &draft.password_state {
            ui.add_space(4.0);
            ui.colored_label(
                theme::ERROR_COLOR,
                tf("sessions.password_load_failed", &[("error", error)]),
            );
        }
        let build = draft.build();
        if let Err(problems) = &build {
            ui.add_space(4.0);
            for problem in problems {
                ui.colored_label(theme::ERROR_COLOR, t(problem));
            }
        }

        ui.add_space(8.0);
        ui.separator();
        let running = matches!(manager.test, TestState::Running(_));
        let dirty = draft.dirty();
        ui.horizontal_wrapped(|ui| {
            let can_open =
                build.is_ok() && !connecting && draft.password_state != PasswordState::Loading;
            let open = egui::Button::new(RichText::new(t("sessions.open")).strong());
            if ui
                .add_enabled(can_open, open)
                .on_hover_text(t("sessions.open_hint"))
                .clicked()
            {
                requests.push(Request::Open);
            }
            if ui
                .add_enabled(
                    build.is_ok() && dirty,
                    egui::Button::new(t("sessions.save")),
                )
                .clicked()
            {
                requests.push(Request::Save);
            }
            if ui
                .add_enabled(
                    build.is_ok() && !running,
                    egui::Button::new(t("sessions.test")),
                )
                .clicked()
            {
                requests.push(Request::Test);
            }
            if dirty {
                ui.label(RichText::new(t("sessions.unsaved")).weak());
            }
        });
        ui.add_space(4.0);
        if connecting {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(t("sessions.connecting"));
            });
        }
        match &manager.test {
            TestState::Idle => {}
            TestState::Running(_) => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(t("sessions.testing"));
                });
            }
            TestState::Done(Ok(info)) => {
                let key = if info.tls {
                    "sessions.test_ok_tls"
                } else {
                    "sessions.test_ok"
                };
                ui.colored_label(theme::OK_COLOR, tf(key, &[("server", info)]));
            }
            TestState::Done(Err(error)) => {
                ui.add(
                    egui::Label::new(
                        RichText::new(tf("sessions.test_failed", &[("error", error)]))
                            .color(theme::ERROR_COLOR),
                    )
                    .wrap(),
                );
            }
        }
    });
}

fn form_fields(ui: &mut egui::Ui, draft: &mut Draft) {
    let wide = 280.0;
    ui.label(t("sessions.name"));
    ui.add(egui::TextEdit::singleline(&mut draft.session.name).desired_width(wide));
    ui.end_row();

    ui.label(t("sessions.driver"));
    let current = drivers::find(&draft.session.driver);
    egui::ComboBox::from_id_salt("session-driver")
        .selected_text(current.as_ref().map_or("?", |d| d.name()))
        .width(wide)
        .show_ui(ui, |ui| {
            for driver in drivers::all() {
                let selected = driver.id() == draft.session.driver;
                if ui.selectable_label(selected, driver.name()).clicked() && !selected {
                    // Follow the default port unless the user chose another.
                    let old_default = current.as_ref().map(|d| d.default_port().to_string());
                    if old_default.as_deref() == Some(draft.port.trim()) {
                        draft.port = driver.default_port().to_string();
                    }
                    draft.session.driver = driver.id().to_owned();
                }
            }
        });
    ui.end_row();

    ui.label(t("sessions.host"));
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut draft.session.host)
                .desired_width(wide - 130.0)
                .hint_text("localhost"),
        );
        ui.label(t("sessions.port"));
        ui.add(egui::TextEdit::singleline(&mut draft.port).desired_width(60.0));
    });
    ui.end_row();

    ui.label(t("sessions.user"));
    ui.add(egui::TextEdit::singleline(&mut draft.session.user).desired_width(wide));
    ui.end_row();

    ui.label(t("sessions.password"));
    ui.horizontal(|ui| {
        let loading = draft.password_state == PasswordState::Loading;
        let field = egui::TextEdit::singleline(&mut draft.password)
            .password(!draft.show_password)
            .desired_width(wide - 80.0)
            .hint_text(if loading {
                t("sessions.password_loading")
            } else {
                ""
            });
        if ui.add_enabled(!loading, field).changed() {
            draft.password_changed = true;
        }
        ui.checkbox(&mut draft.show_password, t("sessions.show_password"));
    });
    ui.end_row();

    ui.label("");
    ui.checkbox(
        &mut draft.session.save_password,
        t("sessions.save_password"),
    )
    .on_hover_text(t("sessions.save_password_hint"));
    ui.end_row();

    ui.label(t("sessions.database"));
    ui.add(
        egui::TextEdit::singleline(&mut draft.session.database)
            .desired_width(wide)
            .hint_text(t("sessions.database_hint")),
    );
    ui.end_row();

    ui.label(t("sessions.tls"));
    ui.vertical(|ui| {
        ui.checkbox(&mut draft.session.tls, t("sessions.tls_use"));
        ui.add_enabled(
            draft.session.tls,
            egui::Checkbox::new(&mut draft.session.tls_verify, t("sessions.tls_verify")),
        )
        .on_hover_text(t("sessions.tls_verify_hint"));
    });
    ui.end_row();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved() -> Session {
        Session {
            id: "abc".into(),
            name: "Local".into(),
            ..Session::default()
        }
    }

    #[test]
    fn an_unchanged_saved_session_is_clean() {
        let draft = Draft::new(saved(), Some(saved()));
        assert!(!draft.dirty());
        assert_eq!(draft.build().unwrap(), saved());
    }

    #[test]
    fn edits_make_the_draft_dirty() {
        let mut draft = Draft::new(saved(), Some(saved()));
        draft.port = "3307".into();
        assert!(draft.dirty());
        assert_eq!(draft.build().unwrap().port, 3307);

        let mut draft = Draft::new(saved(), Some(saved()));
        draft.password_changed = true;
        assert!(draft.dirty());

        assert!(Draft::new(saved(), None).dirty(), "never saved");
    }

    #[test]
    fn whitespace_is_trimmed_and_does_not_count_as_a_change() {
        let mut draft = Draft::new(saved(), Some(saved()));
        draft.session.name = "  Local ".into();
        draft.session.host = " localhost".into();
        assert!(!draft.dirty());
    }

    #[test]
    fn invalid_fields_are_reported() {
        let mut draft = Draft::new(saved(), None);
        draft.session.name = " ".into();
        draft.session.host = String::new();
        draft.session.user = String::new();
        draft.port = "70000".into();
        assert_eq!(
            draft.build().unwrap_err(),
            vec![
                "sessions.problem_name",
                "sessions.problem_host",
                "sessions.problem_port",
                "sessions.problem_user",
            ]
        );
        draft.port = "0".into();
        assert!(draft.build().is_err());
    }
}
