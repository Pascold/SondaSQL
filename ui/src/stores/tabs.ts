// Tabs of the main area. A click in the tree opens a preview tab that the
// next click replaces; a double click (or working in it) keeps it.
import { create } from "zustand";

import type { ConnId, ObjectKind } from "@/lib/worker";

import { nodeKey, type Node } from "./connections";
import { useData } from "./data";
import { useQueries, type EditorFile } from "./query";
import { useDesigner } from "./designer";
import { useDiagrams } from "./diagram";
import { useObjectEditor } from "./objectEditor";
import { useStructure } from "./structure";

/** What an object tab shows. */
export type ObjectView = "data" | "structure" | "info";

export type Tab =
  | { id: string; kind: "welcome"; preview: false }
  /** Server or database details. */
  | { id: string; kind: "info"; node: Node; preview: boolean }
  /** A table, view or routine. */
  | { id: string; kind: "object"; node: Extract<Node, { kind: "object" }>; view: ObjectView; preview: boolean }
  /** A query editor; `number` names it ("Query 2"). */
  | { id: string; kind: "query"; conn: ConnId; number: number; preview: false }
  /** The connections of a server and their statements. */
  | { id: string; kind: "processes"; conn: ConnId; preview: false }
  /** The variables and status counters of a server. */
  | { id: string; kind: "variables"; conn: ConnId; preview: false }
  /** The table designer for a new table. */
  | { id: string; kind: "newTable"; conn: ConnId; database: string; preview: false }
  /** The editor for a new view, routine or trigger (on `table`). */
  | { id: string; kind: "newObject"; conn: ConnId; database: string; objectKind: ObjectKind; table: string; preview: false }
  /** Finding text in the tables of a database. */
  | { id: string; kind: "search"; conn: ConnId; database: string; preview: false }
  /** The tables of a database and their relations. */
  | { id: string; kind: "diagram"; conn: ConnId; database: string; preview: false }
  /** Accounts of a server and their privileges. */
  | { id: string; kind: "users"; conn: ConnId; preview: false };

/** The connection a tab belongs to. */
export function tabConn(tab: Tab): ConnId | null {
  switch (tab.kind) {
    case "welcome":
      return null;
    case "query":
    case "processes":
    case "variables":
    case "newTable":
    case "newObject":
    case "search":
    case "diagram":
    case "users":
      return tab.conn;
    default:
      return tab.node.conn;
  }
}

interface TabsStore {
  tabs: Tab[];
  active: string | null;
  activate: (id: string) => void;
  /** Opens the tab of a tree node; `keep` pins it. */
  openNode: (node: Node, keep?: boolean) => void;
  close: (id: string) => void;
  /** Closes every tab of a connection. */
  closeConnection: (conn: ConnId) => void;
  setView: (id: string, view: ObjectView) => void;
  /** Opens a new query editor for `conn`, running in `database`. */
  openQuery: (conn: ConnId, database: string | null, text?: string, options?: QueryOptions) => string;
  /** Shows the process list of `conn`, opening it once. */
  openProcesses: (conn: ConnId) => void;
  /** Shows the variables and status of `conn`, opening them once. */
  openVariables: (conn: ConnId) => void;
  /** Opens the designer for a new table in `database`. */
  openNewTable: (conn: ConnId, database: string) => void;
  /** Opens the editor for a new view, routine or trigger. */
  openNewObject: (conn: ConnId, database: string, kind: ObjectKind, table?: string) => void;
  /** Shows the search of `database`, opening it once. */
  openSearch: (conn: ConnId, database: string) => void;
  /** Shows the relation diagram of `database`, opening it once; with
   *  `focus` only the relations of that table. */
  openDiagram: (conn: ConnId, database: string, focus?: string | null) => void;
  /** Shows the accounts of `conn`, opening them once. */
  openUsers: (conn: ConnId) => void;
  keep: (id: string) => void;
}

/** A file shown by a new query editor, and whether it becomes active. */
export interface QueryOptions {
  file?: EditorFile | null;
  savedText?: string | null;
  /** Default true. */
  activate?: boolean;
}

function tabFor(node: Node, preview: boolean): Tab {
  const id = `node:${nodeKey(node)}`;
  if (node.kind === "object") {
    // Tables and views open on their rows.
    const hasRows = node.object.kind === "table" || node.object.kind === "view";
    return { id, kind: "object", node, view: hasRows ? "data" : "structure", preview };
  }
  return { id, kind: "info", node, preview };
}

let nextQuery = 0;

