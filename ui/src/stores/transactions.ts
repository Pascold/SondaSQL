// Transactions of the open connections: manual commit mode, whether a
// transaction is open and how many statements changed something in it.
// A connection is shared by the tree, the Data tabs and the query tabs of
// a session, so its transaction is too.
import { create } from "zustand";

import { requestId, sendToWorker, type ConnId, type RequestId, type WorkerEvent } from "@/lib/worker";

import { showError, useApp } from "./app";
import { connectionOf, useConnections } from "./connections";
import { useData } from "./data";

export interface TransactionState {
  /** Manual commit mode: statements of the user wait for a commit. */
  manual: boolean;
  /** A transaction is open on the connection. */
  open: boolean;
  /** Statements that changed something in it. */
  changes: number;
  /** The server does not commit by itself (`SET autocommit = 0`). */
  autocommitOff: boolean;
  /** A commit or rollback on its way. */
  ending: RequestId | null;
}

const IDLE: TransactionState = { manual: false, open: false, changes: 0, autocommitOff: false, ending: null };

/** What waits for the user to commit or roll back first. */
export type TransactionQuestion =
  | { kind: "disconnect"; conn: ConnId; then: () => void }
  | { kind: "auto"; conn: ConnId }
  | { kind: "quit"; conns: ConnId[]; then: () => void };

interface TransactionsStore {
  states: Record<ConnId, TransactionState>;
  question: TransactionQuestion | null;
  setManual: (conn: ConnId, manual: boolean) => void;
  /** Commits or rolls back; resolves when the server answered. */
  end: (conn: ConnId, commit: boolean) => Promise<boolean>;
  handle: (event: WorkerEvent) => void;
}

/** Answers of commits and rollbacks the stores wait for. */
const waiting = new Map<RequestId, (ok: boolean) => void>();

const sessionOf = (conn: ConnId) => connectionOf(useConnections.getState().list, conn)?.session.name ?? "";

/** The rows in the Data tabs of `conn` are loaded again, after a rollback
 *  undid what they show. Tabs with unsaved edits keep them. */
function reloadData(conn: ConnId) {
  const data = useData.getState();
  for (const [tab, view] of Object.entries(data.views)) {
    if (view.conn === conn && view.owner === null && view.edits.changes === 0) data.reload(tab);
    // "Saved" would no longer be true.
    if (view.conn === conn && view.saved !== null) {
      useData.setState((s) => (s.views[tab] ? { views: { ...s.views, [tab]: { ...s.views[tab], saved: null } } } : s));
    }
  }
}

export const useTransactions = create<TransactionsStore>((set, get) => {
  const patch = (conn: ConnId, change: Partial<TransactionState>) =>
    set((s) => ({ states: { ...s.states, [conn]: { ...(s.states[conn] ?? IDLE), ...change } } }));

  return {
    states: {},
    question: null,

    setManual(conn, manual) {
      const state = get().states[conn] ?? IDLE;
      // Switching back keeps nothing waiting: the user decides first.
      if (!manual && state.open && state.changes > 0) {
        set({ question: { kind: "auto", conn } });
        return;
      }
      patch(conn, { manual });
      sendToWorker({ type: "setManualCommit", conn, manual }).catch(showError);
    },

    end(conn, commit) {
      const request = requestId();
      patch(conn, { ending: request });
      return new Promise((resolve) => {
        waiting.set(request, resolve);
        sendToWorker({ type: "endTransaction", conn, request, commit }).catch((error) => {
          waiting.delete(request);
          patch(conn, { ending: null });
          showError(error);
          resolve(false);
        });
      });
    },

    handle(event) {
      switch (event.type) {
        case "transaction":
          patch(event.conn, { open: event.open, changes: event.changes });
          return;
        case "autocommit":
          patch(event.conn, { autocommitOff: !event.on });
          return;
        case "transactionEnded": {
          if (get().states[event.conn]?.ending === event.request) patch(event.conn, { ending: null });
          const session = sessionOf(event.conn);
          const result = event.result;
          const ok = "Ok" in result;
          if ("Ok" in result) {
            // The state follows from the worker too, but what waits for
            // the answer must find the transaction closed already.
            patch(event.conn, { open: false, changes: 0 });
            useApp.getState().setNotice({
              key: event.commit ? "transaction.committed" : "transaction.rolled_back",
              args: { session },
              ok: true,
            });
            if (!event.commit) reloadData(event.conn);
          } else {
            useApp.getState().setNotice({ key: "transaction.end_failed", args: { session, error: result.Err } });
          }
          waiting.get(event.request)?.(ok);
          waiting.delete(event.request);
          return;
        }
        case "transactionClosed":
          useApp.getState().setNotice({
            key: event.committed ? "transaction.closed_committed" : "transaction.closed_rolled_back",
            args: { session: sessionOf(event.conn) },
            ok: event.committed,
            // Nobody asked for it, so it must not go unseen.
            keep: true,
          });
          if (!event.committed) reloadData(event.conn);
          return;
        case "transactionLost":
          useApp.getState().setNotice({ key: "transaction.lost", args: { session: sessionOf(event.conn) } });
          reloadData(event.conn);
          return;
        default:
          return;
      }
    },
  };
});

// A connection that opens starts as its session says, as in the worker.
// The list is watched rather than the connected event: a local file can
// connect before the connection is in the list.
useConnections.subscribe((now, before) => {
  const known = new Set(before.list.map((c) => c.id));
  for (const connection of now.list) {
    if (known.has(connection.id)) continue;
    const manual = !!connection.session.manual_commit && !connection.session.read_only;
    useTransactions.setState((s) => ({ states: { ...s.states, [connection.id]: { ...IDLE, manual } } }));
  }
});

/** The transaction of `conn`, idle for an unknown connection. */
export function transactionOf(states: Record<ConnId, TransactionState>, conn: ConnId | undefined): TransactionState {
  return (conn !== undefined && states[conn]) || IDLE;
}

/** A transaction with changes waits on `conn`. */
export function hasPendingChanges(conn: ConnId): boolean {
  const state = useTransactions.getState().states[conn];
  return !!state?.open && state.changes > 0;
}

/** Forgets a closed connection. */
export function forgetTransaction(conn: ConnId) {
  useTransactions.setState((s) => {
    const states = { ...s.states };
    delete states[conn];
    return { states };
  });
}
