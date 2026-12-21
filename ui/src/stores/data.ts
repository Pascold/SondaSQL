// The Data tab of every open table or view: page, sorting, filter and the
// unsaved changes. The rows and the changes stay on the Rust side; a page
// is a kept result.
import { create } from "zustand";

import {
  releaseLists,
  resultsApi,
  type CellEdit,
  type EditsSummary,
  type ForeignKeyInfo,
  type PageInfo,
  type PreviewError,
  type Selection,
} from "@/lib/results";
import {
  requestId,
  sendToWorker,
  type ConnId,
  type EditError,
  type RequestId,
  type SortOrder,
  type WorkerEvent,
} from "@/lib/worker";

import { showError, useApp } from "./app";
import { driverInfo, useDrivers } from "./drivers";

/** Whether and how rows can be edited. */
export type KeyState =
  | { state: "loading"; request: RequestId }
  /** Edits find their row by these columns. */
  | { state: "primary"; columns: string[] }
  /** No usable primary key: read-only. */
  | { state: "none" }
  /** A query result without these columns of the key: read-only. */
  | { state: "notInResult"; columns: string[] }
  /** Views are read-only. */
  | { state: "view" }
  /** The session is read-only. */
  | { state: "readOnly" }
  | { state: "failed"; error: string };

/** Why saving failed, for the message. */
export type SaveError =
  | { kind: "edit"; error: EditError }
  | { kind: "preview"; error: PreviewError }
  | { kind: "text"; text: string };

export interface DataState {
  /** The query tab whose result this is; `null` for a Data tab. */
  owner: string | null;
  conn: ConnId;
  database: string;
  table: string;
  driver: string;
  offset: number;
  order: SortOrder | null;
  /** The filter field as typed. */
  filterInput: string;
  /** The filter of the shown page. */
  filter: string;
  /** Filters typed under the column names, by column name. */
  columnFilters: Record<string, string>;
  /** Their condition, added to `filter`. */
  columnFilter: string;
  /** The request of the page being loaded. */
  loading: RequestId | null;
  page: PageInfo | null;
  error: string | null;
  key: KeyState;
  /** The request of the structure of the table, while it loads. */
  structureRequest: RequestId | null;
  /** Foreign keys of the table, and those of other tables that point at it. */
  foreignKeys: ForeignKeyInfo[];
  references: ForeignKeyInfo[];
  /** Unsaved changes of the shown page. */
  edits: EditsSummary;
  /** Grows with every change, so the grid fetches the rows again. */
  version: number;
  /** What the shown page was loaded with, to go back to when loading the
   *  next one is stopped. */
  shown: Change;
  /** The user stopped loading; the answer is on its way. */
  stopping: boolean;
  /** Loading was stopped before there was a page. */
  stopped: boolean;
  /** Statements waiting for confirmation. */
  preview: string[] | null;
  saving: RequestId | null;
  saveError: SaveError | null;
  /** Statements run by the last save, shown until the next change. */
  saved: number | null;
}

type Change = Partial<Pick<DataState, "offset" | "order" | "filter" | "filterInput" | "columnFilters" | "columnFilter">>;

/** The filter field and the filters of the columns together. */
export function wholeFilter(filter: string, columnFilter: string): string {
  if (filter && columnFilter) return `(${filter}) AND ${columnFilter}`;
  return filter || columnFilter;
}

