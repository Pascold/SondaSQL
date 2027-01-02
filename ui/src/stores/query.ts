// The query tabs: the text of each editor, its last run and the names for
// completion. Rows of results stay on the Rust side.
import { create } from "zustand";

import type { FileFormat } from "@/lib/files";
import { queriesApi, type OutcomeInfo, type RunMode, type RunStatement, type StatementError, type StatementInfo } from "@/lib/queries";
import { resultsApi, type ResultInfo } from "@/lib/results";
import { externalRequests, requestId, sendToWorker, type ConnId, type RequestId, type WorkerEvent } from "@/lib/worker";

import { showError, useApp } from "./app";
import { connectionOf, useConnections } from "./connections";
import { useData } from "./data";

export interface QueryRun {
  request: RequestId;
  statements: RunStatement[];
  changesNames: boolean;
  /** When the run started (`Date.now()`). */
  startedAt: number;
  /** Seconds the whole run took, once it is over. */
  seconds: number | null;
  running: boolean;
  cancelRequested: boolean;
  cancelled: boolean;
  cancelError: string | null;
  /** Finished statements in order. */
  done: { index: number; info: StatementInfo }[];
  error: (StatementError & { index: number }) | null;
  /** The statement stopped by the query timeout of the session. */
  timedOut?: { index: number; seconds: number };
}

/** A result with rows of a run. */
export interface RowsResult {
  result: ResultInfo;
  truncated: boolean;
  total: number;
  /** Reading stopped: there are more rows than `total`. */
  stopped: boolean;
  /** Editor line of its statement, from 0. */
  line: number;
  /** The statement, as it ran. */
  sql: string;
}

/** The SQL file an editor shows. */
export interface EditorFile {
  path: string;
  name: string;
  /** How the file was written; `null` when it could not be read. */
  format: FileFormat | null;
}

export interface QueryTabState {
  conn: ConnId;
  /** The database statements run in; `null` is the session's default. */
  database: string | null;
  text: string;
  /** The SQL file shown, if any. */
  file: EditorFile | null;
  /** The text as last read from or saved to the file; `null` when
   *  unknown, which counts as changed. */
  savedText: string | null;
  /** The editor's selection (or cursor) in UTF-16 units. */
  selection: { from: number; to: number };
  run: QueryRun | null;
  /** The shown result: a number into the results with rows, or the
   *  messages. */
  view: number | "messages";
}

/** The editor has changes its file does not have. */
export function isModified(tab: QueryTabState | undefined): boolean {
  return !!tab?.file && tab.text !== tab.savedText;
}

/** True if a result of query tab `id` has unsaved changes. */
export function resultEdits(id: string): boolean {
  return Object.values(useData.getState().views).some((v) => v.owner === id && v.edits.changes > 0);
}

/** Results with rows of a run, in order. */
export function rowsResults(run: QueryRun | null): RowsResult[] {
  if (!run) return [];
  return run.done.flatMap(({ index, info }) =>
    info.outcomes
      .filter((o): o is Extract<OutcomeInfo, { kind: "rows" }> => o.kind === "rows")
      .map((o) => ({
        result: o.result,
        truncated: o.truncated,
        total: o.total,
        stopped: o.stopped,
        line: run.statements[index]?.line ?? 0,
        sql: run.statements[index]?.text ?? "",
      })),
  );
}

type NamesState = "loading" | "loaded" | "failed";

interface QueryStore {
  tabs: Record<string, QueryTabState>;
  /** Names for completion by `conn/database`. */
  names: Record<string, { state: NamesState; request: RequestId }>;
  create: (id: string, conn: ConnId, database: string | null, text?: string, file?: EditorFile | null, savedText?: string | null) => void;
  /** Shows a file: `savedText` is what it holds. With `keepText` the
   *  editor keeps its text (just saved). */
  setFile: (id: string, file: EditorFile, savedText: string, keepText?: boolean) => void;
  setText: (id: string, text: string) => void;
  setSelection: (id: string, from: number, to: number) => void;
  setDatabase: (id: string, database: string | null) => void;
  setView: (id: string, view: number | "messages") => void;
  /** Runs statements: all, the selection or the one at the cursor. With
   *  named parameters it asks for their values first (`asking`). */
  run: (id: string, mode: RunMode, params?: Record<string, string>) => void;
  /** A run waiting for the values of its parameters. */
  asking: { id: string; mode: RunMode; names: string[] } | null;
  stopAsking: () => void;
  /** A run that would change every row of `tables`, waiting for a yes;
   *  `run` goes on with it. */
  everyRow: { tables: string[]; run: () => void } | null;
  /** Stops the running statement; false when nothing runs. */
  cancel: (id: string) => boolean;
  /** Adds `sql` as a statement at the end of the editor. */
  append: (id: string, sql: string) => void;
  /** Reads the names of the tab's database (again with `force`). */
  loadNames: (id: string, force?: boolean) => void;
  /** Reads the names of another database of a connection, once; done when
   *  they are there, or after a while without them. */
  loadNamesOf: (conn: ConnId, database: string) => Promise<void>;
  close: (id: string) => void;
  handle: (event: WorkerEvent) => void;
}

