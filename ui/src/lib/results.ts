// Results kept on the Rust side: the web view gets their description and
// asks for the rows it shows.
import { invoke } from "@tauri-apps/api/core";

export type ResultId = number;

export interface Column {
  name: string;
  /** As the server names it, for example `VARCHAR`. */
  typeName: string;
}

export interface ResultInfo {
  id: ResultId;
  columns: Column[];
  rowCount: number;
  /** Columns with numbers only: right-aligned. */
  numeric: boolean[];
  /** A good starting width of each column, in characters. */
  widths: number[];
}

export interface PageInfo {
  result: ResultInfo;
  hasMore: boolean;
  seconds: number;
}

/** A row as the grid shows it; `null` is NULL. */
export type Row = (string | null)[];

export type CopyWhat =
  | { kind: "cell"; row: number; column: number }
  | { kind: "rows"; rows: number[] }
  | { kind: "all" };

export interface CsvOptions {
  delimiter: string;
  header: boolean;
  /** Text for NULL; empty writes an empty field. */
  null: string;
  bom: boolean;
}

export interface ExportOptions {
  format: "csv" | "sql";
  csv: CsvOptions;
  rowsPerInsert: number;
  withDatabase: boolean;
}

export const DEFAULT_EXPORT_OPTIONS: ExportOptions = {
  format: "csv",
  csv: { delimiter: ",", header: true, null: "", bom: false },
  rowsPerInsert: 100,
  withDatabase: true,
};

export interface ExportRequest {
  id: ResultId;
  options: ExportOptions;
  database: string | null;
  table: string;
  driver: string;
}

export const resultsApi = {
  rows: (id: ResultId, from: number, count: number) => invoke<Row[]>("result_rows", { id, from, count }),
  copy: (id: ResultId, what: CopyWhat) => invoke<string>("result_copy", { id, what }),
  release: (id: ResultId) => invoke<void>("release_result", { id }).catch(() => {}),
  exportText: (request: ExportRequest) => invoke<string>("export_text", { request }),
  /** The path written, or `null` when the user cancelled. */
  exportFile: (request: ExportRequest) => invoke<string | null>("export_file", { request }),
};
