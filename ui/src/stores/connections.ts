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
import { driverInfo, useDrivers } from "./drivers";

export type Loadable<T> =
  | { state: "idle" }
  | { state: "loading"; request: RequestId }
  | { state: "loaded"; value: T }
  | { state: "failed"; error: string };

export interface DatabaseNode {
  /** The database, or the namespace of a schema. */
  name: string;
  objects: Loadable<DbObject[]>;
  /** A schema: the database it is in, and its own name. */
  parent?: string;
  label?: string;
  /** A database with schemas: whether they are loaded. */
  schemas?: Loadable<null>;
}

/** The databases of `names` the tree shows for `session`: those it lists
 *  (all when it lists none), without those its pattern hides. */
export function shownDatabases(session: Session, names: string[]): string[] {
  const listed = (session.databases ?? "")
    .split(";")
    .map((d) => d.trim().toLowerCase())
    .filter(Boolean);
  let hidden: RegExp | null = null;
  try {
    hidden = session.hide_databases?.trim() ? new RegExp(session.hide_databases.trim(), "i") : null;
  } catch {
    // A broken pattern hides nothing; the form says it is broken.
  }
  return names.filter((name) => (listed.length === 0 || listed.includes(name.toLowerCase())) && !hidden?.test(name));
}

/** The database of a connection whose type shows schemas. */
export function hasSchemas(connection: Connection | undefined): boolean {
  return !!driverInfo(useDrivers.getState().list, connection?.session.driver)?.schemas;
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
  /** `null` until the connect command has answered. */
  description: Omit<Connection, "info" | "databases" | "id"> | null;
}

/** A `connected` event that came before its connect command answered: a
 *  local file (SQLite) opens at once. It is handled once the answer is
 *  there. */
let early: Extract<WorkerEvent, { type: "connected" }> | null = null;

interface ConnectionsStore {
  list: Connection[];
  connecting: Pending | null;
  /** Why the last connect failed, for the session manager. */
  connectError: string | null;
  selected: Node | null;
  expanded: Set<string>;
  /** `user` replaces the session's, for one that asks for the login. */
  connect: (session: Session, password: string, sshSecret: string, user?: string | null) => Promise<void>;
  disconnect: (conn: ConnId) => void;
  select: (node: Node | null) => void;
  toggle: (node: Node, open?: boolean) => void;
  loadDatabases: (conn: ConnId) => void;
  loadObjects: (conn: ConnId, database: string) => void;
  loadSchemas: (conn: ConnId, database: string) => void;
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

