import { getCurrentWindow } from "@tauri-apps/api/window";
import { Database, Home, Info, PanelLeftOpen, Server, Table2 } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { PanelImperativeHandle } from "react-resizable-panels";

import { ExportDialog } from "@/components/export/ExportDialog";
import { SessionManager } from "@/components/sessions/SessionManager";
import { AboutDialog } from "@/components/shell/AboutDialog";
import { MenuBar, type MenuActions } from "@/components/shell/MenuBar";
import { SettingsDialog } from "@/components/shell/SettingsDialog";
import { Sidebar } from "@/components/shell/Sidebar";
import { StatusBar } from "@/components/shell/StatusBar";
import { TabBar, type TabInfo } from "@/components/shell/TabBar";
import { closeTab, disconnect as disconnectGuarded, guardWindowClose, UnsavedDialogs } from "@/components/shell/UnsavedDialogs";
import { Welcome } from "@/components/shell/Welcome";
import { InfoView } from "@/components/tabs/InfoView";
import { ObjectTab } from "@/components/tabs/ObjectTab";
import { Button } from "@/components/ui/button";
import { ResizableHandle, ResizablePanel, ResizablePanelGroup } from "@/components/ui/resizable";
import { useShortcuts } from "@/hooks/useShortcuts";
import { api, type Settings, type Startup } from "@/lib/api";
import { I18nContext, makeI18n, type I18n } from "@/lib/i18n";
import { applyTheme } from "@/lib/theme";
import { listenToWorker, onWorkerEvent } from "@/lib/worker";
import { useApp, type AppNotice } from "@/stores/app";
import { connectionOf, useConnections, type Node } from "@/stores/connections";
import { useData } from "@/stores/data";
import { useTabs, type Tab } from "@/stores/tabs";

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
  const [i18n, setI18n] = useState<I18n>(() => makeI18n(startup.texts.language, startup.texts.texts));
  const [settingsOpen, setSettingsOpen] = useState(false);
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
        useConnections.getState().handle(event);
        useData.getState().handle(event);
        if (event.type === "connected" && "Ok" in event.result) {
          const opened = useConnections.getState().list.some((c) => c.id === event.conn);
          if (opened) useTabs.getState().openNode({ kind: "server", conn: event.conn });
        }
      }),
    [],
  );

  // The window starts hidden and is shown with the right theme, so it never
  // flashes white.
  useEffect(() => applyTheme(settings.theme), [settings.theme]);
  useEffect(() => useApp.setState({ pageSize: settings.pageSize }), [settings.pageSize]);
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
  const currentNode: Node | null =
    activeTab && activeTab.kind !== "welcome" ? activeTab.node : selected;
  const currentConnection = connectionOf(connections, currentNode?.conn);

  const quit = useCallback(() => {
    getCurrentWindow().close().catch(() => {});
  }, []);

  const disconnect = currentConnection ? () => disconnectGuarded(currentConnection.id) : null;
  // F5 reloads what the active tab shows: the rows of a Data tab, else the
  // children of the node in the tree.
  const dataTab = activeTab?.kind === "object" && activeTab.view === "data" ? activeTab.id : null;
  const dataView = useData((s) => (dataTab ? s.views[dataTab] : undefined));
  const refresh = dataTab
    ? () => useData.getState().reload(dataTab)
    : currentNode
      ? () => useConnections.getState().refresh(currentNode)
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
    disconnect,
    refresh,
    openSettings: () => setSettingsOpen(true),
    openAbout: () => setAboutOpen(true),
    toggleSidebar,
    quit,
    setTheme: (theme) => changeSettings({ ...settings, theme }),
    setLanguage: (language) => changeSettings({ ...settings, language }),
  };

  useShortcuts({
    "mod+,": actions.openSettings,
    "mod+q": quit,
    "mod+b": toggleSidebar,
    "mod+o": actions.openSessions,
    "mod+w": () => active && closeTab(active),
    f5: () => refresh?.(),
  });

  const tabInfos: TabInfo[] = useMemo(
    () => tabs.map((tab) => describeTab(tab, i18n, connections)),
    [tabs, i18n, connections],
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
              <div className="min-h-0 flex-1">
                {activeTab ? (
                  <TabContent tab={activeTab} name={app.name} version={app.version} />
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
          detail={pageStatus}
          notice={noticeText}
          onDismiss={() => setNotice(null)}
          version={app.version}
          name={app.name}
        />
      </div>
      <SessionManager />
      <ExportDialog />
      <UnsavedDialogs />


      <SettingsDialog
        open={settingsOpen}
        onOpenChange={setSettingsOpen}
        settings={settings}
        dataFolder={dataFolder}
        onChange={changeSettings}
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
  }
}

function describeTab(tab: Tab, i18n: I18n, connections: ReturnType<typeof useConnections.getState>["list"]): TabInfo {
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
        icon: tab.view === "info" ? <Info className={icon} /> : <Table2 className={icon} />,
        preview: tab.preview,
        hint: `${tab.node.database}.${tab.node.object.name}`,
      };
  }
}

function translateNotice(notice: AppNotice, i18n: I18n): string {
  return "text" in notice ? notice.text : i18n.tf(notice.key, notice.args);
}
