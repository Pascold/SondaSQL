//! Open connections: the object tree (server → databases → tables, views
//! and routines, loaded when a node is opened) and the details of the
//! selected node.

use std::collections::HashMap;

use egui::collapsing_header::CollapsingState;
use egui::RichText;
use sondasql_core::edit::statement;
use sondasql_core::{DbObject, ObjectKind, ServerInfo, TableStructure, TlsMode};

use crate::app::{Notice, SondaApp};
use crate::i18n::{t, tf};
use sondasql_core::config::Session;
use sondasql_core::worker::{Command, ConnId, EditError, Event, RequestId};

use super::data::{self, DataRequest, DataView, KeyState};
use super::export::ExportDialog;
use super::query::{self, QueryEditor, QueryRequest, QueryRun, MAX_QUERY_ROWS};
use super::structure::{self, StructureView};
use super::theme;

/// Something that is fetched from the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Loadable<T> {
    NotLoaded,
    Loading(RequestId),
    Loaded(T),
    Failed(String),
}

impl<T> Loadable<T> {
    pub fn loaded(&self) -> Option<&T> {
        match self {
            Loadable::Loaded(value) => Some(value),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatabaseNode {
    pub name: String,
    pub objects: Loadable<Vec<DbObject>>,
}

pub struct OpenConnection {
    pub id: ConnId,
    pub session: Session,
    pub info: ServerInfo,
    pub databases: Loadable<Vec<DatabaseNode>>,
}

impl OpenConnection {
    fn database(&self, name: &str) -> Option<&DatabaseNode> {
        self.databases.loaded()?.iter().find(|db| db.name == name)
    }

    fn database_mut(&mut self, name: &str) -> Option<&mut DatabaseNode> {
        match &mut self.databases {
            Loadable::Loaded(databases) => databases.iter_mut().find(|db| db.name == name),
            _ => None,
        }
    }
}

/// The selected tree node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selection {
    Server(ConnId),
    Database(ConnId, String),
    Object(ConnId, String, DbObject),
}

impl Selection {
    pub fn conn(&self) -> ConnId {
        match self {
            Selection::Server(conn)
            | Selection::Database(conn, _)
            | Selection::Object(conn, _, _) => *conn,
        }
    }
}

// Tabs of the main area. Data exists for tables and views only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ObjectTab {
    #[default]
    Data,
    Structure,
    Info,
    Query,
}

/// The tab shown for `selection` when `wanted` was chosen last: Data only
/// exists for tables and views (otherwise Structure), Structure only for
/// objects (otherwise Info).
fn shown_tab(selection: &Selection, wanted: ObjectTab) -> ObjectTab {
    let object = match selection {
        Selection::Object(_, _, object) => Some(object.kind),
        _ => None,
    };
    match (wanted, object) {
        (ObjectTab::Data, Some(kind)) if !has_rows(kind) => ObjectTab::Structure,
        (ObjectTab::Data | ObjectTab::Structure, None) => ObjectTab::Info,
        (tab, _) => tab,
    }
}

/// Tables and views have rows to show; routines do not.
fn has_rows(kind: ObjectKind) -> bool {
    matches!(kind, ObjectKind::Table | ObjectKind::View)
}

/// A connection being opened from the session manager.
pub struct PendingConnection {
    pub id: ConnId,
    pub session: Session,
}

#[derive(Default)]
pub struct Connections {
    pub list: Vec<OpenConnection>,
    pub selected: Option<Selection>,
    pub connecting: Option<PendingConnection>,
    /// A node chosen while the Data tab has unsaved changes; waits for
    /// the user to discard them or stay.
    pub pending_selection: Option<Selection>,
    /// The rows of the selected table or view.
    pub data: Option<DataView>,
    /// The structure of the selected object.
    pub structure: Option<StructureView>,
    pub tab: ObjectTab,
    /// The query editor of every connection that opened one.
    pub queries: HashMap<ConnId, QueryEditor>,
    next_conn: ConnId,
    next_request: RequestId,
}

impl Connections {
    fn get_mut(&mut self, id: ConnId) -> Option<&mut OpenConnection> {
        self.list.iter_mut().find(|c| c.id == id)
    }

    fn request_id(&mut self) -> RequestId {
        self.next_request += 1;
        self.next_request
    }

    /// The connection of the selected node, or the only one.
    pub fn current(&self) -> Option<&OpenConnection> {
        match &self.selected {
            Some(selection) => self.list.iter().find(|c| c.id == selection.conn()),
            None if self.list.len() == 1 => self.list.first(),
            None => None,
        }
    }
}

/// What the tree asks for while it is drawn.
enum TreeRequest {
    Select(Selection),
    LoadDatabases(ConnId),
    LoadObjects(ConnId, String),
    Disconnect(ConnId),
}

/// Label of an object kind; `None` for tables, which need none.
fn kind_label(kind: ObjectKind) -> Option<&'static str> {
    match kind {
        ObjectKind::Table => None,
        ObjectKind::View => Some(t("tree.view")),
        ObjectKind::Procedure => Some(t("tree.procedure")),
        ObjectKind::Function => Some(t("tree.function")),
    }
}

