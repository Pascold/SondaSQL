// Results kept on the Rust side: the web view gets their description and
// asks for the rows it shows.
import { invoke } from "@tauri-apps/api/core";

export type ResultId = number;

export interface Column {
  name: string;
  /** As the server names it, for example `VARCHAR`. */
  typeName: string;
}

/** The table whose rows a result shows, if they can be edited by it. */
export interface ResultSource {
  database: string;
  table: string;
}

export interface ResultInfo {
  id: ResultId;
  columns: Column[];
  rowCount: number;
  /** Columns with numbers only: right-aligned. */
  numeric: boolean[];
  /** A good starting width of each column, in characters. */
  widths: number[];
  source: ResultSource | null;
}

export interface PageInfo {
  result: ResultInfo;
  hasMore: boolean;
  seconds: number;
}

/** A row as the grid shows it, with the unsaved changes. */
export interface Row {
  /** `null` is NULL (or DEFAULT for the columns in `defaults`). */
  cells: (string | null)[];
  changed?: number[];
  defaults?: number[];
  state: "loaded" | "new" | "deleted";
}

/** The unsaved changes of a result after an edit. */
export interface EditsSummary {
  /** Rows shown: loaded and new. */
  rowCount: number;
  /** Rows that will be updated, inserted or deleted. */
  changes: number;
}

export type CellEdit = { kind: "text"; text: string } | { kind: "null" } | { kind: "default" };

export type PreviewError = { kind: "keyMissing"; column: string } | { kind: "failed"; message: string };

export interface IndexInfo {
  name: string;
  primary: boolean;
  unique: boolean;
  method: string;
  columns: string[];
}

export interface ColumnInfo {
  name: string;
  dataType: string;
  nullable: boolean;
  default: string | null;
  extra: string;
  collation: string | null;
  comment: string;
}

export interface ForeignKeyInfo {
  name: string;
  columns: string[];
  referencedDatabase: string;
  referencedTable: string;
  referencedColumns: string[];
  onUpdate: string;
  onDelete: string;
}

export interface TableStructure {
  columns: ColumnInfo[];
  indexes: IndexInfo[];
  foreignKeys: ForeignKeyInfo[];
  /** Keys of other tables that point at this one: `columns` are theirs,
   *  `referencedTable` is the other table, `referencedColumns` ours. */
  referencedBy?: ForeignKeyInfo[];
  createStatement: string;
  /** The triggers of a table, where the designer rebuilds tables (SQLite). */
  triggers?: string[];
}

export interface StructureInfo {
  structure: TableStructure;
  /** `null` when rows cannot be told apart safely. */
  primaryKey: string[] | null;
  /** Columns, indexes and foreign keys as kept results. */
  lists: [ResultInfo, ResultInfo, ResultInfo];
}

/** Releases the lists of a structure nobody shows. */
export function releaseLists(info: StructureInfo) {
  for (const list of info.lists) resultsApi.release(list.id);
}

/** A cell: its row and the place of its column among the shown ones. */
export interface GridCell {
  row: number;
  column: number;
}

export interface FindResult {
  count: number;
  found: GridCell | null;
  /** The number of `found` among the matches, from 1. */
  number: number;
}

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
  /** Writes `'` before texts a spreadsheet would run as a formula. */
  guardFormulas: boolean;
}

export interface ExportOptions {
  format: "csv" | "xlsx" | "sql" | "json" | "markdown";
  csv: CsvOptions;
  rowsPerInsert: number;
  withDatabase: boolean;
}

export const DEFAULT_EXPORT_OPTIONS: ExportOptions = {
  format: "csv",
  csv: { delimiter: ",", header: true, null: "", bom: false, guardFormulas: false },
  rowsPerInsert: 100,
  withDatabase: true,
};

/** The whole value of a cell (see `results::CellView`). */
export type CellValue =
  | { kind: "null" }
  | { kind: "default" }
  | { kind: "text"; text: string }
  | { kind: "bytes"; size: number; hex: string; text: string | null };

export interface CellView {
  value: CellValue;
  column: string;
  typeName: string;
  binary: boolean;
  editable: boolean;
  loadable: boolean;
}

/** One step of a query plan. */
export interface PlanNode {
  label: string;
  details: string[];
  cost: string | null;
  rows: string | null;
  fullScan: boolean;
  children: PlanNode[];
}

/** Cells: these rows, each with these columns, in this order. */
export interface Selection {
  rows: number[];
  columns: number[];
}

export interface Summary {
  cells: number;
  values: number;
  numbers: number;
  sum: string | null;
  average: string | null;
  min: string | null;
  max: string | null;
}

export type CopyFormat = "cells" | "tsv" | "csv" | "json" | "markdown" | "insert" | "update" | "inList";

/** The table that copied INSERT and UPDATE statements name. */
export interface CopyTarget {
  driver: string;
  database: string | null;
  table: string;
  key: string[];
}

