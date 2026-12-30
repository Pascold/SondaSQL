import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  Activity,
  CalendarClock,
  Database,
  Eye,
  FunctionSquare,
  Gauge,
  Home,
  Info,
  ListOrdered, Network,
  PanelLeftOpen,
  Puzzle,
  Search,
  Server,
  Shapes,
  SquareFunction,
  SquareTerminal,
  Table2,
  TableProperties,
  UsersRound,
  Zap,
} from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { PanelImperativeHandle } from "react-resizable-panels";

import { ExportDialog } from "@/components/export/ExportDialog";
import { CsvImportDialog } from "@/components/export/CsvImportDialog";
import { ImportDialog } from "@/components/export/ImportDialog";
import { MaintenanceDialog } from "@/components/tree/MaintenanceDialog";
import { OperationDialog } from "@/components/tree/OperationDialog";
import { CopyTablesDialog } from "@/components/export/CopyTablesDialog";
import { ObjectExportDialog } from "@/components/export/ObjectExportDialog";
import { FavoritesDialog, NewFavoriteDialog } from "@/components/query/FavoritesDialog";
import { HistoryDialog } from "@/components/query/HistoryDialog";
import { EveryRowDialog } from "@/components/query/EveryRowDialog";
import { ParamsDialog } from "@/components/query/ParamsDialog";
import { QueryTab } from "@/components/query/QueryTab";
import { SessionManager } from "@/components/sessions/SessionManager";
import { AboutDialog } from "@/components/shell/AboutDialog";
import { MenuBar, type MenuActions } from "@/components/shell/MenuBar";
import { QuickOpen } from "@/components/shell/QuickOpen";
import { SettingsDialog } from "@/components/shell/SettingsDialog";
import { Sidebar } from "@/components/shell/Sidebar";
import { StatusBar } from "@/components/shell/StatusBar";
import { transactionOf, useTransactions } from "@/stores/transactions";
import { TabBar, type TabInfo } from "@/components/shell/TabBar";
import { ErrorBoundary } from "@/components/shell/ErrorBoundary";
import { SyntaxOf } from "@/components/query/syntax";
import { closeTab, disconnect as disconnectGuarded, guardWindowClose, UnsavedDialogs } from "@/components/shell/UnsavedDialogs";
import { Welcome } from "@/components/shell/Welcome";
import { InfoView } from "@/components/tabs/InfoView";
import { ProcessesTab } from "@/components/tabs/ProcessesTab";
import { SearchTab } from "@/components/tabs/SearchTab";
import { UsersTab } from "@/components/tabs/UsersTab";
import { DropHint, type DropPlan } from "@/components/shell/DropHint";
import { DiagramTab } from "@/components/diagram/DiagramTab";
import { VariablesTab } from "@/components/tabs/VariablesTab";
import { CompareDialog } from "@/components/structure/CompareDialog";
import { DataCompareDialog } from "@/components/structure/DataCompareDialog";
import { ObjectEditor } from "@/components/structure/ObjectEditor";
import { showObject, showTable } from "@/components/structure/StructureView";
import { TableDesigner } from "@/components/structure/TableDesigner";
import { ObjectTab } from "@/components/tabs/ObjectTab";
import { Button } from "@/components/ui/button";
import { ResizableHandle, ResizablePanel, ResizablePanelGroup } from "@/components/ui/resizable";
import { useShortcuts } from "@/hooks/useShortcuts";
import { keymapOf, useKeymap } from "@/lib/keymap";
import { api, type Release, type Settings, type Startup } from "@/lib/api";
import { filesApi } from "@/lib/files";
import { TreeDrag, treeEdge, type DropPlace } from "@/lib/dropTarget";
import { I18nContext, makeI18n, type I18n } from "@/lib/i18n";
import { applyTheme } from "@/lib/theme";
import { listenToWorker, onWorkerEvent, type ObjectKind } from "@/lib/worker";
import { showError, useApp, type AppNotice } from "@/stores/app";
import { importsApi, isRowsFile, type ImportFile } from "@/lib/imports";
import { connectionOf, useConnections, type Node } from "@/stores/connections";
import { useData } from "@/stores/data";
import { loadRecentFiles, openFile, restoreEditors, saveFile, watchEditors } from "@/stores/editors";
import { formatQuery } from "@/stores/tools";
import { isModified, useQueries } from "@/stores/query";
import { useStructure } from "@/stores/structure";
import { tabConn, useTabs, type Tab } from "@/stores/tabs";
import { useDiagrams } from "@/stores/diagram";
import { useDrivers } from "@/stores/drivers";

