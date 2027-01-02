// SQL the core writes for the web view, and running a few statements
// outside a query tab.
import { invoke } from "@tauri-apps/api/core";

import type { StatementInfo } from "./queries";
import { resultsApi, type ColumnInfo } from "./results";
import { externalRequests, onWorkerEvent, requestId, sendToWorker, type ConnId, type ObjectKind, type RequestId } from "./worker";

export type QueryKind = "select" | "insert" | "update" | "delete";

export type Operation =
  | { kind: "createDatabase"; database: string }
  | { kind: "dropDatabase"; database: string }
  | { kind: "emptyTable"; database: string; table: string }
  | { kind: "dropTable"; database: string; table: string }
  | { kind: "dropView"; database: string; view: string }
  | { kind: "renameTable"; database: string; table: string; name: string }
  /** A copy of `table`; `columns` are the ones whose values are copied. */
  | { kind: "copyTable"; database: string; table: string; name: string; data: boolean; columns: string[]; create?: string }
  | { kind: "dropRoutine"; database: string; name: string; function: boolean }
  | { kind: "dropTrigger"; database: string; name: string }
  | { kind: "dropEvent"; database: string; name: string }
  /** Drops a sequence, a type or an extension. */
  | { kind: "dropObject"; database: string; name: string; object: ObjectKind }
  | { kind: "refreshView"; database: string; view: string };

export interface OperationPlan {
  statements: string[];
  /** The name to type before it runs; `null` when it loses no data. */
  confirmation: string | null;
}

export const toolsApi = {
  format: (text: string, driver: string | null) => invoke<string>("format_sql", { text, driver }),
  queryTemplate: (driver: string, database: string, table: string, columns: ColumnInfo[], primaryKey: string[] | null, kind: QueryKind) =>
    invoke<string>("query_template", { driver, database, table, columns, primaryKey, kind }),
  operation: (driver: string, operation: Operation) => invoke<OperationPlan>("operation_statement", { driver, operation }),
  processStatements: (driver: string) => invoke<{ list: string } | null>("process_statements", { driver }),
  variableStatements: (driver: string) =>
    invoke<{ variables: string; status: string } | null>("variable_statements", { driver }),
  killStatement: (driver: string, id: number, queryOnly: boolean) =>
    invoke<string | null>("kill_statement", { driver, id, queryOnly }),
};

/** What a few statements run with [`execute`] gave. */
export interface Executed {
  /** Results of the statements that ran, in order. */
  done: StatementInfo[];
  /** The message of the statement that failed; the rest did not run. */
  error: string | null;
}

/** Runs `statements` on the connection `conn` (after what it is doing),
 *  without the query history. Results with rows stay kept until
 *  `keepRows` lets go of them: without it they are released. `onRequest`
 *  gets the number of the request, to cancel it. */
export function execute(
  conn: ConnId,
  database: string | null,
  statements: string[],
  keepRows = false,
  onRequest?: (request: RequestId) => void,
): Promise<Executed> {
  const request = requestId();
  onRequest?.(request);
  externalRequests.add(request);
  return new Promise((resolve, reject) => {
    const done: StatementInfo[] = [];
    let error: string | null = null;
    const stop = onWorkerEvent((event) => {
      if (event.type === "statement" && event.request === request) {
        if ("Ok" in event.result) {
          done.push(event.result.Ok);
          if (!keepRows) for (const o of event.result.Ok.outcomes) if (o.kind === "rows") resultsApi.release(o.result.id);
        } else {
          error = event.result.Err.message;
        }
      } else if (event.type === "executed" && event.request === request) {
        stop();
        externalRequests.delete(request);
        resolve({ done, error });
      }
    });
    sendToWorker({ type: "execute", conn, request, database, statements, maxRows: 10_000 }).catch((e) => {
      stop();
      externalRequests.delete(request);
      reject(e);
    });
  });
}

/** What makes the tables of a target like those of a source. */
export interface Comparison {
  /** Statements; each table's after a `-- table` comment. */
  statements: string[];
  /** Tables that are the same. */
  same: string[];
  /** Tables left out, with the reason. */
  skipped: [string, string][];
}

export const compareApi = {
  /** `tables`: each table's CREATE statement in the source and the target,
   *  `null` where it is missing. */
  compare: (
    driver: string,
    targetDatabase: string,
    tables: { name: string; source: string | null; target: string | null }[],
    dropExtra: boolean,
  ) => invoke<Comparison>("compare_structures", { driver, targetDatabase, tables, dropExtra }),
};