impl SondaApp {
    /// Opens a connection with the given session and password.
    pub(crate) fn connect(&mut self, session: Session, password: &str) {
        let id = self.connections.next_conn;
        self.connections.next_conn += 1;
        self.send(Command::Connect {
            conn: id,
            driver: session.driver.clone(),
            params: session.connect_params(password),
        });
        self.connections.connecting = Some(PendingConnection { id, session });
    }

    pub(crate) fn disconnect(&mut self, conn: ConnId) {
        self.connections.list.retain(|c| c.id != conn);
        self.connections.queries.remove(&conn);
        if self
            .connections
            .structure
            .as_ref()
            .is_some_and(|v| v.conn == conn)
        {
            self.connections.structure = None;
        }
        if self
            .connections
            .data
            .as_ref()
            .is_some_and(|v| v.conn == conn)
        {
            self.connections.data = None;
        }
        if self
            .connections
            .selected
            .as_ref()
            .is_some_and(|s| s.conn() == conn)
        {
            self.connections.selected = self
                .connections
                .list
                .first()
                .map(|c| Selection::Server(c.id));
        }
        self.send(Command::Disconnect { conn });
    }

    /// Disconnects the connection of the selected node.
    pub(crate) fn disconnect_selected(&mut self) {
        if let Some(conn) = self.connections.current().map(|c| c.id) {
            self.disconnect(conn);
        }
    }

    fn load_databases(&mut self, conn: ConnId) {
        let request = self.connections.request_id();
        let Some(connection) = self.connections.get_mut(conn) else {
            return;
        };
        connection.databases = Loadable::Loading(request);
        self.send(Command::ListDatabases { conn, request });
    }

    fn load_objects(&mut self, conn: ConnId, database: String) {
        let request = self.connections.request_id();
        let Some(node) = self
            .connections
            .get_mut(conn)
            .and_then(|c| c.database_mut(&database))
        else {
            return;
        };
        node.objects = Loadable::Loading(request);
        self.send(Command::ListObjects {
            conn,
            request,
            database,
        });
    }

    /// F5: reloads what the selected node shows.
    pub(crate) fn refresh(&mut self) {
        if let Some(selection) = &self.connections.selected {
            match shown_tab(selection, self.connections.tab) {
                ObjectTab::Data => {
                    // Reloading would throw away unsaved changes.
                    if !self
                        .connections
                        .data
                        .as_ref()
                        .is_some_and(|v| v.has_edits())
                    {
                        self.load_page();
                    }
                    return;
                }
                ObjectTab::Structure => {
                    self.load_structure();
                    return;
                }
                ObjectTab::Query => {
                    let conn = selection.conn();
                    if let Some(editor) = self.connections.queries.get_mut(&conn) {
                        editor.forget_names();
                    }
                }
                ObjectTab::Info => {}
            }
        }
        match self.connections.selected.clone() {
            Some(Selection::Server(conn)) => self.load_databases(conn),
            Some(Selection::Database(conn, database) | Selection::Object(conn, database, _)) => {
                self.load_objects(conn, database);
            }
            None => {}
        }
    }

