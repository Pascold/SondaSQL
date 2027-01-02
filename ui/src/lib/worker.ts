// Commands for the background worker of the core and the events it sends
// back. The shapes follow `sondasql_core::worker` (serde, camelCase).
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

import type { Diagram } from "./diagram";
import type { StatementError, StatementInfo } from "./queries";
import type { PageInfo, StructureInfo } from "./results";
import type { HostKey } from "./sessions";

export type ConnId = number;
export type RequestId = number;

/** A Rust `Result` as serde writes it. */
export type Result<T> = { Ok: T } | { Err: string };

export type Product = "mariadb" | "mysql" | "postgresql" | "sqlite" | "sqlserver";
export type ObjectKind =
  | "table"
  | "view"
  | "procedure"
  | "function"
  | "trigger"
  | "event"
  | "sequence"
  | "type"
  | "extension";
export type TlsMode = "disabled" | "unverified" | "verified" | "verifiedCa";

export interface ServerInfo {
  product: Product;
  version: string;
  versionString: string;
  tls: boolean;
}

export interface DbObject {
  name: string;
  kind: ObjectKind;
  /** `materialized` for a view; `enum`, `domain`, `composite` or `range`
   *  for a type; the version of an extension. */
  detail?: string;
}

/** A schema of a database; `namespace` names it where a database is asked for. */
export interface SchemaInfo {
  name: string;
  namespace: string;
}

export type WorkerEvent =
  | { type: "connectionTested"; request: RequestId; result: Result<ServerInfo> }
  | { type: "passwordLoaded"; session: string; result: Result<string | null> }
  | { type: "sshHostKey"; request: RequestId; result: Result<HostKey> }
  | { type: "passwordStored"; session: string; result: Result<null> }
  | { type: "connected"; conn: ConnId; result: Result<ServerInfo> }
  | { type: "databases"; conn: ConnId; request: RequestId; result: Result<string[]> }
  | { type: "objects"; conn: ConnId; request: RequestId; database: string; result: Result<DbObject[]> }
  | { type: "schemas"; conn: ConnId; request: RequestId; database: string; result: Result<SchemaInfo[]> }
  | { type: "page"; conn: ConnId; request: RequestId; result: Result<PageInfo> }
  | { type: "structure"; conn: ConnId; request: RequestId; result: Result<StructureInfo> }
  | { type: "diagram"; conn: ConnId; request: RequestId; result: Result<Diagram> }
  | { type: "editsApplied"; conn: ConnId; request: RequestId; result: { Ok: number } | { Err: EditError } }
  | { type: "statement"; conn: ConnId; request: RequestId; index: number; result: { Ok: StatementInfo } | { Err: StatementError } }
  | { type: "executed"; conn: ConnId; request: RequestId; cancelled: boolean }
  /** A statement ran past the query timeout of the session and was cancelled. */
  | { type: "statementTimedOut"; conn: ConnId; request: RequestId; index: number; seconds: number }
  /** A broken connection was opened again. */
  | { type: "reconnected"; conn: ConnId }
  /** The transaction of a connection opened, changed or closed. */
  | { type: "transaction"; conn: ConnId; open: boolean; changes: number }
  /** The server ended a transaction with changes by itself. */
  | { type: "transactionClosed"; conn: ConnId; committed: boolean }
  /** The session stopped or started to commit by itself. */
  | { type: "autocommit"; conn: ConnId; on: boolean }
  /** The connection broke in a transaction; the server rolled it back. */
  | { type: "transactionLost"; conn: ConnId }
  | { type: "transactionEnded"; conn: ConnId; request: RequestId; commit: boolean; result: Result<null> }
  | { type: "completions"; conn: ConnId; request: RequestId; database: string; result: Result<number> }
  | { type: "exportProgress"; request: RequestId; progress: ExportProgress }
  | { type: "exported"; request: RequestId; result: Result<ExportSummary>; cancelled: boolean }
  | {
      type: "copied";
      request: RequestId;
      result: { Ok: CopySummary } | { Err: ImportIssue };
      cancelled: boolean;
      /** Not started: the target needs these other collations. */
      collations: CollationChange[];
    }
  | { type: "dataCompared"; request: RequestId; result: Result<DataComparison>; cancelled: boolean }
  | { type: "importProgress"; request: RequestId; progress: ImportProgress }
  | { type: "imported"; request: RequestId; result: { Ok: ImportSummary } | { Err: ImportIssue }; cancelled: boolean }
  | { type: "cancelFailed"; conn: ConnId; error: string };

/** A collation the target of a copy does not have. */
export interface CollationChange {
  from: string;
  /** The most similar one that it has. */
  to: string;
  /** The tables, views and routines that use it. */
  objects: string[];
}

export interface ExportProgress {
  object: string;
  done: number;
  total: number;
  rows: number;
}

export interface ExportSummary {
  objects: number;
  rows: number;
  /** Texts cut because a cell of Excel cannot hold them. */
  cut: number;
}

/** A cell of a row that differs; `null` is NULL. */
export interface CellChange {
  column: string;
  from: string | null;
  to: string | null;
}

