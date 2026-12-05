// SQL files of the query editor and the editors kept between runs.
import { invoke } from "@tauri-apps/api/core";

/** How a file was written; saving it again keeps that. */
export interface FileFormat {
  crlf: boolean;
  bom: boolean;
}

export interface OpenedFile {
  path: string;
  name: string;
  text: string;
  format: FileFormat;
}

export interface SavedFile {
  path: string;
  name: string;
  format: FileFormat;
}

/** A query editor as it was left, see `editors.toml`. */
export interface SavedEditor {
  database?: string | null;
  file?: string | null;
  modified?: boolean;
  text: string;
}

export const filesApi = {
  /** Asks for a file and reads it; `null` when cancelled. */
  open: () => invoke<OpenedFile | null>("open_sql_file"),
  /** With `remember` the file moves to the top of the recent files, or off
   *  them when it cannot be read. */
  read: (path: string, remember: boolean) => invoke<OpenedFile>("read_sql_file", { path, remember }),
  recent: () => invoke<string[]>("recent_files"),
  clearRecent: () => invoke<void>("clear_recent_files"),
  /** Saves to `path`, or asks where for `null`; `null` when cancelled. */
  save: (path: string | null, name: string, text: string, format: FileFormat | null) =>
    invoke<SavedFile | null>("save_sql_file", { path, name, text, format }),
  editors: (session: string) => invoke<SavedEditor[]>("query_editors", { session }),
  saveEditors: (session: string, list: SavedEditor[]) => invoke<void>("save_query_editors", { session, list }),
};