    /// Applies an answer from the worker to the open connections.
    pub(crate) fn tree_event(&mut self, event: Event) {
        match event {
            Event::Connected { conn, result } => {
                let Some(pending) = self
                    .connections
                    .connecting
                    .take_if(|pending| pending.id == conn)
                else {
                    return;
                };
                match result {
                    Ok(info) => {
                        self.notice = None;
                        self.connections.list.push(OpenConnection {
                            id: conn,
                            session: pending.session,
                            info,
                            databases: Loadable::NotLoaded,
                        });
                        self.connections.selected = Some(Selection::Server(conn));
                        self.load_databases(conn);
                        self.close_session_manager();
                    }
                    Err(error) => {
                        self.send(Command::Disconnect { conn });
                        self.connection_failed(error);
                    }
                }
            }
            Event::Databases {
                conn,
                request,
                result,
            } => {
                let Some(connection) = self.connections.get_mut(conn) else {
                    return;
                };
                if connection.databases != Loadable::Loading(request) {
                    return;
                }
                connection.databases = match result {
                    Ok(names) => Loadable::Loaded(
                        names
                            .into_iter()
                            .map(|name| DatabaseNode {
                                name,
                                objects: Loadable::NotLoaded,
                            })
                            .collect(),
                    ),
                    Err(error) => Loadable::Failed(error),
                };
            }
            Event::Objects {
                conn,
                request,
                database,
                result,
            } => {
                let Some(node) = self
                    .connections
                    .get_mut(conn)
                    .and_then(|c| c.database_mut(&database))
                else {
                    return;
                };
                if node.objects != Loadable::Loading(request) {
                    return;
                }
                node.objects = match result {
                    Ok(objects) => Loadable::Loaded(objects),
                    Err(error) => Loadable::Failed(error),
                };
            }
            Event::Statement {
                conn,
                request,
                index,
                result,
            } => {
                if let Some(editor) = self.connections.queries.get_mut(&conn) {
                    editor.statement_done(request, index, result);
                }
            }
            Event::Structure {
                conn,
                request,
                result,
            } if self
                .connections
                .data
                .as_ref()
                .is_some_and(|v| v.conn == conn && v.key == KeyState::Loading(request)) =>
            {
                if let Some(view) = &mut self.connections.data {
                    view.set_key(match result {
                        Ok(structure) => primary_key(&structure),
                        Err(error) => KeyState::Failed(error),
                    });
                }
            }
            Event::EditsApplied {
                conn,
                request,
                result,
            } => {
                let Some(view) = self
                    .connections
                    .data
                    .as_mut()
                    .filter(|v| v.conn == conn && v.saving == Some(request))
                else {
                    return;
                };
                view.saving = None;
                match result {
                    Ok(count) => {
                        view.preview = None;
                        view.edits.clear();
                        view.saved = Some(count);
                        self.load_page();
                    }
                    Err(error) => {
                        view.preview = None;
                        view.save_error = Some(edit_error_text(&error));
                    }
                }
            }
            Event::Structure {
                conn,
                request,
                result,
            } => {
                let Some(view) = self
                    .connections
                    .structure
                    .as_mut()
                    .filter(|v| v.conn == conn && v.loading == Some(request))
                else {
                    return;
                };
                view.loading = None;
                match result {
                    Ok(structure) => view.show_structure(structure),
                    Err(error) => view.error = Some(error),
                }
            }
            Event::Executed {
                conn,
                request,
                cancelled,
            } => {
                if let Some(editor) = self.connections.queries.get_mut(&conn) {
                    editor.finished(request, cancelled);
                }
            }
            Event::Completions {
                conn,
                request,
                database,
                result,
            } => {
                if let Some(editor) = self.connections.queries.get_mut(&conn) {
                    editor.names_loaded(request, database, result);
                }
            }
            Event::CancelFailed { conn, error } => {
                if let Some(run) = self
                    .connections
                    .queries
                    .get_mut(&conn)
                    .and_then(|editor| editor.run.as_mut())
                {
                    run.cancel_error = Some(error);
                }
            }
            Event::Page {
                conn,
                request,
                result,
            } => {
                let Some(view) = self
                    .connections
                    .data
                    .as_mut()
                    .filter(|v| v.conn == conn && v.loading == Some(request))
                else {
                    return;
                };
                view.loading = None;
                match result {
                    Ok((page, elapsed)) => view.show_page(page, elapsed),
                    Err(error) => view.error = Some(error),
                }
            }
            _ => {}
        }
    }

