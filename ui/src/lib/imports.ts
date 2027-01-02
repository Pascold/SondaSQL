// Import of SQL files such as dumps, and of CSV and Excel files into a table; the
// worker runs them in the background.
import { invoke } from "@tauri-apps/api/core";

import type { ColumnDesign } from "./design";
import type { ConnId, RequestId, UnevenRows } from "./worker";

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
  /** A file of any kind that was dropped on the window. */
  dropped: (path: string) => invoke<ImportFile>("dropped_file", { path }),
  start: (conn: ConnId, request: RequestId, path: string, options: ImportOptions) =>
    invoke<void>("import_file", { conn, request, path, options }),
  cancel: (request: RequestId) => invoke<void>("cancel_import", { request }),
};

export type CsvEncoding = "utf8" | "utf16Le" | "utf16Be" | "windows1250" | "windows1252" | "iso8859_2" | "iso8859_1";
export type InsertMode = "insert" | "ignore" | "replace";

export interface CsvFormat {
  delimiter: string;
  /** `null` for files without quotes. */
  quote: string | null;
  header: boolean;
  encoding: CsvEncoding;
  /** The sheet read of an Excel file, which has only a header to choose. */
  sheet: string | null;
  /** Fractions are written as `1,5`; `null` looks for them in the file. */
  decimalComma: boolean | null;
}

/** Files with rows for a table, not with SQL. */
export const isRowsFile = (path: string) => /\.(csv|tsv|xlsx|xlsm|xls)(\.gz)?$/i.test(path);

export interface CsvPreview {
  format: CsvFormat;
  /** The sheets of an Excel file. */
  sheets: string[];
  /** The names of the header, `null` without one. */
  header: string[] | null;
  rows: string[][];
  /** Columns of the widest record seen. */
  columns: number;
  size: number;
  /** The text is not in the encoding chosen. */
  decodeError: string | null;
  /** In the part of the file that was read. */
  uneven: UnevenRows;
}

export interface CsvOptions {
  encodings: { id: CsvEncoding; label: string }[];
  modes: InsertMode[];
}

export interface CsvImport {
  format: CsvFormat;
  database: string;
  table: string;
  /** For each column of the file, the table column; `null` skips it. */
  columns: (string | null)[];
  emptyAsNull: boolean;
  nullText: string;
  mode: InsertMode;
  stopOnError: boolean;
  /** Statements that make the table first. */
  create: string[];
}

/** The columns proposed for a new table, one for each of the file. */
export interface GuessedTable {
  columns: ColumnDesign[];
  /** The column that can be the primary key. */
  key: number | null;
  rows: number;
  /** All rows of the file were read. */
  complete: boolean;
}

export interface GuessOptions {
  format: CsvFormat;
  columns: number;
  emptyAsNull: boolean;
  nullText: string;
}

export const csvApi = {
  guess: (path: string, driver: string, options: GuessOptions) =>
    invoke<GuessedTable>("guess_table", { path, driver, options }),
  pick: () => invoke<ImportFile | null>("pick_csv_file"),
  options: (driver: string) => invoke<CsvOptions>("csv_options", { driver }),
  /** Without `format` the format is found in the file. */
  preview: (path: string, format: CsvFormat | null) => invoke<CsvPreview>("csv_preview", { path, format }),
  start: (conn: ConnId, request: RequestId, path: string, plan: CsvImport) =>
    invoke<void>("import_csv", { conn, request, path, import: plan }),
};
