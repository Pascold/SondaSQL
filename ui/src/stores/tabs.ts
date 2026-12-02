// Tabs of the main area. A click in the tree opens a preview tab that the
// next click replaces; a double click (or working in it) keeps it.
import { create } from "zustand";

import type { ConnId } from "@/lib/worker";

import { nodeKey, type Node } from "./connections";
import { useData } from "./data";

/** What an object tab shows. */
export type ObjectView = "data" | "structure" | "info";

export type Tab =
  | { id: string; kind: "welcome"; preview: false }
  /** Server or database details. */
  | { id: string; kind: "info"; node: Node; preview: boolean }
  /** A table, view or routine. */
  | { id: string; kind: "object"; node: Extract<Node, { kind: "object" }>; view: ObjectView; preview: boolean };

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
  keep: (id: string) => void;
}

function tabFor(node: Node, preview: boolean): Tab {
  const id = `node:${nodeKey(node)}`;
  if (node.kind === "object") {
    // Tables and views open on their rows.
    const hasRows = node.object.kind === "table" || node.object.kind === "view";
    return { id, kind: "object", node, view: hasRows ? "data" : "info", preview };
  }
  return { id, kind: "info", node, preview };
}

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

    set({
      tabs: rest,
      active: active === id ? (rest[Math.min(index, rest.length - 1)]?.id ?? null) : active,
    });
  },

  closeConnection(conn) {
    for (const tab of get().tabs) {
      if ((tab.kind === "info" || tab.kind === "object") && tab.node.conn === conn) get().close(tab.id);
    }
  },

  setView: (id, view) =>
    set((s) => ({
      tabs: s.tabs.map((t) => (t.id === id && t.kind === "object" ? { ...t, view, preview: false } : t)),
    })),

  keep: (id) => set((s) => ({ tabs: s.tabs.map((t) => (t.id === id ? { ...t, preview: false } : t)) as Tab[] })),
}));
