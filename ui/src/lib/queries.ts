// The query editor's commands on the Rust side.
import { invoke } from "@tauri-apps/api/core";

import type { ResultInfo } from "./results";
import type { ConnId, RequestId } from "./worker";

export type RunMode = "all" | "selection" | "current" | "explain";

export interface RunStatement {
  text: string;
  /** Line of its first character in the editor, from 0. */
  line: number;
}

export interface RunPlan {
  statements: RunStatement[];
  /** Names for completion are read again after the run. */
  changesNames: boolean;
  historyError: string | null;
}

export type OutcomeInfo =
  | { kind: "rows"; result: ResultInfo; truncated: boolean; total: number; /** There are more than `total`. */ stopped: boolean }
  | { kind: "affected"; rows: number; lastInsertId: number | null; warnings: number }
  /** What the statement printed. */
  | { kind: "messages"; lines: string[] };

export interface StatementInfo {
  outcomes: OutcomeInfo[];
  seconds: number;
}

export interface StatementError {
  message: string;
  /** Editor line, from 0. */
  line: number;
}

export interface Suggestion {
  label: string;
  /** Put in place of the word. */
  text: string;
  kind: "table" | "column" | "function" | "keyword";
  /** The table of a column, where the statement uses several. */
  detail?: string;
}

export interface Completions {
  from: number;
  to: number;
  items: Suggestion[];
}

export interface HistoryItem {
  time: number;
  session: string;
  database?: string;
  sql: string;
  /** Text key and its number, for example `["history.minutes_ago", 5]`. */
  age: [string, number];
}

export const queriesApi = {
  run: (args: {
    conn: ConnId;
    request: RequestId;
    database: string | null;
    /** The name the history shows. */
    session: string;
    /** The database type, whose rules split the script. */
    driver: string;
    script: string;
    mode: RunMode;
    from: number;
    to: number;
    /** Values of the named parameters (`:name`), by name. */
    params: Record<string, string> | null;
  }) => invoke<RunPlan>("run_query", args),
  /** What to ask before a run of `mode`: the values of the named
   *  parameters, and about tables an `UPDATE` or `DELETE` without `WHERE`
   *  changes whole. */
  check: (driver: string, script: string, mode: RunMode, from: number, to: number) =>
    invoke<{ parameters: string[]; everyRow: string[] }>("check_query", { driver, script, mode, from, to }),
  /** The databases or schemas the tables of the statement around `cursor` are in. */
  spacesUsed: (driver: string, text: string, cursor: number) => invoke<string[]>("spaces_used", { driver, text, cursor }),
  /** `others`: databases or schemas the text names before a dot, each with its namespace. */
  complete: (
    conn: ConnId,
    database: string | null,
    text: string,
    cursor: number,
    explicit: boolean,
    driver: string,
    others: [string, string][],
  ) => invoke<Completions | null>("complete", { conn, database, text, cursor, explicit, driver, others }),
  append: (driver: string | null, text: string, sql: string) =>
    invoke<string>("append_statement", { driver, text, sql }),
  /** True if a result of `sql` shows one row of its table per row. */
  selectsOneTable: (driver: string, sql: string) => invoke<boolean>("selects_one_table", { driver, sql }),
  history: (filter: string) => invoke<[HistoryItem[], number]>("history_entries", { filter }),
  clearHistory: () => invoke<void>("history_clear"),
};