    /// Left panel with the tree and the details of the selected node.
    pub(crate) fn connections_view(&mut self, ui: &mut egui::Ui) {
        let mut requests = Vec::new();
        egui::Panel::left("object-tree")
            .resizable(true)
            .default_size(280.0)
            .min_size(160.0)
            .show(ui, |ui| {
                egui::ScrollArea::both()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for connection in &self.connections.list {
                            connection_node(
                                ui,
                                connection,
                                self.connections.selected.as_ref(),
                                &mut requests,
                            );
                        }
                    });
            });
        let mut data_requests = Vec::new();
        let mut switch_tab = None;
        let page_size = self.config.page_size;
        let mut query_requests = Vec::new();
        egui::CentralPanel::default().show(ui, |ui| {
            let Some(selection) = self.connections.selected.clone() else {
                self.details(ui);
                return;
            };
            let conn = selection.conn();
            let table = match &selection {
                rows @ Selection::Object(_, _, object) if has_rows(object.kind) => {
                    Some(rows.clone())
                }
                _ => None,
            };
            let mut tabs = Vec::new();
            if table.is_some() {
                tabs.push((ObjectTab::Data, t("tree.tab_data")));
            }
            if matches!(selection, Selection::Object(..)) {
                tabs.push((ObjectTab::Structure, t("tree.tab_structure")));
            }
            tabs.push((ObjectTab::Info, t("tree.tab_info")));
            tabs.push((ObjectTab::Query, t("tree.tab_query")));
            let shown = shown_tab(&selection, self.connections.tab);
            ui.horizontal(|ui| {
                for (tab, label) in tabs {
                    if ui.selectable_label(shown == tab, label).clicked() {
                        switch_tab = Some(tab);
                    }
                }
                ui.separator();
                ui.label(RichText::new(selection_label(&selection, &self.connections)).weak());
            });
            ui.separator();
            match shown {
                ObjectTab::Info => self.details(ui),
                ObjectTab::Data => {
                    let Some(Selection::Object(_, database, object)) = &table else {
                        return;
                    };
                    match self
                        .connections
                        .data
                        .as_mut()
                        .filter(|view| view.is_for(conn, database, &object.name))
                    {
                        Some(view) => data_requests = data::show(ui, view, page_size),
                        None => loading(ui),
                    }
                }
                ObjectTab::Structure => {
                    let Selection::Object(_, database, object) = &selection else {
                        return;
                    };
                    match self
                        .connections
                        .structure
                        .as_mut()
                        .filter(|view| view.is_for(conn, database, &object.name))
                    {
                        Some(view) => structure::show(ui, view),
                        None => loading(ui),
                    }
                }
                ObjectTab::Query => {
                    let database = selection_database(&selection);
                    let editor = self
                        .connections
                        .queries
                        .entry(conn)
                        .or_insert_with(|| QueryEditor::new(conn));
                    query_requests = query::show(ui, editor, database.as_deref());
                }
            }
        });
        if let Some(tab) = switch_tab {
            self.connections.tab = tab;
        }
        for request in query_requests {
            self.query_request(request);
        }

        for request in requests {
            match request {
                TreeRequest::Select(selection) => {
                    // Leaving a table with unsaved changes asks first.
                    let leaves_edits = self.connections.data.as_ref().is_some_and(|view| {
                        view.has_edits()
                            && !matches!(&selection, Selection::Object(conn, database, object)
                                if view.is_for(*conn, database, &object.name))
                    });
                    if leaves_edits {
                        self.connections.pending_selection = Some(selection);
                        continue;
                    }
                    // A database shows its object counts, so load them.
                    if let Selection::Database(conn, name) = &selection {
                        let not_loaded = self
                            .connections
                            .list
                            .iter()
                            .find(|c| c.id == *conn)
                            .and_then(|c| c.database(name))
                            .is_some_and(|db| db.objects == Loadable::NotLoaded);
                        if not_loaded {
                            self.load_objects(*conn, name.clone());
                        }
                    }
                    self.connections.selected = Some(selection);
                }
                TreeRequest::LoadDatabases(conn) => self.load_databases(conn),
                TreeRequest::LoadObjects(conn, database) => self.load_objects(conn, database),
                TreeRequest::Disconnect(conn) => self.disconnect(conn),
            }
        }

        let mut load = false;
        for request in data_requests {
            match request {
                DataRequest::Preview => self.preview_edits(),
                DataRequest::Export => self.export_page(),
                DataRequest::Save => self.save_edits(),
                other => {
                    if let Some(view) = &mut self.connections.data {
                        load |= view.apply(other, page_size);
                    }
                }
            }
        }
        if load {
            self.load_page();
        }
        self.unsaved_edits_modal(ui.ctx());
        self.sync_data_view();
        self.sync_structure_view();
    }

    /// Opens the export window with the rows of the Data tab.
    fn export_page(&mut self) {
        let Some(view) = &self.connections.data else {
            return;
        };
        let Some(page) = &view.page else {
            return;
        };
        let Some(driver) = self.driver_of(view.conn) else {
            return;
        };
        let count = page.rows.rows.len() as u64;
        let what = tf(
            "export.what_page",
            &[
                ("table", &format!("{}.{}", view.database, view.table)),
                ("from", &(view.offset + 1)),
                ("to", &(view.offset + count)),
            ],
        );
        self.export = Some(ExportDialog::new(
            page.rows.clone(),
            Some(view.database.clone()),
            view.table.clone(),
            driver,
            what,
        ));
    }

    /// Driver id of an open connection.
    fn driver_of(&self, conn: ConnId) -> Option<String> {
        self.connections
            .list
            .iter()
            .find(|c| c.id == conn)
            .map(|c| c.session.driver.clone())
    }

    /// Builds the statements for the pending changes and shows them.
    fn preview_edits(&mut self) {
        let Some(view) = &mut self.connections.data else {
            return;
        };
        let Some(driver) = self
            .connections
            .list
            .iter()
            .find(|c| c.id == view.conn)
            .and_then(|c| crate::drivers::find(&c.session.driver))
        else {
            return;
        };
        match view.row_edits() {
            Ok(edits) => {
                let statements = edits
                    .iter()
                    .map(|edit| statement(driver.dialect(), &view.database, &view.table, edit))
                    .collect();
                view.preview = Some(statements);
                view.save_error = None;
            }
            Err(error) => view.save_error = Some(error),
        }
    }

    /// Runs the previewed statements.
    fn save_edits(&mut self) {
        let request = self.connections.request_id();
        let Some(view) = &mut self.connections.data else {
            return;
        };
        let Some(statements) = view.preview.clone() else {
            return;
        };
        view.saving = Some(request);
        view.save_error = None;
        let command = Command::ApplyEdits {
            conn: view.conn,
            request,
            statements,
        };
        self.send(command);
    }

    /// Asks before leaving a table with unsaved changes.
    fn unsaved_edits_modal(&mut self, ctx: &egui::Context) {
        let Some(next) = self.connections.pending_selection.clone() else {
            return;
        };
        let table = self
            .connections
            .data
            .as_ref()
            .map(|v| v.table.clone())
            .unwrap_or_default();
        let mut choice = None;
        let modal = egui::Modal::new(egui::Id::unique("unsaved-edits")).show(ctx, |ui| {
            ui.set_max_width(420.0);
            ui.heading(tf("edit.unsaved_title", &[("table", &table)]));
            ui.add_space(6.0);
            ui.label(t("edit.unsaved_text"));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let discard = egui::Button::new(
                    RichText::new(t("edit.discard_and_leave")).color(theme::ERROR_COLOR),
                );
                if ui.add(discard).clicked() {
                    choice = Some(true);
                }
                if ui.button(t("edit.stay")).clicked() {
                    choice = Some(false);
                }
            });
        });
        if modal.should_close() && choice.is_none() {
            choice = Some(false);
        }
        match choice {
            Some(true) => {
                self.connections.pending_selection = None;
                self.connections.data = None;
                self.connections.selected = Some(next);
            }
            Some(false) => self.connections.pending_selection = None,
            None => {}
        }
    }

    /// Opens the rows of a selected table or view the first time the Data
    /// tab shows it.
    fn sync_data_view(&mut self) {
        if self.connections.tab != ObjectTab::Data {
            return;
        }
        let Some(Selection::Object(conn, database, object)) = &self.connections.selected else {
            return;
        };
        if !has_rows(object.kind) {
            return;
        }
        let current = self
            .connections
            .data
            .as_ref()
            .is_some_and(|view| view.is_for(*conn, database, &object.name));
        if !current {
            let (conn, database, name, kind) =
                (*conn, database.clone(), object.name.clone(), object.kind);
            // Views are read-only; a table needs its primary key first.
            let key_request = (kind == ObjectKind::Table).then(|| self.connections.request_id());
            let key = key_request.map_or(KeyState::View, KeyState::Loading);
            self.connections.data = Some(DataView::new(conn, database.clone(), name.clone(), key));
            self.load_page();
            if let Some(request) = key_request {
                self.send(Command::LoadStructure {
                    conn,
                    request,
                    database,
                    name,
                    kind,
                });
            }
        }
    }

    /// Loads the structure of the selected object the first time the
    /// Structure tab shows it.
    fn sync_structure_view(&mut self) {
        let Some(selection) = &self.connections.selected else {
            return;
        };
        if shown_tab(selection, self.connections.tab) != ObjectTab::Structure {
            return;
        }
        let Selection::Object(conn, database, object) = selection else {
            return;
        };
        let current = self
            .connections
            .structure
            .as_ref()
            .is_some_and(|view| view.is_for(*conn, database, &object.name));
        if !current {
            self.connections.structure = Some(StructureView::new(
                *conn,
                database.clone(),
                object.name.clone(),
                object.kind,
            ));
            self.load_structure();
        }
    }

    fn load_structure(&mut self) {
        let request = self.connections.request_id();
        let Some(view) = &mut self.connections.structure else {
            return;
        };
        view.loading = Some(request);
        let command = Command::LoadStructure {
            conn: view.conn,
            request,
            database: view.database.clone(),
            name: view.name.clone(),
            kind: view.kind,
        };
        self.send(command);
    }

    /// Asks for the page the Data tab wants.
    fn load_page(&mut self) {
        let request = self.connections.request_id();
        let page_size = self.config.page_size;
        let Some(view) = &mut self.connections.data else {
            return;
        };
        view.loading = Some(request);
        let command = Command::SelectPage {
            conn: view.conn,
            request,
            query: view.query(page_size),
        };
        self.send(command);
    }

    fn details(&self, ui: &mut egui::Ui) {
        let Some(selection) = &self.connections.selected else {
            ui.centered_and_justified(|ui| {
                ui.label(RichText::new(t("tree.select_hint")).weak());
            });
            return;
        };
        let Some(connection) = self
            .connections
            .list
            .iter()
            .find(|c| c.id == selection.conn())
        else {
            return;
        };
        match selection {
            Selection::Server(_) => server_details(ui, connection),
            Selection::Database(_, name) => database_details(ui, connection.database(name), name),
            Selection::Object(_, database, object) => {
                ui.heading(&object.name);
                ui.add_space(8.0);
                details_grid(ui, |ui| {
                    row(
                        ui,
                        t("tree.kind"),
                        kind_label(object.kind).unwrap_or(t("tree.table")),
                    );
                    row(ui, t("tree.database"), database);
                    row(ui, t("tree.server"), &connection.session.name);
                });
            }
        }
    }

    /// Runs or cancels statements of the selected connection's editor.
    fn query_request(&mut self, request: QueryRequest) {
        let Some(selection) = self.connections.selected.clone() else {
            return;
        };
        let conn = selection.conn();
        match request {
            QueryRequest::OpenHistory => self.history_window.open = true,
            QueryRequest::LoadNames(database) => {
                let request = self.connections.request_id();
                if let Some(editor) = self.connections.queries.get_mut(&conn) {
                    editor.names_requested(request, &database);
                    self.send(Command::LoadCompletions {
                        conn,
                        request,
                        database,
                    });
                }
            }
            QueryRequest::Export(k) => {
                let Some(rows) = self
                    .connections
                    .queries
                    .get(&conn)
                    .and_then(|editor| editor.result(k))
                    .cloned()
                else {
                    return;
                };
                let Some(driver) = self.driver_of(conn) else {
                    return;
                };
                let what = tf("export.what_result", &[("number", &(k + 1))]);
                let database = selection_database(&selection);
                self.export = Some(ExportDialog::new(
                    rows,
                    database,
                    "result".into(),
                    driver,
                    what,
                ));
            }
            QueryRequest::Cancel => {
                if let Some(run) = self
                    .connections
                    .queries
                    .get_mut(&conn)
                    .and_then(|editor| editor.run.as_mut())
                    .filter(|run| run.running)
                {
                    run.cancel_requested = true;
                    self.send(Command::Cancel { conn });
                }
            }
            QueryRequest::Run(mode) => {
                let request = self.connections.request_id();
                let database = selection_database(&selection);
                let Some(editor) = self.connections.queries.get_mut(&conn) else {
                    return;
                };
                if editor.is_running() {
                    return;
                }
                let statements = editor.statements(mode);
                let texts: Vec<String> = statements.iter().map(|s| s.text.clone()).collect();
                let nothing = texts.is_empty();
                let session = self
                    .connections
                    .list
                    .iter()
                    .find(|c| c.id == conn)
                    .map(|c| c.session.name.clone())
                    .unwrap_or_default();
                editor.start(QueryRun::new(request, database.clone(), statements));
                if nothing {
                    editor.finished(request, false);
                    return;
                }
                self.history.add(
                    sondasql_core::history::now(),
                    &session,
                    database.as_deref(),
                    &texts,
                );
                self.save_history();
                self.send(Command::Execute {
                    conn,
                    request,
                    database,
                    statements: texts,
                    max_rows: MAX_QUERY_ROWS,
                });
            }
        }
    }

    /// Puts `sql` at the end of the current connection's editor and shows
    /// the Query tab.
    pub(crate) fn insert_into_editor(&mut self, sql: &str) {
        if let Some(editor) = self.show_query_tab() {
            editor.append(sql);
        }
    }

    /// Shows the Query tab of the current connection (Ctrl+T).
    pub(crate) fn show_query_tab(&mut self) -> Option<&mut QueryEditor> {
        let Some(conn) = self.connections.current().map(|c| c.id) else {
            self.notice = Some(Notice {
                text: t("history.no_connection").to_owned(),
                error: false,
            });
            return None;
        };
        if self.connections.selected.is_none() {
            self.connections.selected = Some(Selection::Server(conn));
        }
        self.connections.tab = ObjectTab::Query;
        Some(
            self.connections
                .queries
                .entry(conn)
                .or_insert_with(|| QueryEditor::new(conn)),
        )
    }

    /// Status bar text for the current connection.
    pub(crate) fn connection_status(&self) -> Option<String> {
        let connection = self.connections.current()?;
        let key = if connection.info.tls {
            "status.connected_tls"
        } else {
            "status.connected"
        };
        Some(tf(
            key,
            &[
                ("session", &connection.session.name),
                ("server", &connection.info),
            ],
        ))
    }

    fn connection_failed(&mut self, error: String) {
        if self.sessions.open {
            self.session_connection_failed(error);
        } else {
            self.notice = Some(Notice {
                text: tf("sessions.test_failed", &[("error", &error)]),
                error: true,
            });
        }
    }
}