    async connect(session, password, sshSecret, user = null) {
      if (get().connecting) return;
      const id = nextConn++;
      early = null;
      // Waiting from the start, so the answer of the worker can never come
      // before it and leave the connect waiting for good.
      set({ connectError: null, connecting: { id, description: null } });
      try {
        const description = await sessionsApi.connect(id, session.id, password, sshSecret, user);
        if (get().connecting?.id !== id) return;
        set({ connecting: { id, description } });
        const answer = early as Extract<WorkerEvent, { type: "connected" }> | null;
        if (answer && answer.conn === id) {
          early = null;
          get().handle(answer);
        }
      } catch (error) {
        set({ connecting: null, connectError: String(error) });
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
        if (db && hasSchemas(connection) && !db.parent) {
          if (!db.schemas || db.schemas.state === "idle") get().loadSchemas(node.conn, node.database);
        } else if (db?.objects.state === "idle") get().loadObjects(node.conn, node.database);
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

    loadSchemas(conn, database) {
      const request = requestId();
      updateDatabase(conn, database, (d) => ({ ...d, schemas: { state: "loading", request } }));
      sendToWorker({ type: "listSchemas", conn, request, database }).catch(showError);
    },

    refresh(node) {
      if (node.kind === "server") {
        get().loadDatabases(node.conn);
        return;
      }
      const connection = connectionOf(get().list, node.conn);
      const db =
        connection?.databases.state === "loaded"
          ? connection.databases.value.find((d) => d.name === node.database)
          : undefined;
      if (db && hasSchemas(connection) && !db.parent) get().loadSchemas(node.conn, node.database);
      else get().loadObjects(node.conn, node.database);
    },

    handle(event) {
      switch (event.type) {
        case "reconnected": {
          const session = connectionOf(get().list, event.conn)?.session.name ?? "";
          useApp.getState().setNotice({ key: "status.reconnected", args: { session }, ok: true });
          return;
        }
        case "connected": {
          const pending = get().connecting;
          if (pending?.id !== event.conn) return;
          if (!pending.description) {
            early = event;
            return;
          }
          const description = pending.description;
          sessionsApi.recordConnection(description.session.id, "Ok" in event.result).catch(() => {});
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
            ...description,
            info: event.result.Ok,
            databases: { state: "idle" },
          };
          const server: Node = { kind: "server", conn: event.conn };
          set((s) => ({ list: [...s.list, connection], connecting: null, selected: server }));
          // The session shows its database type before it connects next time.
          if (description.session.product !== event.result.Ok.product) {
            sessionsApi.rememberProduct(description.session.id, event.result.Ok.product).catch(() => {});
          }
          useApp.getState().setNotice(null);
          useApp.getState().setSessionManagerOpen(false);
          get().toggle(server, true);
          return;
        }
        case "databases": {
          update(event.conn, (c) => {
            if (c.databases.state !== "loading" || c.databases.request !== event.request) return c;
            if ("Err" in event.result) return { ...c, databases: { state: "failed", error: event.result.Err } };
            const value = shownDatabases(c.session, event.result.Ok).map((name) => ({ name, objects: { state: "idle" } as const }));
            return { ...c, databases: { state: "loaded", value } };
          });
          return;
        }
        case "schemas": {
          update(event.conn, (c) => {
            if (c.databases.state !== "loaded") return c;
            const db = c.databases.value.find((d) => d.name === event.database);
            if (!db || db.schemas?.state !== "loading" || db.schemas.request !== event.request) return c;
            if ("Err" in event.result) {
              const failed = { ...db, schemas: { state: "failed" as const, error: event.result.Err } };
              return { ...c, databases: { state: "loaded", value: c.databases.value.map((d) => (d === db ? failed : d)) } };
            }
            // The schemas follow their database in the list, as nodes of
            // their own named by their namespace.
            const old = new Map(
              c.databases.value.filter((d) => d.parent === event.database).map((d) => [d.name, d] as const),
            );
            const schemas: DatabaseNode[] = event.result.Ok.map((s) => ({
              name: s.namespace,
              label: s.name,
              parent: event.database,
              objects: old.get(s.namespace)?.objects.state === "loaded" ? old.get(s.namespace)!.objects : { state: "idle" },
            }));
            const value: DatabaseNode[] = [];
            for (const d of c.databases.value) {
              if (d.parent === event.database) continue;
              if (d.name === event.database) value.push({ ...d, schemas: { state: "loaded", value: null }}, ...schemas);
              else value.push(d);
            }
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

/** The objects of `database` as the tree has them; `null` until loaded. */
export function objectsOf(conn: ConnId, database: string): DbObject[] | null {
  const databases = connectionOf(useConnections.getState().list, conn)?.databases;
  const node = databases?.state === "loaded" ? databases.value.find((d) => d.name === database) : undefined;
  return node?.objects.state === "loaded" ? node.objects.value : null;
}

/** Loads the objects of `database` again and gives them once they are
 *  there; `null` when that fails or takes longer than `wait` ms. */
export function reloadObjects(conn: ConnId, database: string, wait = 10_000): Promise<DbObject[] | null> {
  return new Promise((resolve) => {
    let done = false;
    const finish = (objects: DbObject[] | null) => {
      if (done) return;
      done = true;
      unsubscribe();
      clearTimeout(timer);
      resolve(objects);
    };
    const check = () => {
      const databases = connectionOf(useConnections.getState().list, conn)?.databases;
      const node = databases?.state === "loaded" ? databases.value.find((d) => d.name === database) : undefined;
      if (!node || node.objects.state === "failed") finish(null);
      else if (node.objects.state === "loaded") finish(node.objects.value);
    };
    const unsubscribe = useConnections.subscribe(check);
    const timer = setTimeout(() => finish(null), wait);
    useConnections.getState().loadObjects(conn, database);
  });
}

/** The databases (or schemas) of a connection that can hold tables. */
export function tableDatabases(connection: Connection | undefined): { name: string; label: string }[] {
  if (connection?.databases.state !== "loaded") return [];
  // A database with schemas holds its tables in them.
  const withSchemas = hasSchemas(connection);
  return connection.databases.value
    .filter((d) => !withSchemas || d.parent)
    .map((d) => ({ name: d.name, label: d.parent ? `${d.parent} / ${d.label ?? d.name}` : d.name }));
}

/** The databases of a connection whose schemas are not read yet. */
export function unreadDatabases(connection: Connection | undefined): { name: string; idle: boolean; loading: boolean }[] {
  if (connection?.databases.state !== "loaded" || !hasSchemas(connection)) return [];
  return connection.databases.value
    .filter((d) => !d.parent && d.schemas?.state !== "loaded")
    .map((d) => ({
      name: d.name,
      idle: !d.schemas || d.schemas.state === "idle",
      loading: d.schemas?.state === "loading",
    }));
}