export const useTabs = create<TabsStore>((set, get) => ({

  tabs: [{ id: "welcome", kind: "welcome", preview: false }],
  active: "welcome",

  activate: (id) => set({ active: id }),

  openNode(node, keep = false) {
    const fresh = tabFor(node, !keep);
    const { tabs } = get();
    const existing = tabs.find((t) => t.id === fresh.id);
    if (existing) {
      set({
        active: existing.id,
        tabs: keep ? tabs.map((t) => (t.id === existing.id ? { ...t, preview: false } : t)) : tabs,
      });
      return;
    }
    const preview = tabs.findIndex((t) => t.preview);
    const next = [...tabs];
    if (preview >= 0) {
      useData.getState().close(next[preview].id);
      useStructure.getState().close(next[preview].id);
      useDesigner.getState().close(next[preview].id);
      useObjectEditor.getState().close(next[preview].id);

      next[preview] = fresh;
    } else {
      next.push(fresh);
    }
    set({ tabs: next, active: fresh.id });
  },

  close(id) {
    const { tabs, active } = get();
    const index = tabs.findIndex((t) => t.id === id);
    if (index < 0) return;
    const rest = tabs.filter((t) => t.id !== id);
    useData.getState().close(id);
    useQueries.getState().close(id);
    useStructure.getState().close(id);
    useDesigner.getState().close(id);
    useObjectEditor.getState().close(id);
    useDiagrams.getState().close(id);

    set({
      tabs: rest,
      active: active === id ? (rest[Math.min(index, rest.length - 1)]?.id ?? null) : active,
    });
  },

  closeConnection(conn) {
    for (const tab of get().tabs) {
      if (tabConn(tab) === conn) get().close(tab.id);
    }
  },

  setView: (id, view) =>
    set((s) => ({
      tabs: s.tabs.map((t) => (t.id === id && t.kind === "object" ? { ...t, view, preview: false } : t)),
    })),

  openQuery(conn, database, text = "", options = {}) {
    nextQuery += 1;
    const id = `query:${nextQuery}`;
    const number = get().tabs.filter((t) => t.kind === "query").length + 1;
    useQueries.getState().create(id, conn, database, text, options.file ?? null, options.savedText ?? null);
    set((s) => ({
      tabs: [...s.tabs, { id, kind: "query", conn, number, preview: false }],
      active: options.activate === false ? s.active : id,
    }));
    return id;
  },

  openProcesses(conn) {
    const id = `processes:${conn}`;
    if (!get().tabs.some((t) => t.id === id)) {
      set((s) => ({ tabs: [...s.tabs, { id, kind: "processes", conn, preview: false }] }));
    }
    set({ active: id });
  },

  openNewTable(conn, database) {
    nextQuery += 1;
    const id = `newtable:${nextQuery}`;
    set((s) => ({ tabs: [...s.tabs, { id, kind: "newTable", conn, database, preview: false }], active: id }));
  },

  openNewObject(conn, database, objectKind, table = "") {
    nextQuery += 1;
    const id = `newobject:${nextQuery}`;
    set((s) => ({
      tabs: [...s.tabs, { id, kind: "newObject", conn, database, objectKind, table, preview: false }],
      active: id,
    }));
  },

  openSearch(conn, database) {
    const id = `search:${conn}:${database}`;
    if (!get().tabs.some((t) => t.id === id)) {
      set((s) => ({ tabs: [...s.tabs, { id, kind: "search", conn, database, preview: false }] }));
    }
    set({ active: id });
  },

  openDiagram(conn, database, focus) {
    const id = `diagram:${conn}:${database}`;
    useDiagrams.getState().open(id, conn, database, focus);
    if (!get().tabs.some((t) => t.id === id)) {
      set((s) => ({ tabs: [...s.tabs, { id, kind: "diagram", conn, database, preview: false }] }));
    }
    set({ active: id });
  },

  openUsers(conn) {
    const id = `users:${conn}`;
    if (!get().tabs.some((t) => t.id === id)) {
      set((s) => ({ tabs: [...s.tabs, { id, kind: "users", conn, preview: false }] }));
    }
    set({ active: id });
  },

  openVariables(conn) {
    const id = `variables:${conn}`;
    if (!get().tabs.some((t) => t.id === id)) {
      set((s) => ({ tabs: [...s.tabs, { id, kind: "variables", conn, preview: false }] }));
    }
    set({ active: id });
  },

  keep: (id) => set((s) => ({ tabs: s.tabs.map((t) => (t.id === id ? { ...t, preview: false } : t)) as Tab[] })),
}));
