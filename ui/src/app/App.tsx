import { getCurrentWindow } from "@tauri-apps/api/window";
import { Home, PanelLeftOpen } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { PanelImperativeHandle } from "react-resizable-panels";

import { AboutDialog } from "@/components/shell/AboutDialog";
import { MenuBar, type MenuActions } from "@/components/shell/MenuBar";
import { SettingsDialog } from "@/components/shell/SettingsDialog";
import { Sidebar } from "@/components/shell/Sidebar";
import { StatusBar } from "@/components/shell/StatusBar";
import { TabBar, type TabInfo } from "@/components/shell/TabBar";
import { Welcome } from "@/components/shell/Welcome";
import { Button } from "@/components/ui/button";
import { ResizableHandle, ResizablePanel, ResizablePanelGroup } from "@/components/ui/resizable";
import { useShortcuts } from "@/hooks/useShortcuts";
import { api, type Notice, type Settings, type Startup } from "@/lib/api";
import { I18nContext, makeI18n, type I18n } from "@/lib/i18n";
import { applyTheme } from "@/lib/theme";

/** A tab of the main area. Query, data and structure tabs come later. */
type Tab = { id: string; kind: "welcome" };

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
  const [notice, setNotice] = useState<Notice | null>(startup.notice);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [aboutOpen, setAboutOpen] = useState(false);
  const [tabs, setTabs] = useState<Tab[]>([{ id: "welcome", kind: "welcome" }]);
  const [active, setActive] = useState<string | null>("welcome");

  // The window starts hidden and is shown with the right theme, so it never
  // flashes white.
  useEffect(() => applyTheme(settings.theme), [settings.theme]);
  useEffect(() => {
    getCurrentWindow().show().catch(() => {});
  }, []);

  const changeSettings = useCallback(
    (next: Settings) => {
      const languageChanged = next.language !== settings.language;
      setSettings(next);
      api.saveSettings(next).then(setSettings, (error) =>
        setNotice({ key: "status.config_save_failed", args: { error: String(error) } }),
      );
      if (languageChanged) {
        api.texts(next.language).then((reply) => setI18n(makeI18n(reply.language, reply.texts)));
      }
    },
    [settings],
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

  const closeTab = useCallback(
    (id: string) => {
      const index = tabs.findIndex((tab) => tab.id === id);
      if (index < 0) return;
      const rest = tabs.filter((tab) => tab.id !== id);
      setTabs(rest);
      if (active === id) setActive(rest[Math.min(index, rest.length - 1)]?.id ?? null);
    },
    [tabs, active],
  );

  const quit = useCallback(() => {
    getCurrentWindow().close().catch(() => {});
  }, []);

  const actions: MenuActions = {
    openSettings: () => setSettingsOpen(true),
    openAbout: () => setAboutOpen(true),
    toggleSidebar,
    quit,
    setTheme: (theme) => changeSettings({ ...settings, theme }),
    setLanguage: (language) => changeSettings({ ...settings, language }),
  };

  useShortcuts({
    ",": actions.openSettings,
    q: quit,
    b: toggleSidebar,
    w: () => active && closeTab(active),
  });

  const tabInfos: TabInfo[] = useMemo(
    () =>
      tabs.map((tab) => ({
        id: tab.id,
        title: i18n.t("shell.welcome_tab"),
        icon: <Home className="size-3.5 shrink-0" />,
      })),
    [tabs, i18n],
  );

  const noticeText = notice ? i18n.tf(notice.key, notice.args) : null;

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
                onSelect={setActive}
                onClose={closeTab}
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
                {active === "welcome" ? (
                  <Welcome name={app.name} version={app.version} />
                ) : (
                  <div className="grid h-full place-items-center text-muted-foreground">
                    {i18n.t("shell.no_tabs")}
                  </div>
                )}
              </div>
            </main>
          </ResizablePanel>
        </ResizablePanelGroup>
        <StatusBar notice={noticeText} onDismiss={() => setNotice(null)} version={app.version} name={app.name} />
      </div>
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
