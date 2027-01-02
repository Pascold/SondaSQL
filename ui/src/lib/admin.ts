// Table maintenance, finding text, the editors of views, routines and
// triggers, the user manager and favorite queries. The core writes the SQL;
// the web view runs it with `execute`.
import { invoke } from "@tauri-apps/api/core";

import type { DesignProblem } from "./design";
import { resultsApi } from "./results";
import { execute } from "./tools";
import type { ConnId, ObjectKind, RequestId } from "./worker";

export type MaintenanceKind = "analyze" | "check" | "optimize" | "repair";
export const MAINTENANCE_KINDS: MaintenanceKind[] = ["analyze", "check", "optimize", "repair"];

export interface Maintenance {
  kind: MaintenanceKind;
  option: string | null;
}

export type SearchMatch = "contains" | "exact" | "startsWith" | "regex";
export type SearchColumns = "text" | "all";

export interface SearchOptions {
  text: string;
  matching: SearchMatch;
  columns: SearchColumns;
}

export interface SearchColumn {
  table: string;
  column: string;
  dataType: string;
}

export interface TableSearch {
  table: string;
  columns: number;
  /** For the filter of the Data tab. */
  condition: string;
  statement: string;
}

export interface Parameter {
  mode: string;
  name: string;
  dataType: string;
}

/** A view, routine or trigger as its editor shows it (see
 *  `sondasql_core::objects`). */
export interface ObjectDesign {
  kind: ObjectKind;
  name: string;
  definer: string;
  security: string;
  algorithm: string;
  checkOption: string;
  parameters: Parameter[];
  returns: string;
  deterministic: boolean;
  dataAccess: string;
  comment: string;
  timing: string;
  event: string;
  table: string;
  schedule: string;
  preserve: boolean;
  status: string;
  body: string;
  /** PostgreSQL routines: the language of the body. */
  language: string;
}

export interface ObjectPlan {
  statements: string[];
  /** The first statement drops the object: if making it again fails, the
   *  old CREATE statement brings it back. */
  dropsFirst: boolean;
  /** Makes the new object under another name and drops it, so that a
   *  mistake shows while the old one is still there. */
  check: { prepare: string | null; make: string; clean: string } | null;
  /** Run before everything else, and after it, whether it failed or not. */
  before: string[];
  after: string[];
  problems: DesignProblem[];
}

export interface Account {
  user: string;
  host: string;
}

export type GrantScope =
  | { level: "global" }
  | { level: "database"; database: string }
  | { level: "table"; database: string; table: string };

export interface Grant {
  scope: GrantScope;
  privileges: string[];
  grantOption: boolean;
  kept: string[];
}

export interface UserDesign {
  original: Account | null;
  user: string;
  host: string;
  /** A new password; `null` keeps the old one. */
  password: string | null;
  grants: Grant[];
  other: string[];
}

export interface UserStatement {
  run: string;
  /** The same without the password. */
  shown: string;
}

export interface UserPlan {
  statements: UserStatement[];
  problems: DesignProblem[];
}

export interface UserTools {
  listAccounts: string;
  global: string[];
  database: string[];
  /** Privileges on a schema (a namespace `database.schema`). */
  schema: string[];
  table: string[];
  /** Accounts have a host. */
  hosts: boolean;
}

export interface Favorite {
  name: string;
  sql: string;
  created: number;
}

export const adminApi = {
  maintenance: (driver: string, database: string, tables: string[], task: Maintenance) =>
    invoke<string[]>("maintenance_statement", { driver, database, tables, task }),
  maintenanceOptions: (driver: string) =>
    invoke<Partial<Record<MaintenanceKind, string[]>>>("maintenance_options", { driver }),
  searchColumns: (driver: string, database: string) =>
    invoke<string | null>("search_columns_statement", { driver, database }),
  searchPlan: (driver: string, database: string, columns: SearchColumn[], options: SearchOptions) =>
    invoke<TableSearch[]>("search_plan", { driver, database, columns, options }),
  objectDesign: (driver: string, kind: ObjectKind, create: string) =>
    invoke<ObjectDesign | null>("object_design", { driver, kind, create }),
  newObject: (driver: string | null, kind: ObjectKind, table: string) =>
    invoke<ObjectDesign>("new_object", { driver, kind, table }),
  objectStatements: (driver: string, database: string, original: ObjectDesign | null, design: ObjectDesign) =>
    invoke<ObjectPlan>("object_statements", { driver, database, original, design }),
  userTools: (driver: string) => invoke<UserTools | null>("user_tools", { driver }),
  grantsStatement: (driver: string, account: Account) => invoke<string>("user_grants_statement", { driver, account }),
  userDesign: (driver: string, account: Account, grants: string[]) =>
    invoke<UserDesign>("user_design", { driver, account, grants }),
  userStatements: (driver: string, original: UserDesign | null, design: UserDesign) =>
    invoke<UserPlan>("user_statements", { driver, original, design }),
  dropUser: (driver: string, account: Account) => invoke<string>("drop_user_statement", { driver, account }),
  favorites: () => invoke<Favorite[]>("favorites"),
  saveFavorites: (items: Favorite[]) => invoke<Favorite[]>("save_favorites", { items }),
};

/** The rows of `sql` as text, with the names of its columns (lower case),
 *  and what it printed. */
export async function readRows(
  conn: ConnId,
  database: string | null,
  sql: string,
  onRequest?: (request: RequestId) => void,
): Promise<{ columns: string[]; rows: (string | null)[][]; messages: string[] }> {
  const done = await execute(conn, database, [sql], true, onRequest);
  const outcome = done.done[0]?.outcomes.find((o) => o.kind === "rows");
  if (done.error) throw done.error;
  const messages = (done.done[0]?.outcomes ?? []).flatMap((o) => (o.kind === "messages" ? o.lines : []));
  if (!outcome || outcome.kind !== "rows") return { columns: [], rows: [], messages };
  try {
    const rows = await resultsApi.rows(outcome.result.id, 0, outcome.result.rowCount);
    return { columns: outcome.result.columns.map((c) => c.name.toLowerCase()), rows: rows.map((r) => r.cells), messages };
  } finally {
    resultsApi.release(outcome.result.id);
  }
}

/** How a scope is written in the list. */
export function scopeLabel(scope: GrantScope): string {
  switch (scope.level) {
    case "global":
      return "*.*";
    case "database":
      return `${scope.database}.*`;
    case "table":
      return `${scope.database}.${scope.table}`;
  }
}

export function sameScope(a: GrantScope, b: GrantScope): boolean {
  return scopeLabel(a) === scopeLabel(b) && a.level === b.level;
}