export interface RowDifference {
  change: "added" | "changed" | "removed";
  key: string[];
  cells: CellChange[];
}

/** How the rows of two tables differ, and what makes the second one the
 *  same. */
export interface DataComparison {
  key: string[];
  /** `key` is the primary key. */
  primary: boolean;
  /** Columns left out, as the server numbers them. */
  numbered: string[];
  /** The other columns, with the number of rows where each differs. */
  columns: { name: string; rows: number }[];
  onlyHere: string[];
  onlyThere: string[];
  same: number;
  added: number;
  changed: number;
  removed: number;
  rows: RowDifference[];
  statements: number;
  /** Empty if the statements are too many to show. */
  script: string;
  complete: boolean;
}

export interface CopySummary {
  objects: number;
  rows: number;
  /** Foreign keys the target refused. */
  issues: ImportIssue[];
}

export interface ImportProgress {
  /** Bytes of the file read, of `total`. */
  bytes: number;
  total: number;
  statements: number;
  errors: number;
  /** Rows a CSV import added. */
  rows: number;
}

/** A failed statement, or why the file could not be read. */
export interface ImportIssue {
  /** Line in the file, from 1. */
  line: number | null;
  statement: string | null;
  message: string;
}

/** Rows of a CSV file with another number of fields than its first one. */
export interface UnevenRows {
  expected: number;
  rows: number;
  /** Lines the first of them start on. */
  lines: number[];
}

export interface ImportSummary {
  statements: number;
  errors: number;
  /** Rows a CSV import added. */
  rows: number;
  /** The first failed statements. */
  issues: ImportIssue[];
  /** Rows of a CSV file with too few or too many fields. */
  uneven: UnevenRows;
}


/** Why saving edits failed; nothing was saved. */
export type EditError =
  | { kind: "statement"; detail: { index: number; message: string } }
  | { kind: "rowCount"; detail: { index: number; rows: number } }
  /** Someone else changed the cell since it was loaded; `null` is NULL. */
  | { kind: "changed"; detail: { index: number; column: string; now: string | null } }
  | { kind: "other"; detail: string };

export interface SortOrder {
  column: string;
  descending: boolean;
}

/** One page of a table's rows. */
export interface PageQuery {
  database: string;
  table: string;
  /** A `WHERE` condition without the keyword. */
  filter: string | null;
  order: SortOrder | null;
  offset: number;
  limit: number;
}

/** Commands the web view sends without a dedicated Tauri command. */
export type WorkerCommand =
  | { type: "disconnect"; conn: ConnId }
  | { type: "listDatabases"; conn: ConnId; request: RequestId }
  | { type: "listObjects"; conn: ConnId; request: RequestId; database: string }
  | { type: "listSchemas"; conn: ConnId; request: RequestId; database: string }
  | { type: "selectPage"; conn: ConnId; request: RequestId; query: PageQuery }
  | { type: "loadStructure"; conn: ConnId; request: RequestId; database: string; name: string; kind: ObjectKind }
  | { type: "loadDiagram"; conn: ConnId; request: RequestId; database: string }
  | { type: "loadCompletions"; conn: ConnId; request: RequestId; database: string }
  | { type: "execute"; conn: ConnId; request: RequestId; database: string | null; statements: string[]; maxRows: number }
  /** With `request` only that command stops, not another that runs now. */
  | { type: "cancel"; conn: ConnId; request?: RequestId }
  | { type: "setManualCommit"; conn: ConnId; manual: boolean }
  | { type: "endTransaction"; conn: ConnId; request: RequestId; commit: boolean };



export function sendToWorker(command: WorkerCommand): Promise<void> {
  return invoke("worker_send", { command });
}

const PRODUCT_NAMES: Record<Product, string> = {
  mariadb: "MariaDB",
  mysql: "MySQL",
  postgresql: "PostgreSQL",
  sqlite: "SQLite",
  sqlserver: "SQL Server",
};

/** "MariaDB 11.4.4". */
export function serverLabel(info: ServerInfo): string {
  return `${PRODUCT_NAMES[info.product]} ${info.version}`;
}

type Handler = (event: WorkerEvent) => void;
const handlers = new Set<Handler>();

/** Calls `handler` for every worker event until the returned function is
 *  called. */
export function onWorkerEvent(handler: Handler): () => void {
  handlers.add(handler);
  return () => handlers.delete(handler);
}

let listening: Promise<unknown> | null = null;

/** Starts passing worker events to the handlers; once per page. */
export function listenToWorker() {
  listening ??= listen<WorkerEvent>("worker", ({ payload }) => {
    // A handler that fails must not keep the others from their events.
    for (const handler of handlers) {
      try {
        handler(payload);
      } catch (error) {
        console.error("a worker event could not be handled", payload.type, error);
      }
    }
  });
}

let nextRequest = 1;

/** A new id for a request, so its answer can be matched. */
/** Requests run outside a query tab (see `execute` in tools.ts): the query
 *  tabs leave their results alone. */
export const externalRequests = new Set<RequestId>();

export function requestId(): RequestId {
  return nextRequest++;
}