interface DataStore {
  views: Record<string, DataState>;
  /** Creates the view of tab `tab`, loads its first page and, for a
   *  table, its primary key. */
  open: (tab: string, conn: ConnId, database: string, table: string, isView: boolean, driver: string, readOnly?: boolean) => void;
  /** Edits the result `page` of the query tab `owner` like a page of
   *  `table`: it is not loaded again, and its rows take what is saved. */
  adopt: (id: string, owner: string, conn: ConnId, database: string, table: string, driver: string, readOnly: boolean, page: PageInfo) => void;
  /** Closes the views of the results of query tab `owner`. */
  closeOwned: (owner: string) => void;
  setFilterInput: (tab: string, text: string) => void;
  /** Filters the rows by the filters typed under the column names. */
  setColumnFilters: (tab: string, filters: Record<string, string>) => void;
  applyFilter: (tab: string) => void;
  clearFilter: (tab: string) => void;
  /** Shows the rows that match `filter`, also in the filter field. */
  setFilter: (tab: string, filter: string) => void;
  first: (tab: string) => void;
  previous: (tab: string) => void;
  next: (tab: string) => void;
  /** Ascending, descending, then back to the server's order. */
  sort: (tab: string, column: string) => void;
  /** Loads the page again (F5). Not while there are changes. */
  reload: (tab: string) => void;
  /** Stops loading; false when nothing loads. The page before stays. */
  stop: (tab: string) => boolean;
  /** True if the tab has unsaved changes. */
  hasEdits: (tab: string) => boolean;
  editCell: (tab: string, row: number, column: number, edit: CellEdit) => void;
  /** Asks for a file and puts it in a cell. */
  loadCellFile: (tab: string, row: number, column: number) => Promise<void>;
  addRow: (tab: string) => void;
  toggleDelete: (tab: string, rows: number[]) => void;
  /** Pasted text from (row, columns[0]) on; one value with `fill` goes into all of it. */
  paste: (tab: string, row: number, columns: number[], text: string, fill: Selection | null) => void;
  /** Copies of the rows as new rows, without their key. */
  duplicate: (tab: string, rows: number[]) => void;
  discard: (tab: string) => void;
  /** Builds the statements and shows them. */
  showPreview: (tab: string) => void;
  closePreview: (tab: string) => void;
  /** Runs the previewed statements in one transaction. */
  save: (tab: string) => void;
  /** The tab is closed: its rows are released. */
  close: (tab: string) => void;
  handle: (event: WorkerEvent) => void;
}

/** Filters for Data tabs that are about to open (from a search). */
const pendingFilters = new Map<string, string>();

/** Shows `filter` in the Data tab `tab` when it opens, or now if it is open. */
export function filterDataTab(tab: string, filter: string) {
  if (useData.getState().views[tab]) useData.getState().setFilter(tab, filter);
  else pendingFilters.set(tab, filter);
}

const NO_EDITS = (page: PageInfo | null): EditsSummary => ({ rowCount: page?.result.rowCount ?? 0, changes: 0 });