const SIDEBAR_KEY = "sondasql.sidebar";

/** Width and visibility of the side panel, kept by the web view. */
function loadSidebar(): { width: number; collapsed: boolean } {
  try {
    const saved = JSON.parse(localStorage.getItem(SIDEBAR_KEY) ?? "null");
    if (saved && typeof saved.width === "number") return saved;
  } catch {
    // A broken value only loses the width.
  }
  return { width: 260, collapsed: false };
}

export function App() {
  const [startup, setStartup] = useState<Startup | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  useEffect(() => {
    listenToWorker();
    api.startup().then(setStartup, (error) => setFailed(String(error)));
  }, []);
  if (failed) return <p className="selectable p-6 text-destructive">{failed}</p>;
  if (!startup) return null;
  return <Shell startup={startup} />;
}

function Shell({ startup }: { startup: Startup }) {
  const { app, dataFolder } = startup;
  const [settings, setSettings] = useState<Settings>(startup.settings);
  useEffect(() => useKeymap.getState().set(keymapOf(settings.shortcuts)), [settings.shortcuts]);
  const [i18n, setI18n] = useState<I18n>(() => makeI18n(startup.texts.language, startup.texts.texts));
  const settingsPage = useApp((s) => s.settingsPage);
  const [aboutOpen, setAboutOpen] = useState(false);
  const notice = useApp((s) => s.notice);
  const setNotice = useApp((s) => s.setNotice);
  const { tabs, active, activate } = useTabs();
  const connections = useConnections((s) => s.list);
  const selected = useConnections((s) => s.selected);

  // Like other clients, SondaSQL starts where a connection is chosen.
  useEffect(() => {
    if (startup.notice) setNotice(startup.notice);
    useApp.getState().setSessionManagerOpen(true);
  }, [startup.notice, setNotice]);

  // Worker events update the open connections. A new connection shows its
  // server details, like a click on it.
  useEffect(
    () =>
      onWorkerEvent((event) => {
        // Each store gets the event, also when another one fails on it.
        for (const store of [useConnections, useData, useQueries, useStructure, useDiagrams, useTransactions]) {
          try {
            store.getState().handle(event);
          } catch (error) {
            console.error("a worker event could not be handled", event.type, error);
          }
        }
        if (event.type === "connected" && "Ok" in event.result) {
          const opened = useConnections.getState().list.some((c) => c.id === event.conn);
          if (opened) {
            useTabs.getState().openNode({ kind: "server", conn: event.conn });
            restoreEditors(event.conn);
          }
        }
      }),
    [],
  );

  // Query editors are kept for the next connect.
  useEffect(() => watchEditors(), []);
  useEffect(() => loadRecentFiles(), []);
  useEffect(() => {
    useDrivers.getState().load();
  }, []);

  // The window starts hidden and is shown with the right theme, so it never
  // flashes white.
  useEffect(() => applyTheme(settings.theme), [settings.theme]);
  useEffect(() => useApp.setState({ pageSize: settings.pageSize }), [settings.pageSize]);
  useEffect(() => useApp.setState({ restoreTabs: settings.restoreTabs }), [settings.restoreTabs]);
  useEffect(() => useApp.setState({ confirmEveryRow: settings.confirmEveryRow }), [settings.confirmEveryRow]);
  // A newer release, found on start or by the daily check.
  const [release, setRelease] = useState<Release | null>(null);
  useEffect(() => {
    api.latestRelease().then((found) => found && setRelease(found), () => {});
    const unlisten = api.onUpdate(setRelease);
    return () => {
      unlisten.then((stop) => stop());
    };
  }, []);
  useEffect(() => {
    getCurrentWindow().show().catch(() => {});
  }, []);
  // Closing the window asks first while a Data tab has unsaved changes.
  useEffect(() => {
    const unlisten = guardWindowClose();
    return () => {
      unlisten.then((stop) => stop());
    };
  }, []);

  const changeSettings = useCallback(
    (next: Settings) => {
      const languageChanged = next.language !== settings.language;
      setSettings(next);
      api.saveSettings(next).then(setSettings, (error) => setNotice({ text: String(error) }));
      if (languageChanged) {
        api.texts(next.language).then((reply) => setI18n(makeI18n(reply.language, reply.texts)));
      }
    },
    [settings, setNotice],
  );

  const sidebarRef = useRef<PanelImperativeHandle | null>(null);
  const [sidebar] = useState(loadSidebar);
  const [sidebarCollapsed, setSidebarCollapsed] = useState(sidebar.collapsed);
  const toggleSidebar = useCallback(() => {
    const panel = sidebarRef.current;
    if (!panel) return;
    if (panel.isCollapsed()) panel.expand();
    else panel.collapse();
  }, []);
  useEffect(() => {
    if (sidebar.collapsed) sidebarRef.current?.collapse();
  }, [sidebar.collapsed]);

  const activeTab = tabs.find((tab) => tab.id === active);
  /** The node commands like Refresh work on: the active tab's, else the
   *  selected one. */
  const currentNode: Node | null = !activeTab || activeTab.kind === "welcome"
    ? selected
    : activeTab.kind === "info" || activeTab.kind === "object"
      ? activeTab.node
      : { kind: "server", conn: activeTab.conn };
  const currentConnection = connectionOf(connections, currentNode?.conn);
  const queryTab = activeTab?.kind === "query" ? activeTab.id : null;
  const queryRun = useQueries((s) => (queryTab ? s.tabs[queryTab]?.run : null));

  /** Ctrl+T: a new query editor for the current connection, in the
   *  database of the selected node. */
  const openQuery = () => {
    if (!currentConnection) {
      setNotice({ key: "shell.query_needs_connection", args: {} });
      return;
    }
    const node = activeTab?.kind === "info" || activeTab?.kind === "object" ? activeTab.node : selected;
    // Without a selected database, the one the session opens with.
    const selectedDatabase = node && node.kind !== "server" && node.conn === currentConnection.id ? node.database : null;
    const database = selectedDatabase ?? (currentConnection.session.database || null);
    useTabs.getState().openQuery(currentConnection.id, database);
  };

  /** The connection and database a new editor for a file runs in. */
  const queryTarget = () => {
    if (!currentConnection) {
      setNotice({ key: "shell.query_needs_connection", args: {} });
      return null;
    }
    if (activeTab?.kind === "query") {
      return { conn: activeTab.conn, database: useQueries.getState().tabs[activeTab.id]?.database ?? null };
    }
    const node = activeTab?.kind === "info" || activeTab?.kind === "object" ? activeTab.node : selected;
    const selectedDatabase = node && node.kind !== "server" && node.conn === currentConnection.id ? node.database : null;
    return { conn: currentConnection.id, database: selectedDatabase ?? (currentConnection.session.database || null) };
  };
  const openSqlFile = (path?: string) => {
    const target = queryTarget();
    if (target) openFile(target.conn, target.database, path);
  };
  const saveSqlFile = queryTab ? (as: boolean) => void saveFile(queryTab, as) : null;
  /** What files dropped on the window do: those with rows go into the import
   *  window, one at a time, with the table in sight; SQL files open in query
   *  editors. An open import window takes the file for itself. A table or a
   *  database of the tree under the cursor takes the rows, whatever is
   *  open. */
  const planDrop = (paths: string[], over: DropPlace | null): DropPlan => {
    const app = useApp.getState();
    const rows = paths.find(isRowsFile);
    const scripts = paths.filter((path) => !isRowsFile(path));
    const take = (path: string, use: (file: ImportFile) => void) => () => {
      importsApi.dropped(path).then(use, showError);
    };
    if (app.importRunning) return { key: "drop.running", run: null };
    const { csvImport, importTarget } = app;
    if (csvImport) {
      if (!rows) return { key: "drop.only_rows", run: null };
      return { key: "drop.choose", run: take(rows, (file) => useApp.setState({ csvImport: { ...csvImport, file } })) };
    }
    if (importTarget) {
      if (scripts.length === 0) return { key: "drop.only_sql", run: null };
      return { key: "drop.choose", run: take(scripts[0], (importDropped) => useApp.setState({ importDropped })) };
    }
    const overConnection = rows && over ? connectionOf(useConnections.getState().list, over.conn) : undefined;
    const connection = overConnection ?? currentConnection;
    if (!connection) return { key: "drop.needs_connection", run: null };
    // Another window that waits for an answer comes first.
    if (document.querySelector("[role=dialog], [role=alertdialog]")) return { key: "drop.window", run: null };
    const open = () => scripts.forEach((path) => openSqlFile(path));
    if (!rows) return { key: "drop.open", run: open };
    if (connection.session.read_only) return { key: "csv.read_only", run: null, tree: true };
    const conn = connection.id;
    const node = activeTab?.kind === "info" || activeTab?.kind === "object" ? activeTab.node : selected;
    const place = node && node.kind !== "server" && node.conn === conn ? node : null;
    const database = overConnection ? over!.database : (place?.database ?? "");
    const shown = place?.kind === "object" && place.object.kind === "table" ? place.object.name : "";
    const table = overConnection ? over!.table : shown;
    const show = take(rows, (file) => useApp.setState({ csvImport: { conn, database, table, file } }));
    return {
      key: table ? "drop.import_into" : overConnection ? "drop.import_database" : "drop.import",
      args: { table: `${database}.${table}`, database },
      tree: true,
      run: () => {
        open();
        show();
      },
    };
  };
  const planNow = useRef(planDrop);
  planNow.current = planDrop;
  const [dragged, setDragged] = useState<{ plan: DropPlan; paths: string[] } | null>(null);
  useEffect(() => {
    let drag: TreeDrag | null = null;
    let over: DropPlace | null = null;
    const end = () => {
      drag?.end();
      drag = null;
    };
    const unlisten = getCurrentWebview().onDragDropEvent(({ payload }) => {
      if (payload.type === "enter") {
        end();
        // Text or a picture from another program is no file.
        const { paths } = payload;
        if (paths.length === 0) return;
        over = null;
        const show = () => setDragged({ plan: planNow.current(paths, over), paths });
        show();
        if (!paths.some(isRowsFile)) return;
        drag = new TreeDrag((place) => {
          over = place;
          show();
        });
        drag.at(payload.position.x, payload.position.y);
      } else if (payload.type === "over") {
        drag?.at(payload.position.x, payload.position.y);
      } else {
        if (payload.type === "drop") drag?.at(payload.position.x, payload.position.y);
        end();
        setDragged(null);
        if (payload.type === "drop" && payload.paths.length > 0) planNow.current(payload.paths, over).run?.();
      }
    });
    return () => {
      end();
      unlisten.then((stop) => stop());
    };
  }, []);

  const quit = useCallback(() => {
    getCurrentWindow().close().catch(() => {});
  }, []);

  const disconnect = currentConnection ? () => disconnectGuarded(currentConnection.id) : null;
  // F5 reloads what the active tab shows: the rows of a Data tab, else the
  // children of the node in the tree.
  const dataTab = activeTab?.kind === "object" && activeTab.view === "data" ? activeTab.id : null;
  const structureTab = activeTab?.kind === "object" && activeTab.view === "structure" ? activeTab.id : null;
  const dataView = useData((s) => (dataTab ? s.views[dataTab] : undefined));
  const refresh = dataTab
    ? () => useData.getState().reload(dataTab)
    : structureTab
      ? () => useStructure.getState().reload(structureTab)
    : activeTab?.kind === "diagram"
      ? () => useDiagrams.getState().reload(activeTab.id)
    : queryTab

      ? () => useQueries.getState().loadNames(queryTab, true)
      : currentNode
        ? () => useConnections.getState().refresh(currentNode)
        : null;
  const queryStatus =
    queryRun && !queryRun.running && queryRun.statements.length > 0
      ? i18n.tf("query.finished", {
          done: queryRun.done.length,
          count: queryRun.statements.length,
          seconds: (queryRun.seconds ?? 0).toFixed(3),
        })
      : null;
  const page = dataView?.page;
  const pageStatus = page
    ? `${
        page.result.rowCount === 0
          ? i18n.t("data.no_rows")
          : i18n.tf(page.hasMore ? "data.rows_more" : "data.rows", {
              from: dataView.offset + 1,
              to: dataView.offset + page.result.rowCount,
            })
      } · ${i18n.tf("data.time", { seconds: page.seconds.toFixed(3) })}`
    : null;

  const actions: MenuActions = {
    openSessions: () => useApp.getState().setSessionManagerOpen(true),
    openObject: () => useApp.setState({ quickOpen: true }),
    openQuery,
    openFile: () => openSqlFile(),
    openRecent: (path) => openSqlFile(path),
    clearRecent: () => {
      filesApi.clearRecent().then(loadRecentFiles, (error) => setNotice({ text: String(error) }));
    },
    importFile: currentConnection && !currentConnection.session.read_only
      ? () => {
          const node = activeTab?.kind === "info" || activeTab?.kind === "object" ? activeTab.node : selected;
          const database = node && node.kind !== "server" && node.conn === currentConnection.id ? node.database : null;
          useApp.setState({ importTarget: { conn: currentConnection.id, database } });
        }
      : null,
    saveFile: saveSqlFile,
    openHistory: () => useApp.setState({ historyOpen: true }),
    openFavorites: () => useApp.setState({ favoritesOpen: true }),
    disconnect,
    refresh,
    openSettings: () => useApp.setState({ settingsPage: "general" }),
    openAbout: () => setAboutOpen(true),
    toggleSidebar,
    quit,
    setTheme: (theme) => changeSettings({ ...settings, theme }),
    setLanguage: (language) => changeSettings({ ...settings, language }),
  };

  /** Ctrl+Tab and Ctrl+Shift+Tab: the next or previous tab, round. */
  const switchTab = (step: number) => {
    if (tabs.length === 0) return;
    const at = tabs.findIndex((tab) => tab.id === active);
    activate(tabs[(at + step + tabs.length) % tabs.length].id);
  };
  const chooseTab = (index: number) => {
    const tab = tabs[index];
    if (tab) activate(tab.id);
  };

  useShortcuts(
    {
      "settings.open": actions.openSettings,
      "app.quit": quit,
      "sidebar.toggle": toggleSidebar,
      "sessions.open": actions.openSessions,
      "tab.close": () => active && closeTab(active),
      "tab.next": () => switchTab(1),
      "tab.previous": () => switchTab(-1),
      "objects.open": actions.openObject,
      "query.new": openQuery,
      "file.open": () => openSqlFile(),
      "file.save": () => saveSqlFile?.(false),
      "file.save_as": () => saveSqlFile?.(true),
      "query.format": () => queryTab && formatQuery(queryTab),
      "history.open": actions.openHistory,
      refresh: () => refresh?.(),
      // The editor handles these itself; here they work when the focus is
      // elsewhere in a query tab.
      "query.run_all": () => queryTab && useQueries.getState().run(queryTab, "all"),
      "query.run_selection": () => queryTab && useQueries.getState().run(queryTab, "selection"),
      "query.run_current": () => queryTab && useQueries.getState().run(queryTab, "current"),
      "query.explain": () => queryTab && useQueries.getState().run(queryTab, "explain"),
      "query.cancel": () => {
        if (queryTab) useQueries.getState().cancel(queryTab);
        else if (dataTab) useData.getState().stop(dataTab);
      },
      // The transaction of the connection of the selected node or tab.
      "transaction.toggle": () => {
        if (!currentConnection || currentConnection.session.read_only) return;
        const state = transactionOf(useTransactions.getState().states, currentConnection.id);
        useTransactions.getState().setManual(currentConnection.id, !state.manual);
      },
      "transaction.commit": () => {
        if (currentConnection && transactionOf(useTransactions.getState().states, currentConnection.id).open) {
          useTransactions.getState().end(currentConnection.id, true);
        }
      },
      "transaction.rollback": () => {
        if (currentConnection && transactionOf(useTransactions.getState().states, currentConnection.id).open) {
          useTransactions.getState().end(currentConnection.id, false);
        }
      },
    },
    Object.fromEntries(
      // Ctrl+1 to Ctrl+8 choose a tab, Ctrl+9 the last one, as in browsers.
      [1, 2, 3, 4, 5, 6, 7, 8, 9].map((n) => [`mod+${n}`, () => chooseTab(n === 9 ? tabs.length - 1 : n - 1)]),
    ),
  );

  const queryTabs = useQueries((s) => s.tabs);
  const tabInfos: TabInfo[] = useMemo(
    () => tabs.map((tab) => describeTab(tab, i18n, connections, queryTabs)),
    [tabs, i18n, connections, queryTabs],
  );

  const noticeText = notice ? translateNotice(notice, i18n) : null;

  return (
    <I18nContext.Provider value={i18n}>
      <div className="flex h-full flex-col">
        <MenuBar
          theme={settings.theme}
          language={settings.language}
          repositoryUrl={app.repositoryUrl}
          actions={actions}
        />
        <ResizablePanelGroup orientation="horizontal" className="min-h-0 flex-1">
          <ResizablePanel
            panelRef={sidebarRef}
            defaultSize={sidebar.width}
            minSize={180}
            maxSize={560}
            collapsible
            collapsedSize={0}
            onResize={(size) => {
              const collapsed = size.inPixels === 0;
              setSidebarCollapsed(collapsed);
              const stored = collapsed ? { ...loadSidebar(), collapsed } : { width: size.inPixels, collapsed };
              try {
                localStorage.setItem(SIDEBAR_KEY, JSON.stringify(stored));
              } catch {
                // Not keeping the width is fine.
              }
            }}
          >
            <Sidebar onCollapse={toggleSidebar} />
          </ResizablePanel>
          <ResizableHandle />
          <ResizablePanel minSize={320}>
            <main className="flex h-full min-w-0 flex-col">
              <TabBar
                tabs={tabInfos}
                active={active}
                onSelect={activate}
                onClose={closeTab}
                onKeep={(id) => useTabs.getState().keep(id)}
                onNew={openQuery}
                leading={
                  sidebarCollapsed && (
                    <Button
                      variant="ghost"
                      size="icon"
                      className="m-1 size-7"
                      title={i18n.t("shell.toggle_sidebar")}
                      onClick={toggleSidebar}
                    >
                      <PanelLeftOpen className="size-4" />
                    </Button>
                  )
                }
              />
              <div className="relative min-h-0 flex-1">
                {/* Query editors stay mounted, so their undo history and
                    scroll position survive switching tabs. */}
                {tabs.map(
                  (tab) =>
                    tab.kind === "query" && (
                      <div key={tab.id} className={tab.id === active ? "h-full" : "hidden"}>
                        <ErrorBoundary>
                          <SyntaxOf conn={tab.conn}>
                            <QueryTab id={tab.id} />
                          </SyntaxOf>
                        </ErrorBoundary>
                      </div>
                    ),
                )}
                {activeTab?.kind === "query" ? null : activeTab ? (
                  <ErrorBoundary key={activeTab.id}>
                    <SyntaxOf conn={tabConn(activeTab)}>
                      <TabContent tab={activeTab} name={app.name} version={app.version} />
                    </SyntaxOf>
                  </ErrorBoundary>
                ) : (
                  <div className="grid h-full place-items-center text-muted-foreground">
                    {i18n.t("shell.no_tabs")}
                  </div>
                )}
              </div>
            </main>
          </ResizablePanel>
        </ResizablePanelGroup>
        <StatusBar
          connection={currentConnection}
          detail={pageStatus ?? queryStatus}
          notice={noticeText}
          noticeOk={notice?.ok ?? false}
          onDismiss={() => setNotice(null)}
          release={settings.checkUpdates ? release : null}
          version={app.version}
          name={app.name}
        />
      </div>
      <SessionManager />
      <ExportDialog />
      <ObjectExportDialog />
      <CopyTablesDialog />
      {dragged && <DropHint {...dragged} left={dragged.plan.tree ? treeEdge() : 0} />}
      <ImportDialog />
      <CsvImportDialog />
      <OperationDialog />
      <MaintenanceDialog />
      <CompareDialog />
      <DataCompareDialog />
      <FavoritesDialog />
      <NewFavoriteDialog />
      <UnsavedDialogs />
      <HistoryDialog />
      <QuickOpen />
      <ParamsDialog />
      <EveryRowDialog />
      <SettingsDialog
        page={settingsPage}
        onPage={(settingsPage) => useApp.setState({ settingsPage })}
        settings={settings}
        dataFolder={dataFolder}
        onChange={changeSettings}
        onImported={(next) => {
          // Saved already; the language may be another one now.
          if (next.language !== settings.language) {
            api.texts(next.language).then((reply) => setI18n(makeI18n(reply.language, reply.texts)));
          }
          setSettings(next);
        }}
      />
      <AboutDialog open={aboutOpen} onOpenChange={setAboutOpen} app={app} />
    </I18nContext.Provider>
  );
}

