// Window-wide state: the status bar message, open dialogs and settings
// other parts need.
import { create } from "zustand";

import { DEFAULT_EXPORT_OPTIONS, type ExportOptions, type ResultInfo } from "@/lib/results";
import type { ImportFile } from "@/lib/imports";
import type { Operation } from "@/lib/tools";

/** A status bar message: a text key with placeholders, or a text the Rust
 *  side already translated. A problem unless `ok` says something was done;
 *  `keep` keeps that too until it is closed. */
export type AppNotice = ({ key: string; args: Record<string, string> } | { text: string }) & { ok?: boolean; keep?: boolean };

/** How long a message that something was done shows, in milliseconds. */
const NOTICE_TIME = 6000;

/** Rows the export window writes. */
export interface ExportSource {
  result: ResultInfo;
  /** Database and table named in `INSERT` statements. */
  database: string | null;
  table: string;
  driver: string;
  /** What is exported, already translated. */
  what: string;
}

/** A tab or connection the user wants to close although it has unsaved
 *  changes; the answer decides. */
export type Leaving =
  | {
      kind: "tab";
      id: string;
      table: string;
      /** Changes in the table designer, not the Data tab. */
      design?: boolean;
      /** Changes in the result of a query tab. */
      result?: boolean;
    }
  | { kind: "disconnect"; conn: number; table: string; design?: boolean; result?: boolean };

/** What the window for whole objects exports: a database, or one table
 *  or view of it. */
export interface ObjectExport {
  conn: number;
  database: string;
  table?: string;
}

export type SettingsPage = "general" | "shortcuts";

interface AppStore {

  leaving: Leaving | null;
  /** A query tab with unsaved changes of its file the user wants to close. */
  closingFile: { id: string; name: string } | null;
  /** The query history window. */
  historyOpen: boolean;
  /** The window that finds an object by its name. */
  quickOpen: boolean;
  /** The structure comparison window, from a table or a database. */
  compare: { conn: number; database: string; table: string | null } | null;
  /** The window that copies tables elsewhere, from a table or a database. */
  copyTables: { conn: number; database: string; table: string | null } | null;
  /** The page of the settings window that is open, if it is. */
  settingsPage: SettingsPage | null;

  /** Quitting waits for an answer about unsaved changes. */
  quitAsked: boolean;
  notice: AppNotice | null;
  setNotice: (notice: AppNotice | null) => void;
  sessionManagerOpen: boolean;
  setSessionManagerOpen: (open: boolean) => void;
  /** Rows per page of the Data tab, from the settings. */
  pageSize: number;
  /** A session opens the tabs it had the last time, from the settings. */
  restoreTabs: boolean;
  /** Ask before a statement changes every row of a table, from the settings. */
  confirmEveryRow: boolean;
  /** The window that exports whole tables or a database, when open. */
  objectExport: ObjectExport | null;
  /** The window that imports an SQL file, when open. */
  importTarget: { conn: number; database: string | null } | null;
  /** The window that imports a CSV or Excel file into a table, when open. */
  csvImport: CsvTarget | null;
  /** The table whose rows are compared with those of another one. */
  compareData: { conn: number; database: string; table: string } | null;
  /** One of the two import windows is at work. */
  importRunning: boolean;
  /** An SQL file dropped on its open import window, until it takes it. */
  importDropped: ImportFile | null;
  /** An operation from the tree waiting for its confirmation. */
  operation: { conn: number; operation: Operation } | null;
  /** The maintenance window for tables of a database; `tables` are
   *  chosen first (all if empty). */
  maintenance: { conn: number; database: string; tables: string[] } | null;
  /** The favorite queries window. */
  favoritesOpen: boolean;
  /** SQL to save as a favorite, while its name is asked. */
  newFavorite: { sql: string } | null;
  /** File > Recent SQL files, newest first. */
  recentFiles: string[];
  /** The export window, when open. */
  exportSource: ExportSource | null;
  setExportSource: (source: ExportSource | null) => void;
  /** Kept for the next export while SondaSQL runs. */
  exportOptions: ExportOptions;
  setExportOptions: (options: ExportOptions) => void;
}

/** Where the rows of a CSV or Excel file go. With a file that was dropped on
 *  the window the table is chosen there; until then it is empty. */
export interface CsvTarget {
  conn: number;
  database: string;
  /** Empty until one is chosen. */
  table: string;
  /** The rows go into a new table. */
  create?: boolean;
  file?: ImportFile;
}

export const useApp = create<AppStore>((set) => ({
  leaving: null,
  closingFile: null,
  historyOpen: false,
  quickOpen: false,
  settingsPage: null,
  compare: null,
  copyTables: null,
  quitAsked: false,

  notice: null,
  setNotice(notice) {
    set({ notice });
    // What was done needs no answer: it goes away by itself. Problems
    // stay until they are closed.
    if (notice?.ok && !notice.keep) {
      setTimeout(() => set((s) => (s.notice === notice ? { notice: null } : s)), NOTICE_TIME);
    }
  },
  sessionManagerOpen: false,
  setSessionManagerOpen: (sessionManagerOpen) => set({ sessionManagerOpen }),
  pageSize: 1000,
  restoreTabs: false,
  confirmEveryRow: true,
  exportSource: null,
  objectExport: null,
  importTarget: null,
  csvImport: null,
  compareData: null,
  importRunning: false,
  importDropped: null,
  recentFiles: [],
  operation: null,
  maintenance: null,
  favoritesOpen: false,
  newFavorite: null,
  setExportSource: (exportSource) => set({ exportSource }),
  exportOptions: DEFAULT_EXPORT_OPTIONS,
  setExportOptions: (exportOptions) => set({ exportOptions }),
}));

/** Shows an error from a command in the status bar. */
export function showError(error: unknown) {
  useApp.getState().setNotice({ text: String(error) });
}
