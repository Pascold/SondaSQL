// The editor of every Structure tab of a view, procedure, function or
// trigger, and of the tabs that make a new one: the object as loaded, the
// draft, and saving.
import { create } from "zustand";

import { adminApi, type ObjectDesign, type ObjectPlan } from "@/lib/admin";
import { execute } from "@/lib/tools";
import type { ConnId, DbObject, ObjectKind } from "@/lib/worker";

import { connectionOf, objectsOf, reloadObjects, useConnections } from "./connections";
import { loadStructure } from "./tools";

export type ObjectSection = "definition" | "columns" | "sql";

export interface ObjectEditorState {
  conn: ConnId;
  database: string;
  kind: ObjectKind;
  /** `null` for a new object. */
  name: string | null;
  loading: boolean;
  /** The server's CREATE statement; brings the object back if saving
   *  dropped it and then failed. */
  createStatement: string;
  original: ObjectDesign | null;
  draft: ObjectDesign | null;
  /** The editor cannot read this object: the old view shows it. */
  unsupported: boolean;
  error: string | null;
  section: ObjectSection;
  plan: ObjectPlan | null;
  saving: boolean;
  confirming: ObjectPlan | null;
  saveError: string | null;
  /** After a failed save, the old object was made again. */
  restored: boolean;
}

interface ObjectEditorStore {
  views: Record<string, ObjectEditorState>;
  /** `table` is the table of a new trigger. */
  open: (tab: string, conn: ConnId, database: string, kind: ObjectKind, name: string | null, table?: string) => void;
  close: (tab: string) => void;
  setSection: (tab: string, section: ObjectSection) => void;
  edit: (tab: string, change: (draft: ObjectDesign) => ObjectDesign) => void;
  discard: (tab: string) => void;
  askSave: (tab: string) => void;
  cancelSave: (tab: string) => void;
  /** Runs the shown statements; returns the object's name once saved. */
  save: (tab: string) => Promise<string | null>;
}

const driverOf = (conn: ConnId) => connectionOf(useConnections.getState().list, conn)?.session.driver;

export const sameObject = (a: ObjectDesign | null, b: ObjectDesign | null) => JSON.stringify(a) === JSON.stringify(b);

export const isObjectDirty = (view: ObjectEditorState | undefined) =>
  !!view?.draft && (view.original === null || !sameObject(view.original, view.draft));

/** The name a saved object has in the tree. Mostly the one in the
 *  editor; PostgreSQL names routines with the types of their arguments
 *  (`add(integer, integer)`), so the saved one is the routine of that name
 *  that was not there before, or else the one the tab showed. A trigger
 *  whose name several tables use has its table after it. */
export function savedName(
  typed: string,
  table: string,
  kind: ObjectKind,
  shown: string | null,
  before: DbObject[] | null,
  after: DbObject[] | null,
): string {
  const named = (after ?? []).filter((o) => o.kind === kind);
  if (named.some((o) => o.name === typed)) return typed;
  const onTable = `${typed} ON ${table}`;
  if (kind === "trigger" && named.some((o) => o.name === onTable)) return onTable;
  const overloads = named.map((o) => o.name).filter((n) => n.startsWith(`${typed}(`) && n.endsWith(")"));
  const old = new Set((before ?? []).filter((o) => o.kind === kind).map((o) => o.name));
  const fresh = overloads.filter((n) => !old.has(n));
  if (fresh.length === 1) return fresh[0];
  if (shown && overloads.includes(shown)) return shown;
  return overloads[0] ?? typed;
}

/** New objects keep their first draft, so Discard goes back to it. */
const firstDrafts: Record<string, ObjectDesign> = {};