function TabContent({ tab, name, version }: { tab: Tab; name: string; version: string }) {
  switch (tab.kind) {
    case "welcome":
      return <Welcome name={name} version={version} />;
    case "info":
      return <InfoView node={tab.node} />;
    case "object":
      return <ObjectTab id={tab.id} node={tab.node} view={tab.view} />;
    case "query":
      return null;
    case "processes":
      return <ProcessesTab conn={tab.conn} />;
    case "variables":
      return <VariablesTab conn={tab.conn} />;
    case "newTable":
      return (
        <TableDesigner
          tab={tab.id}
          conn={tab.conn}
          database={tab.database}
          table={null}
          onSaved={(saved) => showTable(tab.id, tab.conn, tab.database, saved)}
        />
      );
    case "newObject":
      return (
        <ObjectEditor
          tab={tab.id}
          conn={tab.conn}
          database={tab.database}
          kind={tab.objectKind}
          name={null}
          table={tab.table}
          onSaved={(saved) => showObject(tab.id, tab.conn, tab.database, tab.objectKind, saved)}
        />
      );
    case "search":
      return <SearchTab conn={tab.conn} database={tab.database} />;
    case "diagram":
      return <DiagramTab key={tab.id} tab={tab.id} conn={tab.conn} database={tab.database} />;
    case "users":
      return <UsersTab conn={tab.conn} />;
  }
}

