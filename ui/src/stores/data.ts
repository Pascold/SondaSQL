// The Data tab of every open table or view: page, sorting and filter. The
// rows stay on the Rust side; a page is a kept result.
import { create } from "zustand";

import { resultsApi, type PageInfo } from "@/lib/results";
import { requestId, sendToWorker, type ConnId, type RequestId, type SortOrder, type WorkerEvent } from "@/lib/worker";

import { useApp } from "./app";

export interface DataState {
  conn: ConnId;
  database: string;
  table: string;
  offset: number;
  order: SortOrder | null;
  /** The filter field as typed. */
  filterInput: string;
  /** The filter of the shown page. */
  filter: string;
  /** The request of the page being loaded. */
  loading: RequestId | null;
  page: PageInfo | null;
  error: string | null;
}

type Change = Partial<Pick<DataState, "offset" | "order" | "filter" | "filterInput">>;

interface DataStore {
  views: Record<string, DataState>;
  /** Creates the view of tab `tab` and loads its first page. */
  open: (tab: string, conn: ConnId, database: string, table: string) => void;
  setFilterInput: (tab: string, text: string) => void;
  applyFilter: (tab: string) => void;
  clearFilter: (tab: string) => void;
  first: (tab: string) => void;
  previous: (tab: string) => void;
  next: (tab: string) => void;
  /** Ascending, descending, then back to the server's order. */
  sort: (tab: string, column: string) => void;
  /** Loads the page again (F5). */
  reload: (tab: string) => void;
  /** The tab is closed: its rows are released. */
  close: (tab: string) => void;
  handle: (event: WorkerEvent) => void;
}

export const useData = create<DataStore>((set, get) => {
  const view = (tab: string) => get().views[tab];

  /** Applies `change` and loads the page it describes. */
  const load = (tab: string, change: Change = {}) => {
    const current = view(tab);
    if (!current) return;
    const next = { ...current, ...change };
    const request = requestId();
    set((s) => ({ views: { ...s.views, [tab]: { ...next, loading: request } } }));
    sendToWorker({
      type: "selectPage",
      conn: next.conn,
      request,
      query: {
        database: next.database,
        table: next.table,
        filter: next.filter || null,
        order: next.order,
        offset: next.offset,
        limit: useApp.getState().pageSize,
      },
    }).catch((error) => {
      set((s) => ({ views: { ...s.views, [tab]: { ...next, loading: null, error: String(error) } } }));
    });
  };

  return {
    views: {},

    open(tab, conn, database, table) {
      if (view(tab)) return;
      set((s) => ({
        views: {
          ...s.views,
          [tab]: {
            conn,
            database,
            table,
            offset: 0,
            order: null,
            filterInput: "",
            filter: "",
            loading: null,
            page: null,
            error: null,
          },
        },
      }));
      load(tab);
    },

    setFilterInput: (tab, filterInput) =>
      set((s) => (s.views[tab] ? { views: { ...s.views, [tab]: { ...s.views[tab], filterInput } } } : s)),

    applyFilter: (tab) => load(tab, { filter: view(tab)?.filterInput.trim() ?? "", offset: 0 }),
    clearFilter: (tab) => load(tab, { filter: "", filterInput: "", offset: 0 }),
    first: (tab) => load(tab, { offset: 0 }),
    previous: (tab) => load(tab, { offset: Math.max(0, (view(tab)?.offset ?? 0) - useApp.getState().pageSize) }),
    next: (tab) => {
      const current = view(tab);
      if (current?.page?.hasMore) load(tab, { offset: current.offset + useApp.getState().pageSize });
    },
    sort(tab, column) {
      const order = view(tab)?.order;
      let next: SortOrder | null;
      if (order?.column !== column) next = { column, descending: false };
      else if (!order.descending) next = { column, descending: true };
      else next = null;
      load(tab, { order: next, offset: 0 });
    },
    reload: (tab) => load(tab),

    close(tab) {
      const current = view(tab);
      if (!current) return;
      if (current.page) resultsApi.release(current.page.result.id);
      set((s) => {
        const views = { ...s.views };
        delete views[tab];
        return { views };
      });
    },

    handle(event) {
      if (event.type !== "page") return;
      const entry = Object.entries(get().views).find(([, v]) => v.loading === event.request);
      if (!entry) {
        // An answer nobody waits for any more: its rows are not needed.
        if ("Ok" in event.result) resultsApi.release(event.result.Ok.result.id);
        return;
      }
      const [tab, current] = entry;
      if ("Err" in event.result) {
        const error = event.result.Err;
        set((s) => ({ views: { ...s.views, [tab]: { ...current, loading: null, error } } }));
        return;
      }
      if (current.page) resultsApi.release(current.page.result.id);
      const page = event.result.Ok;
      set((s) => ({ views: { ...s.views, [tab]: { ...current, loading: null, error: null, page } } }));
    },
  };
});