export const useObjectEditor = create<ObjectEditorStore>((set, get) => {
  const patch = (tab: string, change: Partial<ObjectEditorState>) =>
    set((s) => (s.views[tab] ? { views: { ...s.views, [tab]: { ...s.views[tab], ...change } } } : s));

  const timers: Record<string, ReturnType<typeof setTimeout>> = {};
  const plan = (tab: string) => {
    clearTimeout(timers[tab]);
    timers[tab] = setTimeout(async () => {
      const view = get().views[tab];
      const driver = view && driverOf(view.conn);
      if (!view?.draft || !driver) return;
      try {
        const result = await adminApi.objectStatements(driver, view.database, view.original, view.draft);
        if (get().views[tab]?.draft === view.draft) patch(tab, { plan: result });
      } catch (error) {
        patch(tab, { error: String(error) });
      }
    }, 250);
  };

  const load = async (tab: string, table = "") => {
    const view = get().views[tab];
    const driver = view && driverOf(view.conn);
    if (!view || !driver) return;
    if (view.name === null) {
      const draft = await adminApi.newObject(driver, view.kind, table);
      firstDrafts[tab] = draft;
      patch(tab, { loading: false, original: null, draft });
      plan(tab);
      return;
    }
    patch(tab, { loading: true, error: null });
    try {
      const info = await loadStructure(view.conn, view.database, view.name, view.kind);
      const create = info.structure.createStatement;
      const parsed = await adminApi.objectDesign(driver, view.kind, create);
      if (!parsed) {
        patch(tab, { loading: false, unsupported: true, createStatement: create });
        return;
      }
      patch(tab, { loading: false, createStatement: create, original: parsed, draft: structuredClone(parsed), plan: null });
    } catch (error) {
      patch(tab, { loading: false, error: String(error) });
    }
  };

  return {
    views: {},

    open(tab, conn, database, kind, name, table = "") {
      const known = get().views[tab];
      if (known && known.conn === conn && known.database === database && known.kind === kind && known.name === name) return;
      set((s) => ({
        views: {
          ...s.views,
          [tab]: {
            conn,
            database,
            kind,
            name,
            loading: true,
            createStatement: "",
            original: null,
            draft: null,
            unsupported: false,
            error: null,
            section: "definition",
            plan: null,
            saving: false,
            confirming: null,
            saveError: null,
            restored: false,
          },
        },
      }));
      load(tab, table);
    },

    close(tab) {
      clearTimeout(timers[tab]);
      delete firstDrafts[tab];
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
      patch(tab, { draft: change(view.draft), saveError: null, restored: false });
      plan(tab);
    },

    discard(tab) {
      const view = get().views[tab];
      const back = view?.original ?? firstDrafts[tab];
      if (!view || !back) return;
      patch(tab, { draft: structuredClone(back), plan: null, saveError: null });
      if (!view.original) plan(tab);
    },

    async askSave(tab) {
      const view = get().views[tab];
      const driver = view && driverOf(view.conn);
      if (!view?.draft || !driver) return;
      try {
        const result = await adminApi.objectStatements(driver, view.database, view.original, view.draft);
        patch(tab, { plan: result, confirming: result.problems.length === 0 ? result : null });
      } catch (error) {
        patch(tab, { saveError: String(error) });
      }
    },

    cancelSave: (tab) => patch(tab, { confirming: null }),

    async save(tab) {
      const view = get().views[tab];
      if (!view?.confirming || !view.draft) return null;
      const { statements, dropsFirst, check, before, after } = view.confirming;
      const run = (list: string[]) => execute(view.conn, view.database, list);
      patch(tab, { saving: true, saveError: null, restored: false });
      try {
        if (before.length > 0) {
          const ready = await run(before);
          if (ready.error) throw ready.error;
        }
        if (check) {
          const prepared = check.prepare ? await run([check.prepare]) : null;
          if (!prepared?.error) {
            const made = await run([check.make]);
            if (check.prepare || !made.error) await run([check.clean]);
            if (made.error) throw made.error;
          }
        }
        const done = await run(statements);
        if (done.error) {
          let message = done.error;
          // The old object was dropped and the new one failed: it comes
          // back as it was.
          if (dropsFirst && done.done.length > 0 && view.createStatement) {
            const restored = await run([view.createStatement]);
            message = restored.error ? `${message}\n${restored.error}` : message;
            patch(tab, { saveError: message, restored: !restored.error, saving: false, confirming: null });
            return null;
          }
          patch(tab, { saving: false, saveError: message, confirming: null });
          return null;
        }
        const listed = objectsOf(view.conn, view.database);
        const reloaded = await reloadObjects(view.conn, view.database);
        const name = savedName(view.draft.name.trim(), view.draft.table.trim(), view.kind, view.name, listed, reloaded);
        patch(tab, { saving: false, confirming: null, name });
        await load(tab);
        return name;
      } catch (error) {
        patch(tab, { saving: false, saveError: String(error), confirming: null });
        return null;
      } finally {
        if (after.length > 0) await run(after).catch(() => {});
      }
    },
  };
});