/** The icon of an object of `kind` in a tab. */
function objectIcon(kind: ObjectKind, className: string) {
  switch (kind) {
    case "table":
      return <Table2 className={className} />;
    case "view":
      return <Eye className={className} />;
    case "procedure":
      return <SquareFunction className={className} />;
    case "function":
      return <FunctionSquare className={className} />;
    case "trigger":
      return <Zap className={className} />;
    case "event":
      return <CalendarClock className={className} />;
    case "sequence":
      return <ListOrdered className={className} />;
    case "type":
      return <Shapes className={className} />;
    case "extension":
      return <Puzzle className={className} />;
  }
}

function describeTab(
  tab: Tab,
  i18n: I18n,
  connections: ReturnType<typeof useConnections.getState>["list"],
  queryTabs: ReturnType<typeof useQueries.getState>["tabs"],
): TabInfo {
  const icon = "size-3.5 shrink-0";
  switch (tab.kind) {
    case "welcome":
      return { id: tab.id, title: i18n.t("shell.welcome_tab"), icon: <Home className={icon} /> };
    case "info": {
      const node = tab.node;
      if (node.kind === "database") {
        return { id: tab.id, title: node.database, icon: <Database className={icon} />, preview: tab.preview };
      }
      const session = connectionOf(connections, node.conn)?.session.name ?? "";
      return { id: tab.id, title: session, icon: <Server className={icon} />, preview: tab.preview };
    }
    case "object":
      return {
        id: tab.id,
        title: tab.node.object.name,
        icon: tab.view === "info" ? <Info className={icon} /> : objectIcon(tab.node.object.kind, icon),
        preview: tab.preview,
        hint: `${tab.node.database}.${tab.node.object.name}`,
      };
    case "query": {
      const editor = queryTabs[tab.id];
      const session = connectionOf(connections, tab.conn)?.session.name ?? "";
      return {
        id: tab.id,
        title: editor?.file?.name ?? i18n.tf("shell.query_tab", { number: tab.number }),
        icon: <SquareTerminal className={icon} />,
        hint: editor?.file ? `${editor.file.path}\n${session}` : session,
        modified: isModified(editor),
      };
    }
    case "processes":
      return {
        id: tab.id,
        title: i18n.t("processes.tab"),
        icon: <Activity className={icon} />,
        hint: connectionOf(connections, tab.conn)?.session.name,
      };
    case "variables":
      return {
        id: tab.id,
        title: i18n.t("variables.tab"),
        icon: <Gauge className={icon} />,
        hint: connectionOf(connections, tab.conn)?.session.name,
      };
    case "newTable":
      return {
        id: tab.id,
        title: i18n.t("design.new_table_tab"),
        icon: <TableProperties className={icon} />,
        hint: `${tab.database} · ${connectionOf(connections, tab.conn)?.session.name ?? ""}`,
      };
    case "newObject":
      return {
        id: tab.id,
        title: i18n.t(`objects.new_tab_${tab.objectKind}`),
        icon: objectIcon(tab.objectKind, icon),
        hint: `${tab.database} · ${connectionOf(connections, tab.conn)?.session.name ?? ""}`,
      };
    case "search":
      return {
        id: tab.id,
        title: i18n.tf("search.tab", { database: tab.database }),
        icon: <Search className={icon} />,
        hint: connectionOf(connections, tab.conn)?.session.name,
      };
    case "diagram":
      return {
        id: tab.id,
        title: i18n.tf("diagram.tab", { database: tab.database }),
        icon: <Network className={icon} />,
        hint: connectionOf(connections, tab.conn)?.session.name,
      };
    case "users":
      return {
        id: tab.id,
        title: i18n.t("users.tab"),
        icon: <UsersRound className={icon} />,
        hint: connectionOf(connections, tab.conn)?.session.name,
      };
  }
}

function translateNotice(notice: AppNotice, i18n: I18n): string {
  return "text" in notice ? notice.text : i18n.tf(notice.key, notice.args);
}
