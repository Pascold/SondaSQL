// The table designer of every Structure tab of a table, and of the tabs
// that make a new table: the table as loaded, the draft, and saving.
import { create } from "zustand";

import { designApi, newTable, plain, sameDesign, withUids, type DesignPlan, type TableDesign } from "@/lib/design";
import { execute } from "@/lib/tools";
import type { ConnId } from "@/lib/worker";

import { connectionOf, useConnections } from "./connections";
import { loadStructure } from "./tools";

export type DesignerSection = "columns" | "indexes" | "foreignKeys" | "options" | "sql";

export interface DesignerState {
  conn: ConnId;
  database: string;
  /** `null` for a new table. */
  table: string | null;
  loading: boolean;
  /** The server's CREATE statement, for the SQL section. */
  createStatement: string;
  /** The table as loaded; `null` for a new table. */
  original: TableDesign | null;
  draft: TableDesign | null;
  /** The designer cannot read this table (another database type). */
  unsupported: boolean;
  error: string | null;
  section: DesignerSection;
  /** What saving would run now, and what keeps it from saving. */
  plan: DesignPlan | null;
  saving: boolean;
  /** The statements shown before they run. */
  confirming: string[] | null;
  saveError: string | null;
}

interface DesignerStore {
  views: Record<string, DesignerState>;
  open: (tab: string, conn: ConnId, database: string, table: string | null) => void;
  reload: (tab: string) => void;
  close: (tab: string) => void;
  setSection: (tab: string, section: DesignerSection) => void;
  /** Changes the draft. */
  edit: (tab: string, change: (draft: TableDesign) => TableDesign) => void;
  discard: (tab: string) => void;
  /** Shows the statements of the changes, or what keeps them from saving. */
  askSave: (tab: string) => void;
  cancelSave: (tab: string) => void;
  /** Runs the shown statements; returns the table's name once saved. */
  save: (tab: string) => Promise<string | null>;
}

const driverOf = (conn: ConnId) => connectionOf(useConnections.getState().list, conn)?.session.driver;

export const isDirty = (view: DesignerState | undefined) =>
  !!view?.draft && (view.original === null || !sameDesign(view.original, view.draft));

export const useDesigner = create<DesignerStore>((set, get) => {
  const patch = (tab: string, change: Partial<DesignerState>) =>
    set((s) => (s.views[tab] ? { views: { ...s.views, [tab]: { ...s.views[tab], ...change } } } : s));

  const planTimers: Record<string, ReturnType<typeof setTimeout>> = {};
  /** What saving would run, a moment after the last change. */
  const plan = (tab: string) => {
    clearTimeout(planTimers[tab]);
    planTimers[tab] = setTimeout(async () => {
      const view = get().views[tab];
      const driver = view && driverOf(view.conn);
      if (!view?.draft || !driver) return;
      try {
        const result = await designApi.statements(
          driver,
          view.database,
          view.original && plain(view.original),
          plain(view.draft),
        );
        if (get().views[tab]?.draft === view.draft) patch(tab, { plan: result });
      } catch (error) {
        patch(tab, { error: String(error) });
      }
    }, 250);
  };

  const load = async (tab: string) => {
    const view = get().views[tab];
    const driver = view && driverOf(view.conn);
    if (!view || !driver) return;
    if (view.table === null) {
      const draft = newTable();
      patch(tab, { loading: false, original: null, draft, section: "columns" });
      plan(tab);
      return;
    }
    patch(tab, { loading: true, error: null });
    try {
      const info = await loadStructure(view.conn, view.database, view.table, "table");
      const parsed = await designApi.parse(driver, info.structure.createStatement);
      if (!parsed) {
        patch(tab, { loading: false, unsupported: true, createStatement: info.structure.createStatement });
        return;
      }
      // A rebuild of the table makes its triggers again.
      const original = withUids({ ...parsed, triggers: info.structure.triggers ?? [] });
      patch(tab, {
        loading: false,
        createStatement: info.structure.createStatement,
        original,
        draft: structuredClone(original),
        plan: null,
      });
    } catch (error) {
      patch(tab, { loading: false, error: String(error) });
    }
  };

  return {
    views: {},

    open(tab, conn, database, table) {
      const known = get().views[tab];
      if (known && known.conn === conn && known.database === database && known.table === table) return;
      set((s) => ({
        views: {
          ...s.views,
          [tab]: {
            conn,
            database,
            table,
            loading: true,
            createStatement: "",
            original: null,
            draft: null,
            unsupported: false,
            error: null,
            section: "columns",
            plan: null,
            saving: false,
            confirming: null,
            saveError: null,
          },
        },
      }));
      load(tab);
    },

    reload: (tab) => load(tab),

    close(tab) {
      clearTimeout(planTimers[tab]);
      set((s) => {
        const views = { ...s.views };
        delete views[tab];
        return { views };
      });
    },

    setSection: (tab, section) => patch(tab, { section }),

    edit(tab, change) {
      const view = get().views[tab];
      if (!view?.draft) return;
      patch(tab, { draft: change(view.draft), saveError: null });
      plan(tab);
    },

    discard(tab) {
      const view = get().views[tab];
      if (!view) return;
      if (view.table === null) {
        patch(tab, { draft: newTable(), plan: null, saveError: null });
        plan(tab);
      } else if (view.original) {
        patch(tab, { draft: structuredClone(view.original), plan: null, saveError: null });
      }
    },

    async askSave(tab) {
      const view = get().views[tab];
      const driver = view && driverOf(view.conn);
      if (!view?.draft || !driver) return;
      try {
        const result = await designApi.statements(
          driver,
          view.database,
          view.original && plain(view.original),
          plain(view.draft),
        );
        patch(tab, { plan: result, confirming: result.problems.length === 0 ? result.statements : null });
      } catch (error) {
        patch(tab, { saveError: String(error) });
      }
    },

    cancelSave: (tab) => patch(tab, { confirming: null }),

    async save(tab) {
      const view = get().views[tab];
      if (!view?.confirming || !view.draft) return null;
      patch(tab, { saving: true, saveError: null });
      try {
        const done = await execute(view.conn, null, view.confirming);
        if (done.error) {
          // Statements before the failed one stay done: read the table again.
          patch(tab, { saving: false, saveError: done.error, confirming: null });
          if (view.table !== null && done.done.length > 0) load(tab);
          return null;
        }
        const name = view.draft.name.trim();
        patch(tab, { saving: false, confirming: null, table: name });
        useConnections.getState().loadObjects(view.conn, view.database);
        await load(tab);
        return name;
      } catch (error) {
        patch(tab, { saving: false, saveError: String(error), confirming: null });
        return null;
      }
    },
  };
});

/** Renames a column in the indexes and foreign keys that use it. */
export function renameColumn(draft: TableDesign, from: string, to: string): TableDesign {
  if (!from || from === to) return draft;
  return {
    ...draft,
    indexes: draft.indexes.map((index) => ({
      ...index,
      columns: index.columns.map((c) => (c.name === from ? { ...c, name: to } : c)),
    })),
    foreignKeys: draft.foreignKeys.map((key) => ({
      ...key,
      columns: key.columns.map((c) => (c === from ? to : c)),
    })),
  };
}
