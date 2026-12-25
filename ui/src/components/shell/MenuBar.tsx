import { openUrl } from "@tauri-apps/plugin-opener";

import {
  Menubar,
  MenubarContent,
  MenubarItem,
  MenubarMenu,
  MenubarRadioGroup,
  MenubarRadioItem,
  MenubarSeparator,
  MenubarShortcut,
  MenubarSub,
  MenubarSubContent,
  MenubarSubTrigger,
  MenubarTrigger,
} from "@/components/ui/menubar";
import type { Language, Theme } from "@/lib/api";
import { LANGUAGE_NAMES, useI18n } from "@/lib/i18n";
import { useKeysLabels } from "@/lib/keymap";
import { useApp } from "@/stores/app";

export interface MenuActions {
  openSessions: () => void;
  openObject: () => void;
  openQuery: () => void;
  openFile: () => void;
  openRecent: (path: string) => void;
  clearRecent: () => void;
  /** `null` without a connection. */
  importFile: (() => void) | null;
  /** `null` when no query tab is active; `as` asks for a new file. */
  saveFile: ((as: boolean) => void) | null;
  openHistory: () => void;
  openFavorites: () => void;
  /** `null` when no connection is selected. */
  disconnect: (() => void) | null;
  /** `null` when nothing can be refreshed. */
  refresh: (() => void) | null;
  openSettings: () => void;
  openAbout: () => void;
  toggleSidebar: () => void;
  quit: () => void;
  setTheme: (theme: Theme) => void;
  setLanguage: (language: Language | null) => void;
}

interface Props {
  theme: Theme;
  language: Language | null;
  repositoryUrl: string;
  actions: MenuActions;
}

const THEMES: Theme[] = ["system", "dark", "light"];
const LANGUAGES: Language[] = ["en", "pl"];

/** The menu at the top of the window. Items of later steps are shown but
 *  disabled until they work. */