fn connection_node(
    ui: &mut egui::Ui,
    connection: &OpenConnection,
    selected: Option<&Selection>,
    requests: &mut Vec<TreeRequest>,
) {
    let conn = connection.id;
    let id = egui::Id::unique(("tree-connection", conn));
    let state = CollapsingState::load_with_default_open(ui.ctx(), id, true);
    state
        .show_header(ui, |ui| {
            let label = RichText::new(&connection.session.name).strong();
            let response = ui
                .selectable_label(selected == Some(&Selection::Server(conn)), label)
                .on_hover_text(connection.info.to_string());
            if response.clicked() {
                requests.push(TreeRequest::Select(Selection::Server(conn)));
            }
            response.context_menu(|ui| {
                if ui.button(t("tree.refresh")).clicked() {
                    requests.push(TreeRequest::Select(Selection::Server(conn)));
                    requests.push(TreeRequest::LoadDatabases(conn));
                }
                if ui.button(t("menu.disconnect")).clicked() {
                    requests.push(TreeRequest::Disconnect(conn));
                }
            });
        })
        .body(|ui| match &connection.databases {
            Loadable::NotLoaded => requests.push(TreeRequest::LoadDatabases(conn)),
            Loadable::Loading(_) => loading(ui),
            Loadable::Failed(error) => failed(ui, error),
            Loadable::Loaded(databases) => {
                for database in databases {
                    database_node(ui, conn, database, selected, requests);
                }
            }
        });
}