export const useData = create<DataStore>((set, get) => {
  const view = (tab: string) => get().views[tab];
  const patch = (tab: string, change: Partial<DataState>) =>
    set((s) => (s.views[tab] ? { views: { ...s.views, [tab]: { ...s.views[tab], ...change } } } : s));

  /** Applies `change` and loads the page it describes. Paging, sorting and
   *  filtering wait until the changes are saved or discarded. */
  const load = (tab: string, change: Change = {}) => {
    const current = view(tab);
    // A query result has no pages.
    if (!current || current.edits.changes > 0 || current.owner !== null) return;
    const next = { ...current, ...change };
    const request = requestId();
    set((s) => ({ views: { ...s.views, [tab]: { ...next, loading: request, stopping: false, stopped: false, saved: null } } }));
    sendToWorker({
      type: "selectPage",
      conn: next.conn,
      request,
      query: {
        database: next.database,
        table: next.table,
        filter: wholeFilter(next.filter, next.columnFilter) || null,
        order: next.order,
        offset: next.offset,
        limit: useApp.getState().pageSize,
      },
    }).catch((error) => patch(tab, { loading: null, error: String(error) }));
  };

  /** Runs an edit command on the shown page and keeps its summary. */
  const edit = (tab: string, run: (id: number) => Promise<EditsSummary>) => {
    const current = view(tab);
    if (!current?.page || current.key.state !== "primary" || current.saving !== null) return;
    run(current.page.result.id).then(
      (edits) =>
        patch(tab, { edits, version: (view(tab)?.version ?? 0) + 1, saved: null, saveError: null }),
      showError,
    );
  };

  return {
    views: {},

    open(tab, conn, database, table, isView, driver, readOnly = false) {
      if (view(tab)) return;
      const filter = pendingFilters.get(tab) ?? "";
      pendingFilters.delete(tab);
      // The structure gives the key, and the foreign keys also to a
      // read-only session.
      const structureRequest = isView ? null : requestId();
      set((s) => ({
        views: {
          ...s.views,
          [tab]: {
            owner: null,
            conn,
            database,
            table,
            driver,
            offset: 0,
            order: null,
            filterInput: filter,
            filter,
            columnFilters: {},
            columnFilter: "",
            loading: null,
            page: null,
            error: null,
            key: readOnly
              ? { state: "readOnly" }
              : structureRequest === null
                ? { state: "view" }
                : { state: "loading", request: structureRequest },
            structureRequest,
            edits: NO_EDITS(null),
            foreignKeys: [],
            references: [],
            version: 0,
            shown: {},
            stopping: false,
            stopped: false,
            preview: null,
            saving: null,
            saveError: null,
            saved: null,
          },
        },
      }));
      load(tab);
      if (structureRequest !== null) {
        resultsApi
          .loadStructure(conn, structureRequest, database, table, "table")
          .catch((error) => {
            if (!readOnly) patch(tab, { key: { state: "failed", error: String(error) } });
          });
      }
    },

    adopt(id, owner, conn, database, table, driver, readOnly, page) {
      if (view(id)) return;
      const structureRequest = requestId();
      set((s) => ({
        views: {
          ...s.views,
          [id]: {
            owner,
            conn,
            database,
            table,
            driver,
            offset: 0,
            order: null,
            filterInput: "",
            filter: "",
            columnFilters: {},
            columnFilter: "",
            loading: null,
            page,
            error: null,
            key: readOnly ? { state: "readOnly" } : { state: "loading", request: structureRequest },
            structureRequest,
            edits: NO_EDITS(page),
            foreignKeys: [],
            references: [],
            version: 0,
            shown: {},
            stopping: false,
            stopped: false,
            preview: null,
            saving: null,
            saveError: null,
            saved: null,
          },
        },
      }));
      resultsApi
        .loadStructure(conn, structureRequest, database, table, "table")
        .catch((error) => {
          if (!readOnly) patch(id, { key: { state: "failed", error: String(error) } });
        });
    },

    closeOwned(owner) {
      for (const [id, v] of Object.entries(get().views)) if (v.owner === owner) get().close(id);
    },

    setFilterInput: (tab, filterInput) => patch(tab, { filterInput }),
    setColumnFilters(tab, filters) {
      const current = view(tab);
      if (!current) return;
      const kept = Object.fromEntries(Object.entries(filters).filter(([, text]) => text.trim() !== ""));
      resultsApi.columnFilters(current.driver, Object.entries(kept)).then(
        (columnFilter) => load(tab, { columnFilters: kept, columnFilter, offset: 0 }),
        showError,
      );
    },
    applyFilter: (tab) => load(tab, { filter: view(tab)?.filterInput.trim() ?? "", offset: 0 }),
    clearFilter: (tab) => load(tab, { filter: "", filterInput: "", offset: 0 }),
    setFilter: (tab, filter) => load(tab, { filter, filterInput: filter, offset: 0 }),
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
    stop(tab) {
      const current = view(tab);
      if (!current || current.loading === null) return false;
      if (!current.stopping) {
        patch(tab, { stopping: true });
        sendToWorker({ type: "cancel", conn: current.conn, request: current.loading }).catch(showError);
      }
      return true;
    },
    hasEdits: (tab) => (view(tab)?.edits.changes ?? 0) > 0,

    editCell: (tab, row, column, change) => edit(tab, (id) => resultsApi.editCell(id, row, column, change)),
    addRow: (tab) => edit(tab, (id) => resultsApi.addRow(id)),
    async loadCellFile(tab, row, column) {
      const current = view(tab);
      if (!current?.page || current.key.state !== "primary" || current.saving !== null) return;
      try {
        const edits = await resultsApi.cellLoadFile(current.page.result.id, row, column);
        patch(tab, { edits, version: (view(tab)?.version ?? 0) + 1, saved: null, saveError: null });
      } catch (error) {
        showError(error);
      }
    },
    toggleDelete: (tab, rows) => edit(tab, (id) => resultsApi.toggleDelete(id, rows)),
    paste: (tab, row, columns, text, fill) =>
      edit(tab, (id) => resultsApi.paste(id, row, columns, text, fill).then((pasted) => pasted.edits)),
    duplicate(tab, rows) {
      const current = view(tab);
      if (!current?.page || current.key.state !== "primary") return;
      // The key must not repeat: it keeps its default (AUTO_INCREMENT).
      const names = current.page.result.columns.map((c) => c.name);
      const key = current.key.columns;
      const skip = names.flatMap((name, i) => (key.includes(name) ? [i] : []));
      edit(tab, (id) => resultsApi.duplicate(id, rows, skip));
    },
    discard: (tab) => edit(tab, (id) => resultsApi.discard(id)),

    showPreview(tab) {
      const current = view(tab);
      if (!current?.page || current.key.state !== "primary") return;
      resultsApi
        .preview(current.page.result.id, current.database, current.table, current.driver, current.key.columns)
        .then(
          (preview) => patch(tab, { preview, saveError: null }),
          (error: PreviewError) => patch(tab, { saveError: { kind: "preview", error } }),
        );
    },
    closePreview: (tab) => {
      if (view(tab)?.saving === null) patch(tab, { preview: null });
    },

    save(tab) {
      const current = view(tab);
      if (!current?.preview || current.saving !== null) return;
      const request = requestId();
      patch(tab, { saving: request, saveError: null });
      // Statements of PostgreSQL name only the schema: they run in the
      // database of the table, wherever the connection was before.
      const schemas = driverInfo(useDrivers.getState().list, current.driver)?.schemas ?? false;
      if (!current.page || current.key.state !== "primary") return;
      resultsApi
        .save({
          id: current.page.result.id,
          conn: current.conn,
          request,
          runIn: schemas ? current.database : null,
          database: current.database,
          table: current.table,
          driver: current.driver,
          key: current.key.columns,
        })
        .catch((error) => patch(tab, { saving: null, preview: null, saveError: { kind: "text", text: String(error) } }));
    },

    close(tab) {
      const current = view(tab);
      if (!current) return;
      // Nobody waits for the page any more, and it keeps the connection busy.
      if (current.loading !== null) get().stop(tab);
      // The rows of a query result belong to its query tab.
      if (current.page && current.owner === null) resultsApi.release(current.page.result.id);
      set((s) => {
        const views = { ...s.views };
        delete views[tab];
        return { views };
      });
    },

    handle(event) {
      const views = Object.entries(get().views);
      switch (event.type) {
        case "page": {
          const entry = views.find(([, v]) => v.loading === event.request);
          if (!entry) {
            // An answer nobody waits for any more: its rows are not needed.
            if ("Ok" in event.result) resultsApi.release(event.result.Ok.result.id);
            return;
          }
          const [tab, current] = entry;
          if ("Err" in event.result) {
            if (!current.stopping) patch(tab, { loading: null, error: event.result.Err });
            else if (current.page) patch(tab, { ...current.shown, loading: null, stopping: false });
            else patch(tab, { loading: null, stopping: false, stopped: true });
            return;
          }
          if (current.page) resultsApi.release(current.page.result.id);
          const page = event.result.Ok;
          // A new page has no changes yet.
          // Not the text in the filter field: after a stop it stays, to be
          // corrected.
          const { offset, order, filter, columnFilters, columnFilter } = current;
          patch(tab, {
            loading: null,
            stopping: false,
            shown: { offset, order, filter, columnFilters, columnFilter },
            error: null,
            page,
            edits: NO_EDITS(page),
            version: current.version + 1,
          });
          return;
        }
        case "structure": {
          const entry = views.find(([, v]) => v.structureRequest === event.request);
          if (!entry) return;
          // Only the key is needed here.
          if ("Ok" in event.result) releaseLists(event.result.Ok);

          let key: KeyState =
            "Err" in event.result
              ? { state: "failed", error: event.result.Err }
              : event.result.Ok.primaryKey
                ? { state: "primary", columns: event.result.Ok.primaryKey }
                : { state: "none" };
          // A query result finds its rows by the key only if it has it.
          const shown = entry[1].owner !== null ? entry[1].page?.result.columns : undefined;
          if (key.state === "primary" && shown) {
            const names = new Set(shown.map((c) => c.name.toLowerCase()));
            const missing = key.columns.filter((c) => !names.has(c.toLowerCase()));
            if (missing.length > 0) key = { state: "notInResult", columns: missing };
          }
          const structure = "Ok" in event.result ? event.result.Ok.structure : null;
          patch(entry[0], {
            key: entry[1].key.state === "loading" ? key : entry[1].key,
            structureRequest: null,
            foreignKeys: structure?.foreignKeys ?? [],
            references: structure?.referencedBy ?? [],
          });
          return;
        }
        case "editsApplied": {
          const entry = views.find(([, v]) => v.saving === event.request);
          if (!entry) return;
          const [tab, current] = entry;
          if ("Err" in event.result) {
            patch(tab, { saving: null, preview: null, saveError: { kind: "edit", error: event.result.Err } });
            return;
          }
          const saved = event.result.Ok;
          if (current.owner !== null && current.page) {
            // A query result cannot be loaded again: its rows take the
            // changes.
            const page = current.page;
            resultsApi.commit(page.result.id).then((result) => {
              const next = { ...page, result };
              patch(tab, { saving: null, preview: null, page: next, edits: NO_EDITS(next), version: (view(tab)?.version ?? 0) + 1, saved });
            }, showError);
            return;
          }
          // The page is loaded again, so it shows what the server has now.
          patch(tab, { saving: null, preview: null, edits: NO_EDITS(current.page) });
          load(tab);
          patch(tab, { saved });
          return;
        }
        default:
          return;
      }
    },
  };
});

/** True if any open tab has unsaved changes. */
export function anyEdits(): boolean {
  return Object.values(useData.getState().views).some((v) => v.edits.changes > 0);
}