/** How long a completion waits for the names of another database, in ms. */
const NAMES_WAIT = 2000;

const namesKey = (conn: ConnId, database: string) => `${conn}/${database}`;

/** Events of runs whose plan has not come back yet: a quick statement can
 *  be done before the answer of `run_query`. They are handled with the
 *  plan. */
const early = new Map<RequestId, WorkerEvent[]>();

function release(run: QueryRun | null) {
  for (const result of rowsResults(run)) resultsApi.release(result.result.id);
}

export const useQueries = create<QueryStore>((set, get) => {
  const patch = (id: string, change: Partial<QueryTabState>) =>
    set((s) => (s.tabs[id] ? { tabs: { ...s.tabs, [id]: { ...s.tabs[id], ...change } } } : s));
  const patchRun = (request: RequestId, change: (run: QueryRun, tab: QueryTabState) => Partial<QueryTabState>) => {
    const entry = Object.entries(get().tabs).find(([, tab]) => tab.run?.request === request);
    if (entry && entry[1].run) patch(entry[0], change(entry[1].run, entry[1]));
  };

  const load = (conn: ConnId, database: string, force: boolean) => {
    const key = namesKey(conn, database);
    const known = get().names[key];
    if (known && !force && known.state !== "failed") return;
    const request = requestId();
    set((s) => ({ names: { ...s.names, [key]: { state: "loading", request } } }));
    sendToWorker({ type: "loadCompletions", conn, request, database }).catch(() =>
      set((s) => ({ names: { ...s.names, [key]: { state: "failed", request } } })),
    );
  };

  return {
    tabs: {},
    names: {},

    create(id, conn, database, text = "", file = null, savedText = null) {
      if (get().tabs[id]) return;
      set((s) => ({
        tabs: { ...s.tabs, [id]: { conn, database, text, file, savedText, selection: { from: 0, to: 0 }, run: null, view: "messages" } },
      }));
      get().loadNames(id);
    },

    setText: (id, text) => patch(id, { text }),
    setFile: (id, file, savedText, keepText = false) =>
      patch(id, keepText ? { file, savedText } : { file, savedText, text: savedText }),
    setSelection: (id, from, to) => patch(id, { selection: { from, to } }),
    setDatabase(id, database) {
      patch(id, { database });
      get().loadNames(id);
    },
    setView: (id, view) => patch(id, { view }),

    everyRow: null,
    asking: null,
    stopAsking: () => set({ asking: null }),

    run(id, mode, params) {
      const tab = get().tabs[id];
      if (!tab || tab.run?.running) return;
      // A new run replaces the results, and their changes with them.
      if (resultEdits(id)) {
        useApp.getState().setNotice({ key: "edit.result_unsaved", args: {} });
        return;
      }
      const { from, to } = tab.selection;

      const connection = connectionOf(useConnections.getState().list, tab.conn)?.session;
      const session = connection?.name ?? "";
      const driver = connection?.driver ?? "";
      if (!params) {
        // Named parameters: their values are asked for, then it runs. A
        // statement without WHERE is asked about first.
        queriesApi.check(driver, tab.text, mode, from, to).then(({ parameters, everyRow }) => {
          const go = () => {
            if (parameters.length > 0) set({ asking: { id, mode, names: parameters } });
            else get().run(id, mode, {});
          };
          const ask = everyRow.length > 0 && useApp.getState().confirmEveryRow && !connection?.read_only;
          if (ask) set({ everyRow: { tables: everyRow, run: go } });
          else go();
        }, showError);
        return;
      }
      set({ asking: null });
      const request = requestId();
      early.set(request, []);
      queriesApi
        .run({
          conn: tab.conn,
          request,
          database: tab.database,
          session,
          driver,
          script: tab.text,
          mode,
          from,
          to,
          params: Object.keys(params).length > 0 ? params : null,
        })
        .then((plan) => {
          useData.getState().closeOwned(id);
          release(get().tabs[id]?.run ?? null);
          const nothing = plan.statements.length === 0;
          patch(id, {
            view: "messages",
            run: {
              request,
              statements: plan.statements,
              changesNames: plan.changesNames,
              startedAt: Date.now(),
              seconds: nothing ? 0 : null,
              running: !nothing,
              cancelRequested: false,
              cancelled: false,
              cancelError: null,
              done: [],
              error: null,
            },
          });
          if (plan.historyError) useApp.getState().setNotice({ text: plan.historyError });
          const waiting = early.get(request) ?? [];
          early.delete(request);
          for (const event of waiting) get().handle(event);
        }, (error) => {
          early.delete(request);
          showError(error);
        });
    },

    cancel(id) {
      const tab = get().tabs[id];
      if (!tab?.run?.running) return false;
      patch(id, { run: { ...tab.run, cancelRequested: true } });
      sendToWorker({ type: "cancel", conn: tab.conn, request: tab.run.request }).catch(showError);
      return true;
    },

    append(id, sql) {
      const tab = get().tabs[id];
      if (!tab) return;
      queriesApi.append(connectionOf(useConnections.getState().list, tab.conn)?.session.driver ?? null, tab.text, sql).then((text) => patch(id, { text }), showError);
    },

    loadNames(id, force = false) {
      const tab = get().tabs[id];
      if (!tab?.database) return;
      load(tab.conn, tab.database, force);
    },
    loadNamesOf(conn, database) {
      load(conn, database, false);
      const loading = () => get().names[namesKey(conn, database)]?.state === "loading";
      if (!loading()) return Promise.resolve();
      return new Promise((resolve) => {
        const finish = () => {
          stop();
          clearTimeout(timer);
          resolve();
        };
        const stop = useQueries.subscribe(() => !loading() && finish());
        const timer = setTimeout(finish, NAMES_WAIT);
      });
    },

    close(id) {
      const tab = get().tabs[id];
      if (!tab) return;
      if (tab.run?.running) sendToWorker({ type: "cancel", conn: tab.conn, request: tab.run.request }).catch(() => {});
      useData.getState().closeOwned(id);
      release(tab.run);
      set((s) => {
        const tabs = { ...s.tabs };
        delete tabs[id];
        return { tabs };
      });
    },

    handle(event) {
      const waiting = "request" in event ? early.get(event.request) : undefined;
      if (waiting) {
        waiting.push(event);
        return;
      }
      switch (event.type) {
        case "statement": {
          const entry = Object.entries(get().tabs).find(([, tab]) => tab.run?.request === event.request);
          if (!entry) {
            // Statements run outside the query tabs keep their rows.
            if (externalRequests.has(event.request)) return;
            // A run nobody shows any more: its rows are not needed.
            if ("Ok" in event.result) {
              for (const o of event.result.Ok.outcomes) if (o.kind === "rows") resultsApi.release(o.result.id);
            }
            return;
          }
          patchRun(event.request, (run, tab) => {
            if ("Err" in event.result) {
              const error = { ...event.result.Err, index: event.index };
              return { run: { ...run, error } };
            }
            const done = [...run.done, { index: event.index, info: event.result.Ok }];
            const next = { ...run, done };
            // The first result with rows is shown as soon as it arrives.
            const firstRows = rowsResults(run).length === 0 && rowsResults(next).length > 0;
            return { run: next, view: firstRows ? 0 : tab.view };
          });
          return;
        }
        case "statementTimedOut":
          patchRun(event.request, (run) => ({ run: { ...run, timedOut: { index: event.index, seconds: event.seconds } } }));
          return;
        case "executed": {
          const entry = Object.entries(get().tabs).find(([, tab]) => tab.run?.request === event.request);
          patchRun(event.request, (run) => ({
            run: {
              ...run,
              running: false,
              cancelled: event.cancelled,
              seconds: (Date.now() - run.startedAt) / 1000,
            },
          }));
          // Tables or columns may have changed: their names are read again.
          if (entry?.[1].run?.changesNames) {
            get().loadNames(entry[0], true);
            // The tree shows the new or dropped tables without F5.
            const { conn, database } = entry[1];
            const node = connectionOf(useConnections.getState().list, conn)?.databases;
            const shown = node?.state === "loaded" && node.value.find((d) => d.name === database);
            if (database && shown && shown.objects.state !== "idle") {
              useConnections.getState().loadObjects(conn, database);
            }
          }
          return;
        }
        case "cancelFailed": {
          const entry = Object.entries(get().tabs).find(([, tab]) => tab.conn === event.conn && tab.run?.running);
          if (entry?.[1].run) patch(entry[0], { run: { ...entry[1].run, cancelError: event.error } });
          return;
        }
        case "completions": {
          const key = namesKey(event.conn, event.database);
          if (get().names[key]?.request !== event.request) return;
          const state: NamesState = "Ok" in event.result ? "loaded" : "failed";
          set((s) => ({ names: { ...s.names, [key]: { state, request: event.request } } }));
          return;
        }
        default:
          return;
      }
    },
  };
});