fn database_node(
    ui: &mut egui::Ui,
    conn: ConnId,
    database: &DatabaseNode,
    selected: Option<&Selection>,
    requests: &mut Vec<TreeRequest>,
) {
    let id = egui::Id::unique(("tree-database", conn, &database.name));
    let state = CollapsingState::load_with_default_open(ui.ctx(), id, false);
    let this = Selection::Database(conn, database.name.clone());
    let header = state.show_header(ui, |ui| {
        let response = ui.selectable_label(selected == Some(&this), &database.name);
        if response.clicked() {
            requests.push(TreeRequest::Select(this.clone()));
        }
        response.context_menu(|ui| {
            if ui.button(t("tree.refresh")).clicked() {
                requests.push(TreeRequest::Select(this.clone()));
                requests.push(TreeRequest::LoadObjects(conn, database.name.clone()));
            }
        });
    });
    header.body(|ui| match &database.objects {
        Loadable::NotLoaded => requests.push(TreeRequest::LoadObjects(conn, database.name.clone())),
        Loadable::Loading(_) => loading(ui),
        Loadable::Failed(error) => failed(ui, error),
        Loadable::Loaded(objects) if objects.is_empty() => {
            ui.label(RichText::new(t("tree.empty")).weak().italics());
        }
        Loadable::Loaded(objects) => {
            for object in objects {
                let this = Selection::Object(conn, database.name.clone(), object.clone());
                ui.horizontal(|ui| {
                    if ui
                        .selectable_label(selected == Some(&this), &object.name)
                        .clicked()
                    {
                        requests.push(TreeRequest::Select(this.clone()));
                    }
                    if let Some(kind) = kind_label(object.kind) {
                        ui.label(RichText::new(kind).weak().small());
                    }
                });
            }
        }
    });
}

