// Typed calls into the Rust side. The web view holds no database logic:
// everything goes through these commands.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export type Language = "en" | "pl";
export type Theme = "dark" | "light" | "system";

export interface Settings {
  /** `null` follows the system language. */
  language: Language | null;
  theme: Theme;
  pageSize: number;
  /** Ask GitHub on start whether a newer release exists. */
  checkUpdates: boolean;
  /** A session opens the tabs it had the last time. */
  restoreTabs: boolean;
  /** Ask before an `UPDATE` or `DELETE` without `WHERE` runs. */
  confirmEveryRow: boolean;
  /** Keyboard shortcuts changed from their defaults, by command id; ""
   *  for none (see `lib/keymap.ts`). */
  shortcuts: Record<string, string>;
  /** Smallest and largest page size. */
  pageSizes: [number, number];
}

export interface AppInfo {
  name: string;
  version: string;
  author: string;
  repositoryUrl: string;
}

export interface TextsReply {
  language: Language;
  texts: Record<string, string>;
}

/** A status bar message: a text key and its placeholders. */
export interface Notice {
  key: string;
  args: Record<string, string>;
}

/** A newer release than this build. */
export interface Release {
  /** Tag such as `v0.2.2`. */
  tag: string;
  /** Release page with the downloads. */
  url: string;
}

export interface Startup {
  app: AppInfo;
  settings: Settings;
  texts: TextsReply;
  /** `null` when there is no data folder and settings are not saved. */
  dataFolder: string | null;
  notice: Notice | null;
}

export const api = {
  startup: () => invoke<Startup>("startup"),
  texts: (language: Language | null) => invoke<TextsReply>("texts", { language }),
  saveSettings: (settings: Settings) => invoke<Settings>("save_settings", { settings }),
  /** The path written, or `null` when cancelled. */
  exportSettings: () => invoke<string | null>("export_settings"),
  /** `null` when cancelled. */
  importSettings: (settings: boolean, sessions: boolean) =>
    invoke<{ imported: { added: number; known: number; settings: boolean }; settings: Settings } | null>("import_settings", {
      settings,
      sessions,
    }),
  latestRelease: () => invoke<Release | null>("latest_release"),
  /** Calls `handler` when the daily check finds a newer release. */
  onUpdate: (handler: (release: Release) => void) => listen<Release>("update", ({ payload }) => handler(payload)),
};
