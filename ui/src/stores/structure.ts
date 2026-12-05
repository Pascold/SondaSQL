// The Structure tab of every open object: columns, indexes, foreign keys
// and the CREATE statement. The lists are kept results on the Rust side.
import { create } from "zustand";

import { releaseLists, resultsApi, type StructureInfo } from "@/lib/results";
import { externalRequests, requestId, type ConnId, type ObjectKind, type RequestId, type WorkerEvent } from "@/lib/worker";

import { useData } from "./data";

/** Parts of the Structure tab; routines only have their statement. */
export type StructurePart = "columns" | "indexes" | "foreignKeys" | "create";

export function partsOf(kind: ObjectKind): StructurePart[] {
  if (kind === "table") return ["columns", "indexes", "foreignKeys", "create"];
  if (kind === "view") return ["columns", "create"];
  return ["create"];
}

export interface StructureState {
  conn: ConnId;
  database: string;
  name: string;
  kind: ObjectKind;
  loading: RequestId | null;
  info: StructureInfo | null;
  error: string | null;
  part: StructurePart;
}

interface StructureStore {
  views: Record<string, StructureState>;
  /** Creates the view of tab `tab` and loads the structure. */
  open: (tab: string, conn: ConnId, database: string, name: string, kind: ObjectKind) => void;
  reload: (tab: string) => void;
  setPart: (tab: string, part: StructurePart) => void;
  close: (tab: string) => void;
  handle: (event: WorkerEvent) => void;
}

export const useStructure = create<StructureStore>((set, get) => {
  const patch = (tab: string, change: Partial<StructureState>) =>
    set((s) => (s.views[tab] ? { views: { ...s.views, [tab]: { ...s.views[tab], ...change } } } : s));

  const load = (tab: string) => {
    const view = get().views[tab];
    if (!view) return;
    const request = requestId();
    patch(tab, { loading: request });
    resultsApi
      .loadStructure(view.conn, request, view.database, view.name, view.kind)
      .catch((error) => patch(tab, { loading: null, error: String(error) }));
  };

  return {
    views: {},

    open(tab, conn, database, name, kind) {
      if (get().views[tab]) return;
      const part: StructurePart = kind === "table" || kind === "view" ? "columns" : "create";
      set((s) => ({
        views: { ...s.views, [tab]: { conn, database, name, kind, loading: null, info: null, error: null, part } },
      }));
      load(tab);
    },

    reload: load,
    setPart: (tab, part) => patch(tab, { part }),

    close(tab) {
      const view = get().views[tab];
      if (!view) return;
      if (view.info) releaseLists(view.info);
      set((s) => {
        const views = { ...s.views };
        delete views[tab];
        return { views };
      });
    },

    handle(event) {
      if (event.type !== "structure") return;
      const entry = Object.entries(get().views).find(([, v]) => v.loading === event.request);
      if (!entry) {
        // Read for something else (a ready query), which lets the lists go.
        if (externalRequests.has(event.request)) return;
        // Neither this tab nor a Data tab waits for it: its lists go.
        const dataWaits = Object.values(useData.getState().views).some(
          (v) => v.key.state === "loading" && v.key.request === event.request,
        );
        if (!dataWaits && "Ok" in event.result) releaseLists(event.result.Ok);
        return;
      }
      const [tab, view] = entry;
      if ("Err" in event.result) {
        patch(tab, { loading: null, error: event.result.Err });
        return;
      }
      if (view.info) releaseLists(view.info);
      patch(tab, { loading: null, error: null, info: event.result.Ok });
    },
  };
});