/// The database queries run in: the selected one, or none for a server.
fn selection_database(selection: &Selection) -> Option<String> {
    match selection {
        Selection::Server(_) => None,
        Selection::Database(_, database) | Selection::Object(_, database, _) => {
            Some(database.clone())
        }
    }
}

/// `Session / database.object` above the tabs.
fn selection_label(selection: &Selection, connections: &Connections) -> String {
    let session = connections
        .list
        .iter()
        .find(|c| c.id == selection.conn())
        .map_or("", |c| c.session.name.as_str());
    match selection {
        Selection::Server(_) => session.to_owned(),
        Selection::Database(_, database) => format!("{session} / {database}"),
        Selection::Object(_, database, object) => {
            format!("{session} / {database}.{}", object.name)
        }
    }
}

/// Edits find rows by the primary key. A key over a column prefix
/// (`name(10)`) does not identify a row, so it counts as none.
fn primary_key(structure: &TableStructure) -> KeyState {
    match structure.indexes.iter().find(|index| index.primary) {
        Some(index) if index.columns.iter().all(|c| !c.contains('(')) => {
            KeyState::Primary(index.columns.clone())
        }
        _ => KeyState::NoKey,
    }
}

fn edit_error_text(error: &EditError) -> String {
    match error {
        EditError::Statement { index, message } => tf(
            "edit.failed_statement",
            &[("number", &(index + 1)), ("message", message)],
        ),
        EditError::RowCount { index, rows } => tf(
            "edit.failed_rows",
            &[("number", &(index + 1)), ("rows", rows)],
        ),
        EditError::Other(message) => tf("edit.failed", &[("message", message)]),
    }
}

fn loading(ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.spinner();
        ui.label(RichText::new(t("tree.loading")).weak());
    });
}

fn failed(ui: &mut egui::Ui, error: &str) {
    ui.add(egui::Label::new(RichText::new(error).color(theme::ERROR_COLOR)).wrap());
}

fn details_grid(ui: &mut egui::Ui, add_rows: impl FnOnce(&mut egui::Ui)) {
    egui::Grid::new("details-grid")
        .num_columns(2)
        .spacing([16.0, 6.0])
        .show(ui, add_rows);
}