export interface Pasted {
  edits: EditsSummary;
  rows: number;
  columns: number;
}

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
  /** The filter with a condition on the value of a cell added. */
  filterByCell: (id: ResultId, row: number, column: number, kind: "equal" | "notEqual", driver: string, filter: string) =>
    invoke<string>("filter_by_cell", { id, row, column, kind, driver, filter }),
  /** The plan in a result of EXPLAIN, as a tree. */
  explainPlan: (id: ResultId) => invoke<PlanNode | null>("explain_plan", { id }),
  /** The filter of the rows that a key joins to a row. */
  keyFilter: (id: ResultId, row: number, columns: string[], targets: string[], driver: string) =>
    invoke<string>("key_filter", { id, row, columns, targets, driver }),
  /** The WHERE condition of filters typed under column names, by name. */
  columnFilters: (driver: string, filters: [string, string][]) => invoke<string>("column_filters", { driver, filters }),
  release: (id: ResultId) => invoke<void>("release_result", { id }).catch(() => {}),
  /** The text to type in, or `null` if the cell cannot be edited. */
  editStart: (id: ResultId, row: number, column: number) => invoke<string | null>("edit_start", { id, row, column }),
  editCell: (id: ResultId, row: number, column: number, edit: CellEdit) =>
    invoke<EditsSummary>("edit_cell", { id, row, column, edit }),
  addRow: (id: ResultId) => invoke<EditsSummary>("edit_add_row", { id }),
  cellValue: (id: ResultId, row: number, column: number) => invoke<CellView | null>("cell_value", { id, row, column }),
  /** The path written, or `null` when cancelled. */
  cellSaveFile: (id: ResultId, row: number, column: number) =>
    invoke<string | null>("cell_save_file", { id, row, column }),
  cellLoadFile: (id: ResultId, row: number, column: number) =>
    invoke<EditsSummary>("cell_load_file", { id, row, column }),
  toggleDelete: (id: ResultId, rows: number[]) => invoke<EditsSummary>("edit_toggle_delete", { id, rows }),
  discard: (id: ResultId) => invoke<EditsSummary>("edit_discard", { id }),
  /** The saved changes go into the rows; the result as it is now. */
  commit: (id: ResultId) => invoke<ResultInfo>("edit_commit", { id }),
  /** Where the next or previous cell with `text` is. */
  find: (id: ResultId, text: string, columns: number[], from: GridCell | null, backwards: boolean) =>
    invoke<FindResult>("result_find", { id, text, columns, from, backwards }),
  summary: (id: ResultId, selection: Selection) => invoke<Summary>("result_summary", { id, selection }),
  copyAs: (id: ResultId, selection: Selection, format: CopyFormat, target: CopyTarget) =>
    invoke<string>("result_copy_as", { id, selection, format, target }),
  /** Pasted text from (row, columns[0]) on; one value with `fill` goes into all of it. */
  paste: (id: ResultId, row: number, columns: number[], text: string, fill: Selection | null) =>
    invoke<Pasted>("edit_paste", { id, row, columns, text, fill }),
  /** Copies of the rows as new rows; the `skip` columns keep their default. */
  duplicate: (id: ResultId, rows: number[], skip: number[]) => invoke<EditsSummary>("edit_duplicate", { id, rows, skip }),
  preview: (id: ResultId, database: string, table: string, driver: string, key: string[]) =>
    invoke<string[]>("edit_preview", { id, database, table, driver, key }),
  /** Runs the statements of the preview; the answer comes as the worker
   *  event `editsApplied`. `runIn` is the database they run in. */
  save: (args: {
    id: ResultId;
    conn: number;
    request: number;
    runIn: string | null;
    database: string;
    table: string;
    driver: string;
    key: string[];
  }) => invoke<void>("edit_save", args),

  /** The answer comes as the worker event `structure`. */
  loadStructure: (conn: number, request: number, database: string, name: string, kind: string) =>
    invoke<void>("load_structure", { conn, request, database, name, kind }),
  exportText: (request: ExportRequest) => invoke<string>("export_text", { request }),

  /** The file written and how many texts were cut for Excel, or `null`
   *  when the user cancelled. */
  exportFile: (request: ExportRequest) => invoke<{ path: string; cut: number } | null>("export_file", { request }),
};

export type DumpContent = "structureAndData" | "structure" | "data";

export interface DumpOptions {
  content: DumpContent;
  /** Tables and views; empty means all. */
  objects: string[];
  routines: boolean;
  dropObjects: boolean;
  createDatabase: boolean;
  /** Who may do what with the objects (PostgreSQL). */
  privileges: boolean;
  rowsPerInsert: number;
}

/** An export of whole objects to a file, done by the core. */
export type ExportJob =
  | { kind: "sql"; database: string; options: DumpOptions }
  | { kind: "csv"; database: string; table: string; options: CsvOptions }
  /** Each table in a sheet of its own. */
  | { kind: "xlsx"; database: string; tables: string[] };

/** Tables copied to a database of another connection, or of the same. */
export interface CopyJob {
  database: string;
  toDatabase: string;
  content: DumpContent;
  /** Tables and views; empty means all. */
  objects: string[];
  routines: boolean;
  replace: boolean;
  /** Collations the target does not have, and what is used instead. */
  collations: Record<string, string>;
}

export interface CompareJob {
  database: string;
  table: string;
  toDatabase: string;
  toTable: string;
  /** The columns that match the rows; empty for the primary key or a
   *  unique index. */
  key: string[];
  /** Columns whose changes do not count. */
  ignore: string[];
  deleteExtra: boolean;
}

export const exportsApi = {
  /** The path chosen, or `null` when the save dialog was cancelled. */
  start: (conn: number, request: number, job: ExportJob) =>
    invoke<string | null>("export_objects", { conn, request, job }),
  /** Copies tables of `conn` to `to`; the end comes as the event `copied`. */
  copyTables: (conn: number, request: number, to: number, job: CopyJob) =>
    invoke<void>("copy_tables", { conn, request, to, job }),
  /** Compares the rows of two tables; the end comes as `dataCompared`. */
  compareData: (conn: number, request: number, to: number, job: CompareJob) =>
    invoke<void>("compare_data", { conn, request, to, job }),
  /** The same with all statements in a file; the path chosen or `null`. */
  saveComparison: (conn: number, request: number, to: number, job: CompareJob) =>
    invoke<string | null>("save_comparison", { conn, request, to, job }),
  cancel: (request: number) => invoke<void>("cancel_export", { request }),
};
