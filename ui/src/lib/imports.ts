// Import of SQL files such as dumps; the worker runs them in the background.
import { invoke } from "@tauri-apps/api/core";

import type { ConnId, RequestId } from "./worker";

export interface ImportFile {
  path: string;
  name: string;
  size: number;
}

export interface ImportOptions {
  /** `null` runs the statements in the session's default database. */
  database: string | null;
  stopOnError: boolean;
}

export const importsApi = {
  /** The file chosen, or `null` when the dialog was cancelled. */
  pick: () => invoke<ImportFile | null>("pick_import_file"),
  start: (conn: ConnId, request: RequestId, path: string, options: ImportOptions) =>
    invoke<void>("import_file", { conn, request, path, options }),
  cancel: (request: RequestId) => invoke<void>("cancel_import", { request }),
};
