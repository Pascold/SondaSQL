// Open connections and their object tree: server → databases → tables,
// views and routines, loaded when a node is opened. Answers come as worker
// events; an answer to an outdated request is ignored.
import { create } from "zustand";

import { sessionsApi, type Session } from "@/lib/sessions";
import {
  requestId,
  sendToWorker,
  type ConnId,
  type DbObject,
  type RequestId,
  type ServerInfo,
  type TlsMode,
  type WorkerEvent,
} from "@/lib/worker";

import { showError, useApp } from "./app";

export type Loadable<T> =
  | { state: "idle" }
  | { state: "loading"; request: RequestId }
  | { state: "loaded"; value: T }
  | { state: "failed"; error: string };

export interface DatabaseNode {
  name: string;
  objects: Loadable<DbObject[]>;
}

export interface Connection {
  id: ConnId;
  session: Session;
  address: string;
  tls: TlsMode;
  info: ServerInfo;
  databases: Loadable<DatabaseNode[]>;
}

/** A node of the tree. */
export type Node =
  | { kind: "server"; conn: ConnId }
  | { kind: "database"; conn: ConnId; database: string }
  | { kind: "object"; conn: ConnId; database: string; object: DbObject };

/** A stable key of a node, for expansion and tabs. */
export function nodeKey(node: Node): string {
  switch (node.kind) {
    case "server":
      return `${node.conn}`;
    case "database":
      return `${node.conn}/${node.database}`;
    case "object":
      return `${node.conn}/${node.database}/${node.object.kind}/${node.object.name}`;
  }
}

interface Pending {
  id: ConnId;
  description: Omit<Connection, "info" | "databases" | "id">;
}

interface ConnectionsStore {
  list: Connection[];
  connecting: Pending | null;
  /** Why the last connect failed, for the session manager. */
  connectError: string | null;
  selected: Node | null;
  expanded: Set<string>;
  connect: (session: Session, password: string, sshSecret: string) => Promise<void>;
  disconnect: (conn: ConnId) => void;
  select: (node: Node | null) => void;
  toggle: (node: Node, open?: boolean) => void;
  loadDatabases: (conn: ConnId) => void;
  loadObjects: (conn: ConnId, database: string) => void;
  /** F5: reloads the children of `node` (its database for an object). */
  refresh: (node: Node) => void;
  handle: (event: WorkerEvent) => void;
}

let nextConn = 1;

export const useConnections = create<ConnectionsStore>((set, get) => {
  const update = (conn: ConnId, change: (c: Connection) => Connection) =>
    set((s) => ({ list: s.list.map((c) => (c.id === conn ? change(c) : c)) }));

  const updateDatabase = (conn: ConnId, database: string, change: (d: DatabaseNode) => DatabaseNode) =>
    update(conn, (c) =>
      c.databases.state === "loaded"
        ? {
            ...c,
            databases: {
              state: "loaded",
              value: c.databases.value.map((d) => (d.name === database ? change(d) : d)),
            },
          }
        : c,
    );

  return {
    list: [],
    connecting: null,
    connectError: null,
    selected: null,
    expanded: new Set(),

    async connect(session, password, sshSecret) {
      if (get().connecting) return;
      const id = nextConn++;
      set({ connectError: null });
      try {
        const description = await sessionsApi.connect(id, session.id, password, sshSecret);
        set({ connecting: { id, description } });
      } catch (error) {
        set({ connectError: String(error) });
      }
    },

    disconnect(conn) {
      set((s) => {
        const list = s.list.filter((c) => c.id !== conn);
        const selected =
          s.selected?.conn === conn ? (list[0] ? { kind: "server" as const, conn: list[0].id } : null) : s.selected;
        return { list, selected };
      });
      sendToWorker({ type: "disconnect", conn }).catch(showError);
    },

    select(node) {
      set({ selected: node });
    },

    toggle(node, open) {
      const key = nodeKey(node);
      const expanded = new Set(get().expanded);
      const willOpen = open ?? !expanded.has(key);
      if (willOpen) expanded.add(key);
      else expanded.delete(key);
      set({ expanded });
      if (!willOpen) return;
      // Children are loaded the first time a node is opened.
      const connection = get().list.find((c) => c.id === node.conn);
      if (!connection) return;
      if (node.kind === "server" && connection.databases.state === "idle") {
        get().loadDatabases(node.conn);
      } else if (node.kind === "database" && connection.databases.state === "loaded") {
        const db = connection.databases.value.find((d) => d.name === node.database);
        if (db?.objects.state === "idle") get().loadObjects(node.conn, node.database);
      }
    },

    loadDatabases(conn) {
      const request = requestId();
      update(conn, (c) => ({ ...c, databases: { state: "loading", request } }));
      sendToWorker({ type: "listDatabases", conn, request }).catch(showError);
    },

    loadObjects(conn, database) {
      const request = requestId();
      updateDatabase(conn, database, (d) => ({ ...d, objects: { state: "loading", request } }));
      sendToWorker({ type: "listObjects", conn, request, database }).catch(showError);
    },

    refresh(node) {
      if (node.kind === "server") get().loadDatabases(node.conn);
      else get().loadObjects(node.conn, node.database);
    },

    handle(event) {
      switch (event.type) {
        case "connected": {
          const pending = get().connecting;
          if (pending?.id !== event.conn) return;
          if ("Err" in event.result) {
            set({ connecting: null, connectError: event.result.Err });
            sendToWorker({ type: "disconnect", conn: event.conn }).catch(() => {});
            if (!useApp.getState().sessionManagerOpen) {
              useApp.getState().setNotice({ key: "sessions.test_failed", args: { error: event.result.Err } });
            }
            return;
          }
          const connection: Connection = {
            id: event.conn,
            ...pending.description,
            info: event.result.Ok,
            databases: { state: "idle" },
          };
          const server: Node = { kind: "server", conn: event.conn };
          set((s) => ({ list: [...s.list, connection], connecting: null, selected: server }));
          useApp.getState().setNotice(null);
          useApp.getState().setSessionManagerOpen(false);
          get().toggle(server, true);
          return;
        }
        case "databases": {
          update(event.conn, (c) => {
            if (c.databases.state !== "loading" || c.databases.request !== event.request) return c;
            if ("Err" in event.result) return { ...c, databases: { state: "failed", error: event.result.Err } };
            const value = event.result.Ok.map((name) => ({ name, objects: { state: "idle" } as const }));
            return { ...c, databases: { state: "loaded", value } };
          });
          return;
        }
        case "objects": {
          updateDatabase(event.conn, event.database, (d) => {
            if (d.objects.state !== "loading" || d.objects.request !== event.request) return d;
            if ("Err" in event.result) return { ...d, objects: { state: "failed", error: event.result.Err } };
            return { ...d, objects: { state: "loaded", value: event.result.Ok } };
          });
          return;
        }
        case "passwordStored": {
          if ("Err" in event.result) {
            useApp.getState().setNotice({ key: "status.password_store_failed", args: { error: event.result.Err } });
          }
          return;
        }
        default:
          return;
      }
    },
  };
});

/** The connection a node belongs to. */
export function connectionOf(list: Connection[], conn: ConnId | undefined): Connection | undefined {
  return list.find((c) => c.id === conn);
}
