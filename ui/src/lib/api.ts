// Typed calls into the Rust side. The web view holds no database logic:
// everything goes through these commands.
import { invoke } from "@tauri-apps/api/core";

export type Language = "en" | "pl";
export type Theme = "dark" | "light" | "system";

export interface Settings {
  /** `null` follows the system language. */
  language: Language | null;
  theme: Theme;
  pageSize: number;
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
};