fn row(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.label(RichText::new(label).weak());
    ui.label(value);
    ui.end_row();
}

fn server_details(ui: &mut egui::Ui, connection: &OpenConnection) {
    let session = &connection.session;
    let info = &connection.info;
    ui.heading(&session.name);
    ui.add_space(8.0);
    details_grid(ui, |ui| {
        row(ui, t("tree.server"), &info.to_string());
        row(ui, t("tree.version_string"), &info.version_string);
        row(ui, t("tree.address"), &session.connect_params("").address());
        row(ui, t("tree.user"), &session.user);
        let tls = match session.tls_mode() {
            TlsMode::Disabled => t("tree.tls_off"),
            TlsMode::Unverified => t("tree.tls_unverified"),
            TlsMode::Verified => t("tree.tls_verified"),
        };
        row(ui, t("tree.tls"), tls);
        let databases = match &connection.databases {
            Loadable::Loaded(databases) => databases.len().to_string(),
            Loadable::Failed(_) => "–".into(),
            _ => "…".into(),
        };
        row(ui, t("tree.databases"), &databases);
    });
}

fn database_details(ui: &mut egui::Ui, node: Option<&DatabaseNode>, name: &str) {
    ui.heading(name);
    ui.add_space(8.0);
    let Some(objects) = node.and_then(|n| n.objects.loaded()) else {
        match node.map(|n| &n.objects) {
            Some(Loadable::Failed(error)) => failed(ui, error),
            _ => loading(ui),
        }
        return;
    };
    let count = |kind| {
        objects
            .iter()
            .filter(|o| o.kind == kind)
            .count()
            .to_string()
    };
    details_grid(ui, |ui| {
        row(ui, t("tree.tables"), &count(ObjectKind::Table));
        row(ui, t("tree.views"), &count(ObjectKind::View));
        row(ui, t("tree.procedures"), &count(ObjectKind::Procedure));
        row(ui, t("tree.functions"), &count(ObjectKind::Function));
    });
}

#[cfg(test)]
mod tests {
    use sondasql_core::Product;

    use super::*;

    fn connection(id: ConnId) -> OpenConnection {
        OpenConnection {
            id,
            session: Session {
                id: format!("s{id}"),
                name: format!("Session {id}"),
                ..Session::default()
            },
            info: ServerInfo {
                product: Product::MySql,
                version: "8.4.3".into(),
                version_string: "8.4.3".into(),
                tls: false,
            },
            databases: Loadable::Loaded(vec![DatabaseNode {
                name: "testdb".into(),
                objects: Loadable::NotLoaded,
            }]),
        }
    }

    #[test]
    fn current_connection_follows_the_selection() {
        let mut connections = Connections::default();
        assert!(connections.current().is_none());
        connections.list.push(connection(1));
        assert_eq!(connections.current().map(|c| c.id), Some(1), "the only one");
        connections.list.push(connection(2));
        assert!(connections.current().is_none(), "two and none selected");
        connections.selected = Some(Selection::Database(2, "testdb".into()));
        assert_eq!(connections.current().map(|c| c.id), Some(2));
    }

    #[test]
    fn databases_are_found_by_name() {
        let mut conn = connection(1);
        assert!(conn.database("testdb").is_some());
        assert!(conn.database("other").is_none());
        conn.database_mut("testdb").unwrap().objects = Loadable::Loading(5);
        assert_eq!(
            conn.database("testdb").unwrap().objects,
            Loadable::Loading(5)
        );
        conn.databases = Loadable::Failed("gone".into());
        assert!(conn.database("testdb").is_none());
    }

    #[test]
    fn tabs_fall_back_when_the_selection_lacks_them() {
        let object = |kind| {
            Selection::Object(
                1,
                "db".into(),
                DbObject {
                    name: "x".into(),
                    kind,
                },
            )
        };
        let table = object(ObjectKind::Table);
        let routine = object(ObjectKind::Procedure);
        let server = Selection::Server(1);
        assert_eq!(shown_tab(&table, ObjectTab::Data), ObjectTab::Data);
        assert_eq!(shown_tab(&routine, ObjectTab::Data), ObjectTab::Structure);
        assert_eq!(shown_tab(&server, ObjectTab::Data), ObjectTab::Info);
        assert_eq!(shown_tab(&server, ObjectTab::Structure), ObjectTab::Info);
        assert_eq!(shown_tab(&server, ObjectTab::Query), ObjectTab::Query);
        assert_eq!(
            shown_tab(&routine, ObjectTab::Structure),
            ObjectTab::Structure
        );
    }

    #[test]
    fn request_ids_increase() {
        let mut connections = Connections::default();
        let first = connections.request_id();
        assert!(connections.request_id() > first);
    }
}