export function MenuBar({ theme, language, repositoryUrl, actions }: Props) {
  const { t } = useI18n();
  const keys = useKeysLabels();
  const recentFiles = useApp((s) => s.recentFiles);
  const open = (url: string) => {
    openUrl(url).catch(() => {});
  };
  return (
    <Menubar className="h-8 rounded-none border-x-0 border-t-0 bg-sidebar px-1.5 shadow-none">
      <MenubarMenu>
        <MenubarTrigger className="px-2 py-0.5 text-[13px]">{t("menu.file")}</MenubarTrigger>
        <MenubarContent>
          <MenubarItem onSelect={actions.openSessions}>
            {t("menu.sessions")}
            <MenubarShortcut>{keys("sessions.open")}</MenubarShortcut>
          </MenubarItem>
          <MenubarItem disabled={!actions.disconnect} onSelect={() => actions.disconnect?.()}>
            {t("menu.disconnect")}
          </MenubarItem>
          <MenubarItem disabled={!actions.refresh} onSelect={() => actions.refresh?.()}>
            {t("menu.refresh")}
            <MenubarShortcut>{keys("refresh")}</MenubarShortcut>
          </MenubarItem>
          <MenubarSeparator />
          <MenubarItem onSelect={actions.openObject}>
            {t("quick.menu")}
            <MenubarShortcut>{keys("objects.open")}</MenubarShortcut>
          </MenubarItem>
          <MenubarItem onSelect={actions.openQuery}>
            {t("menu.query")}
            <MenubarShortcut>{keys("query.new")}</MenubarShortcut>
          </MenubarItem>
          <MenubarItem onSelect={actions.openFile}>
            {t("file.open_menu")}
            <MenubarShortcut>{keys("file.open")}</MenubarShortcut>
          </MenubarItem>
          <MenubarSub>
            <MenubarSubTrigger disabled={recentFiles.length === 0}>{t("file.recent_menu")}</MenubarSubTrigger>
            <MenubarSubContent className="max-w-md">
              {recentFiles.map((path) => (
                <MenubarItem key={path} title={path} onSelect={() => actions.openRecent(path)}>
                  <span className="truncate">{fileName(path)}</span>
                  <span className="ml-auto truncate pl-4 text-xs text-muted-foreground">{folderOf(path)}</span>
                </MenubarItem>
              ))}
              <MenubarSeparator />
              <MenubarItem onSelect={actions.clearRecent}>{t("file.recent_clear")}</MenubarItem>
            </MenubarSubContent>
          </MenubarSub>
          <MenubarItem disabled={!actions.saveFile} onSelect={() => actions.saveFile?.(false)}>
            {t("file.save_menu")}
            <MenubarShortcut>{keys("file.save")}</MenubarShortcut>
          </MenubarItem>
          <MenubarItem disabled={!actions.saveFile} onSelect={() => actions.saveFile?.(true)}>
            {t("file.save_as_menu")}
            <MenubarShortcut>{keys("file.save_as")}</MenubarShortcut>
          </MenubarItem>
          <MenubarItem disabled={!actions.importFile} onSelect={() => actions.importFile?.()}>
            {t("import.menu")}
          </MenubarItem>
          <MenubarItem onSelect={actions.openHistory}>
            {t("history.menu")}

            <MenubarShortcut>{keys("history.open")}</MenubarShortcut>
          </MenubarItem>
          <MenubarItem onSelect={actions.openFavorites}>{t("favorites.menu")}</MenubarItem>
          <MenubarSeparator />
          <MenubarItem onSelect={actions.openSettings}>
            {t("menu.settings")}
            <MenubarShortcut>{keys("settings.open")}</MenubarShortcut>
          </MenubarItem>
          <MenubarSeparator />
          <MenubarItem onSelect={actions.quit}>
            {t("menu.quit")}
            <MenubarShortcut>{keys("app.quit")}</MenubarShortcut>
          </MenubarItem>
        </MenubarContent>
      </MenubarMenu>

      <MenubarMenu>
        <MenubarTrigger className="px-2 py-0.5 text-[13px]">{t("menu.view")}</MenubarTrigger>
        <MenubarContent>
          <MenubarSub>
            <MenubarSubTrigger>{t("menu.theme")}</MenubarSubTrigger>
            <MenubarSubContent>
              <MenubarRadioGroup value={theme} onValueChange={(v) => actions.setTheme(v as Theme)}>
                {THEMES.map((value) => (
                  <MenubarRadioItem key={value} value={value}>
                    {t(`theme.${value}`)}
                  </MenubarRadioItem>
                ))}
              </MenubarRadioGroup>
            </MenubarSubContent>
          </MenubarSub>
          <MenubarSub>
            <MenubarSubTrigger>{t("menu.language")}</MenubarSubTrigger>
            <MenubarSubContent>
              <MenubarRadioGroup
                value={language ?? "system"}
                onValueChange={(v) => actions.setLanguage(v === "system" ? null : (v as Language))}
              >
                <MenubarRadioItem value="system">{t("language.system")}</MenubarRadioItem>
                {LANGUAGES.map((value) => (
                  <MenubarRadioItem key={value} value={value}>
                    {LANGUAGE_NAMES[value]}
                  </MenubarRadioItem>
                ))}
              </MenubarRadioGroup>
            </MenubarSubContent>
          </MenubarSub>
          <MenubarSeparator />
          <MenubarItem onSelect={actions.toggleSidebar}>
            {t("shell.toggle_sidebar")}
            <MenubarShortcut>{keys("sidebar.toggle")}</MenubarShortcut>
          </MenubarItem>
        </MenubarContent>
      </MenubarMenu>

      <MenubarMenu>
        <MenubarTrigger className="px-2 py-0.5 text-[13px]">{t("menu.help")}</MenubarTrigger>
        <MenubarContent>
          <MenubarItem onSelect={() => open(repositoryUrl)}>{t("menu.repository")}</MenubarItem>
          <MenubarItem onSelect={() => open(`${repositoryUrl}/issues/new/choose`)}>
            {t("menu.report_bug")}
          </MenubarItem>
          <MenubarSeparator />
          <MenubarItem onSelect={actions.openAbout}>{t("menu.about")}</MenubarItem>
        </MenubarContent>
      </MenubarMenu>
    </Menubar>
  );
}

/** "report.sql" of "C:\sql\report.sql". */
function fileName(path: string): string {
  return path.split(/[\/]/).pop() || path;
}

/** "C:\sql" of "C:\sql\report.sql". */
function folderOf(path: string): string {
  const cut = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
  return cut > 0 ? path.slice(0, cut) : "";
}
