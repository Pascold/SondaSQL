import { ChevronLeft, ChevronRight, ChevronsLeft, CircleCheck, Download, KeyRound, ListFilter, Loader2, Plus, Square, Table2, TableProperties, Trash2, X } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { ResultGrid, type GridEditing } from "@/components/grid/ResultGrid";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { useI18n, type I18n } from "@/lib/i18n";
import { keysLabel, useKeymap } from "@/lib/keymap";
import { resultsApi, type CopyTarget, type ForeignKeyInfo } from "@/lib/results";
import { cn } from "@/lib/utils";
import type { ConnId } from "@/lib/worker";
import { showError, useApp } from "@/stores/app";
import { connectionOf, useConnections, type Node } from "@/stores/connections";
import { filterDataTab, useData, type DataState, type SaveError } from "@/stores/data";
import { useDriver } from "@/stores/drivers";
import { useTabs } from "@/stores/tabs";
import { transactionOf, useTransactions } from "@/stores/transactions";

interface Props {
  tab: string;
  node: Extract<Node, { kind: "object" }>;
}

/** The rows of a table or view, page by page, with sorting and a `WHERE`
 *  filter; tables with a primary key can be edited. */
export function DataView({ tab, node }: Props) {
  const { t } = useI18n();
  const view = useData((s) => s.views[tab]);
  const driver = useConnections((s) => connectionOf(s.list, node.conn)?.session.driver);
  const readOnly = useConnections((s) => connectionOf(s.list, node.conn)?.session.read_only ?? false);
  const session = useConnections((s) => connectionOf(s.list, node.conn)?.session.id);
  const [record, setRecord] = useState(false);
  const [showFilters, setShowFilters] = useState(false);
  useEffect(() => {
    if (!driver) return;
    useData
      .getState()
      .open(tab, node.conn, node.database, node.object.name, node.object.kind === "view", driver, readOnly);
  }, [tab, node.conn, node.database, node.object.name, node.object.kind, driver, readOnly]);

  const selectedRows = useRef<number[]>([]);
  const onSelectRows = useCallback((rows: number[]) => {
    selectedRows.current = rows;
  }, []);

  const page = view?.page;
  const editing = useGridEditing(tab, view);

  if (!view) return null;
  const locked = view.edits.changes > 0;
  return (
    // The bars show their labels by the width of the tab, as in a query tab.
    <div className="@container flex h-full flex-col">
      <Toolbar
        tab={tab}
        view={view}
        locked={locked}
        record={record}
        onRecord={setRecord}
        filters={showFilters || Object.keys(view.columnFilters).length > 0}
        onFilters={setShowFilters}
      />
      <EditBar tab={tab} view={view} selectedRows={() => selectedRows.current} />
      <div className="relative min-h-0 flex-1">
        {view.error && <ErrorBox text={view.error} />}
        {page && !view.error && (
          <ResultGrid
            key={page.result.id}
            result={page.result}
            firstRowNumber={view.offset + 1}
            sort={{ order: view.order, onSort: (column) => useData.getState().sort(tab, column), disabled: locked }}
            editing={editing}
            onSelectRows={onSelectRows}
            layoutKey={session ? `${session}/${node.database}/${node.object.name}` : undefined}
            record={record}
            copyTarget={copyTargetOf(view)}
            keys={keysOf(view)}
            columnFilters={
              (showFilters || Object.keys(view.columnFilters).length > 0) && !locked
                ? { values: view.columnFilters, onApply: (values) => useData.getState().setColumnFilters(tab, values) }
                : undefined
            }
            onFilter={locked || !driver ? undefined : (row, column, kind) => {
              resultsApi
                .filterByCell(page.result.id, row, column, kind, driver, view.filter)
                .then((filter) => useData.getState().setFilter(tab, filter), showError);
            }}
          />
        )}
        {view.loading !== null && !page && (
          <div className="flex h-full flex-col items-center justify-center gap-3">
            <Loader2 className="size-5 animate-spin text-muted-foreground" />
            <StopLoading key={view.loading} tab={tab} view={view} label />
          </div>
        )}
        {view.stopped && (
          <div className="flex h-full flex-col items-center justify-center gap-3 text-sm text-muted-foreground">
            {t("data.stopped")}
            <Button size="sm" variant="outline" onClick={() => useData.getState().reload(tab)}>
              {t("data.load_again")}
            </Button>
          </div>
        )}
      </div>
      <PreviewDialog tab={tab} view={view} />
    </div>
  );
}

/** Stops a page that takes long. It shows after a moment, so pages that
 *  come at once do not flicker. */
function StopLoading({ tab, view, label }: { tab: string; view: DataState; label?: boolean }) {
  const { t } = useI18n();
  const [shown, setShown] = useState(false);
  useEffect(() => {
    const timer = setTimeout(() => setShown(true), 500);
    return () => clearTimeout(timer);
  }, []);
  const text = view.stopping ? t("query.cancelling") : `${t("data.stop")} (Esc)`;
  return (
    <Button
      size="sm"
      variant={label ? "outline" : "ghost"}
      className={cn("h-7 gap-1.5 px-2", !shown && "invisible")}
      title={text}
      aria-label={text}
      disabled={view.stopping}
      onClick={() => useData.getState().stop(tab)}
    >
      <Square className="size-3.5" />
      {label && text}
    </Button>
  );
}

function ErrorBox({ text }: { text: string }) {
  return (
    <p className="selectable m-3 rounded-md border border-destructive/40 bg-destructive/10 p-3 font-mono text-xs break-words whitespace-pre-wrap text-destructive">
      {text}
    </p>
  );
}

/** Editing in the grid for the view `tab` (a Data tab or a query result),
 *  where its table has a key. */
export function useGridEditing(tab: string, view: DataState | undefined): GridEditing | undefined {
  const page = view?.page;
  const keyColumns = view?.key.state === "primary" ? view.key.columns : null;
  return useMemo<GridEditing | undefined>(() => {
    if (!view || !page || !keyColumns) return undefined;
    const id = page.result.id;
    const data = useData.getState();
    // Working in a preview tab keeps it.
    const touch = () => useTabs.getState().keep(view.owner ?? tab);
    return {
      rowCount: view.edits.rowCount,
      version: view.version,
      enabled: view.saving === null,
      start: (row, column) => resultsApi.editStart(id, row, column),
      commit: (row, column, text) => {
        touch();
        data.editCell(tab, row, column, { kind: "text", text });
      },
      setNull: (row, column) => {
        touch();
        data.editCell(tab, row, column, { kind: "null" });
      },
      setDefault: (row, column) => data.editCell(tab, row, column, { kind: "default" }),
      toggleDelete: (rows) => {
        touch();
        data.toggleDelete(tab, rows);
      },
      loadFile: (row, column) => {
        touch();
        return data.loadCellFile(tab, row, column);
      },
      paste: (row, columns, text, fill) => {
        touch();
        data.paste(tab, row, columns, text, fill);
      },
      duplicate: (rows) => {
        touch();
        data.duplicate(tab, rows);
      },
    };
  }, [view, page, keyColumns, tab]);
}

function Toolbar(props: {
  tab: string;
  view: DataState;
  locked: boolean;
  record: boolean;
  onRecord: (record: boolean) => void;
  filters: boolean;
  onFilters: (shown: boolean) => void;
}) {
  const { tab, view, locked } = props;
  const { t, tf } = useI18n();
  const pageSize = useApp((s) => s.pageSize);
  const data = useData.getState();
  const page = view.page;
  const count = page?.result.rowCount ?? 0;
  const hasMore = page?.hasMore ?? false;
  // Paging, sorting and filtering would throw the changes away.
  const lockedHint = locked ? t("edit.locked_hint") : undefined;

  const exportRows = () => {
    if (!page) return;
    useApp.getState().setExportSource({
      result: page.result,
      database: view.database,
      table: view.table,
      driver: view.driver,
      what: tf("export.what_page", {
        table: `${view.database}.${view.table}`,
        from: view.offset + 1,
        to: view.offset + count,
      }),
    });
  };

  return (
    <div className="flex min-h-10 shrink-0 flex-wrap items-center gap-x-2 gap-y-1 border-b px-2 py-1">
      <div className="flex flex-1 items-center gap-1.5" title={lockedHint}>
        <span className="font-mono text-xs font-semibold text-muted-foreground">WHERE</span>
        <div className="relative max-w-xl min-w-32 flex-1">
          <Input
            value={view.filterInput}
            placeholder={t("data.filter_hint")}
            className="h-7 pr-7 font-mono text-xs"
            spellCheck={false}
            onChange={(e) => data.setFilterInput(tab, e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") data.applyFilter(tab);
            }}
          />
          {view.filter && (
            <button
              type="button"
              title={t("data.clear")}
              disabled={locked}
              onClick={() => data.clearFilter(tab)}
              className="absolute inset-y-0 right-0 grid w-7 place-items-center text-muted-foreground hover:text-foreground disabled:opacity-40"
            >
              <X className="size-3.5" />
            </button>
          )}
        </div>
        <Button size="sm" variant="secondary" className="h-7" disabled={locked} onClick={() => data.applyFilter(tab)}>
          {t("data.apply")}
        </Button>
        <Tooltip>
          <TooltipTrigger asChild>
            <Button
              size="sm"
              variant="ghost"
              className="h-7 gap-1.5"
              aria-label={t("grid.filters")}
              aria-pressed={props.filters}
              disabled={locked}
              onClick={() => {
                // Hiding the row drops its filters.
                if (props.filters && Object.keys(view.columnFilters).length > 0) data.setColumnFilters(tab, {});
                props.onFilters(!props.filters);
              }}
            >
              <ListFilter className={props.filters ? "size-3.5 text-primary" : "size-3.5"} />
              <span className="hidden @4xl:inline">{t("grid.filters")}</span>
            </Button>
          </TooltipTrigger>
          <TooltipContent className="max-w-sm">{t("grid.filter_hint")}</TooltipContent>
        </Tooltip>
      </div>

      <div className="flex items-center gap-0.5" title={lockedHint}>
        <PageButton label={t("data.first")} disabled={locked || view.offset === 0} onClick={() => data.first(tab)}>
          <ChevronsLeft className="size-4" />
        </PageButton>
        <PageButton label={t("data.previous")} disabled={locked || view.offset === 0} onClick={() => data.previous(tab)}>
          <ChevronLeft className="size-4" />
        </PageButton>
        <PageButton label={t("data.next")} disabled={locked || !hasMore} onClick={() => data.next(tab)}>
          <ChevronRight className="size-4" />
        </PageButton>
      </div>

      {page && (
        <span className="text-xs whitespace-nowrap text-muted-foreground tabular-nums" title={tf("data.page_size", { size: pageSize })}>
          {count === 0
            ? t("data.no_rows")
            : tf(hasMore ? "data.rows_more" : "data.rows", { from: view.offset + 1, to: view.offset + count })}
          {/* The status bar has the time too. */}
          <span className="hidden @3xl:inline">
            {" · "}
            {tf("data.time", { seconds: page.seconds.toFixed(3) })}
          </span>
        </span>
      )}
      {view.loading !== null && page && (
        <>
          <Loader2 className="size-3.5 shrink-0 animate-spin text-muted-foreground" />
          <StopLoading key={view.loading} tab={tab} view={view} />
        </>
      )}

      <RecordToggle record={props.record} onRecord={props.onRecord} />
      <Tooltip>
        <TooltipTrigger asChild>
          <Button
            size="sm"
            variant="ghost"
            className="h-7 gap-1.5"
            aria-label={t("export.open")}
            disabled={count === 0}
            onClick={exportRows}
          >
            <Download className="size-3.5" />
            <span className="hidden @3xl:inline">{t("export.open")}</span>
          </Button>
        </TooltipTrigger>
        <TooltipContent>{t("export.open_hint")}</TooltipContent>
      </Tooltip>
    </div>
  );
}

/** Editing: add and delete rows, save or discard, or why the table is
 *  read-only. */
export function EditBar({ tab, view, selectedRows }: { tab: string; view: DataState; selectedRows: () => number[] }) {
  const i18n = useI18n();
  const { t, tf } = i18n;
  const data = useData.getState();
  const key = view.key;
  // Saved edits wait in the open transaction for a commit.
  const inTransaction = useTransactions((s) => transactionOf(s.states, view.conn).open);
  // A transaction of MariaDB and MySQL goes on seeing the rows as they were
  // when it first read them.
  const oldSnapshot = inTransaction && view.driver === "mysql";
  const notice = (text: string, error = false) => (
    <div className={`flex h-8 shrink-0 items-center gap-1.5 border-b px-3 text-xs ${error ? "text-destructive" : "text-muted-foreground"}`}>
      <KeyRound className="size-3.5" />
      {text}
    </div>
  );
  switch (key.state) {
    case "loading":
      return notice(t("edit.checking_key"));
    case "none":
      return notice(t("edit.no_key"));
    case "view":
      return notice(t("edit.view"));
    case "readOnly":
      return notice(t("edit.read_only_session"));
    case "failed":
      return notice(tf("edit.key_failed", { error: key.error }), true);
    case "notInResult":
      return notice(tf("edit.key_not_in_result", { columns: key.columns.join(", ") }));
  }
  const ready = view.page !== null && view.saving === null;
  const changes = view.edits.changes;
  return (
    <div className="flex shrink-0 flex-col border-b">
      <div className="flex min-h-9 flex-wrap items-center gap-1.5 px-2 py-1">
        <Button
          size="sm"
          variant="ghost"
          className="h-7 gap-1.5"
          title={t("edit.add_row")}
          disabled={!ready}
          onClick={() => {
            useTabs.getState().keep(view.owner ?? tab);
            data.addRow(tab);
          }}
        >
          <Plus className="size-3.5" />
          <span className="hidden @3xl:inline">{t("edit.add_row")}</span>
        </Button>
        <Tooltip>
          <TooltipTrigger asChild>
            <Button
              size="sm"
              variant="ghost"
              className="h-7 gap-1.5"
              aria-label={t("edit.delete_rows")}
              disabled={!ready}
              onClick={() => {
                const rows = selectedRows();
                if (rows.length === 0) return;
                useTabs.getState().keep(view.owner ?? tab);
                data.toggleDelete(tab, rows);
              }}
            >
              <Trash2 className="size-3.5" />
              <span className="hidden @3xl:inline">{t("edit.delete_rows")}</span>
            </Button>
          </TooltipTrigger>
          <TooltipContent>{t("edit.delete_rows_hint")}</TooltipContent>
        </Tooltip>
        <div className="mx-1 h-4 w-px bg-border" />
        <Tooltip>
          <TooltipTrigger asChild>
            <span>
              <Button size="sm" className="h-7" disabled={!ready || changes === 0} onClick={() => data.showPreview(tab)}>
                {tf("edit.save", { count: changes })}
              </Button>
            </span>
          </TooltipTrigger>
          <TooltipContent>{t("edit.save_hint")}</TooltipContent>
        </Tooltip>
        <Button size="sm" variant="ghost" className="h-7" disabled={!ready || changes === 0} onClick={() => data.discard(tab)}>
          {t("edit.discard")}
        </Button>
        {view.saving !== null && <Loader2 className="size-3.5 animate-spin text-muted-foreground" />}
        {view.saved !== null && changes === 0 && !view.saveError && (
          <span
            className={cn(
              "flex min-w-0 items-center gap-1 text-xs",
              inTransaction ? "text-foreground" : "text-success",
            )}
            title={inTransaction ? t("transaction.saved_hint") : view.owner !== null ? t("edit.saved_result_hint") : undefined}
          >
            <CircleCheck className={cn("size-3.5 shrink-0", inTransaction && "text-warning")} />
            <span className="truncate">{tf(inTransaction ? "transaction.saved" : "edit.saved", { count: view.saved })}</span>
          </span>
        )}
        <Tooltip>
          <TooltipTrigger asChild>
            <span className="ml-auto flex cursor-help items-center gap-1 text-xs whitespace-nowrap text-muted-foreground">
              <KeyRound className="size-3.5" />
              {view.owner !== null
                ? tf("edit.result_key", { table: view.table, columns: key.columns.join(", ") })
                : tf("edit.key", { columns: key.columns.join(", ") })}
            </span>
          </TooltipTrigger>
          <TooltipContent className="max-w-sm">{tf("edit.how", { edit: keysLabel(useKeymap.getState().keymap["grid.edit"]) || t("shortcuts.none") })}</TooltipContent>
        </Tooltip>
      </div>
      {view.saveError && (
        <p className="selectable px-3 pb-2 text-xs break-words text-destructive">{saveErrorText(view.saveError, i18n, oldSnapshot)}</p>
      )}
    </div>
  );
}

/** `oldSnapshot`: reloading may not show what others changed. */
function saveErrorText(error: SaveError, { t, tf }: I18n, oldSnapshot: boolean): string {
  switch (error.kind) {
    case "text":
      return tf("edit.failed", { message: error.text });
    case "preview":
      return error.error.kind === "keyMissing"
        ? tf("edit.key_missing", { column: error.error.column })
        : tf("edit.failed", { message: error.error.message });
    case "edit": {
      const e = error.error;
      if (e.kind === "statement") return tf("edit.failed_statement", { number: e.detail.index + 1, message: e.detail.message });
      if (e.kind === "rowCount") return tf("edit.failed_rows", {
        number: e.detail.index + 1,
        rows: e.detail.rows,
        refresh: keysLabel(useKeymap.getState().keymap.refresh) || t("shortcuts.none"),
      });
      if (e.kind === "changed") return tf(oldSnapshot ? "edit.changed_in_transaction" : "edit.changed", {
        number: e.detail.index + 1,
        column: e.detail.column,
        now: e.detail.now ?? "NULL",
        refresh: keysLabel(useKeymap.getState().keymap.refresh) || t("shortcuts.none"),
      });
      return tf("edit.failed", { message: e.detail });
    }
  }
}

/** The statements before they run. */
export function PreviewDialog({ tab, view }: { tab: string; view: DataState }) {
  const { t, tf } = useI18n();
  const statements = view.preview;
  const saving = view.saving !== null;
  const end = useDriver(view.conn)?.statementEnd ?? ";";
  const script = statements?.map((s) => `${s}${end}\n`).join("") ?? "";
  // In manual commit mode, or with a transaction open, they join it.
  const joins = useTransactions((s) => {
    const state = transactionOf(s.states, view.conn);
    return state.manual || state.open || state.autocommitOff;
  });
  return (
    <Dialog open={statements !== null} onOpenChange={(open) => !open && useData.getState().closePreview(tab)}>
      <DialogContent className="sm:max-w-3xl" showCloseButton={!saving}>
        <DialogHeader>
          <DialogTitle>{tf("edit.preview_title", { count: statements?.length ?? 0 })}</DialogTitle>
          <DialogDescription>{t(joins ? "transaction.preview_text" : "edit.preview_text")}</DialogDescription>
        </DialogHeader>
        <pre className="selectable max-h-[50vh] overflow-auto rounded-md border bg-muted/40 p-3 font-mono text-xs whitespace-pre">
          {script}
        </pre>
        <div className="flex items-center justify-end gap-2">
          {saving && <Loader2 className="mr-auto size-4 animate-spin text-muted-foreground" />}
          <Button variant="ghost" onClick={() => navigator.clipboard.writeText(script)}>
            {t("structure.copy")}
          </Button>
          <Button variant="outline" disabled={saving} onClick={() => useData.getState().closePreview(tab)}>
            {t("common.cancel")}
          </Button>
          <Button disabled={saving} onClick={() => useData.getState().save(tab)}>
            {t("edit.run")}
          </Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}

/** The foreign keys of the table of a view, for the grid. */
export function keysOf(view: DataState | undefined) {
  if (!view?.page || (view.foreignKeys.length === 0 && view.references.length === 0)) return undefined;
  const page = view.page;
  return {
    foreign: view.foreignKeys,
    references: view.references,
    follow: (key: ForeignKeyInfo, row: number, back: boolean) => {
      // A key of this table: its columns here, the referenced ones there.
      // A key that points here: the referenced columns are ours.
      const [ours, theirs] = back ? [key.referencedColumns, key.columns] : [key.columns, key.referencedColumns];
      resultsApi.keyFilter(page.result.id, row, ours, theirs, view.driver).then(
        (filter) => openTableData(view.conn, key.referencedDatabase, key.referencedTable, filter),
        showError,
      );
    },
  };
}

/** Opens the Data tab of a table with `filter`, kept (not a preview). */
export function openTableData(conn: ConnId, database: string, table: string, filter: string) {
  const tabs = useTabs.getState();
  tabs.openNode({ kind: "object", conn, database, object: { kind: "table", name: table } }, true);
  const id = useTabs.getState().active;
  if (!id) return;
  tabs.setView(id, "data");
  filterDataTab(id, filter);
}

/** The table that Copy as INSERT and UPDATE name: the one of the view. */
export function copyTargetOf(view: DataState | undefined): CopyTarget | null {
  if (!view) return null;
  return {
    driver: view.driver,
    database: view.database,
    table: view.table,
    key: view.key.state === "primary" ? view.key.columns : [],
  };
}

/** Rows in the grid, or one row as a list of its columns. */
export function RecordToggle({ record, onRecord }: { record: boolean; onRecord: (record: boolean) => void }) {
  const { t } = useI18n();
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <Button
          size="sm"
          variant="ghost"
          className="h-7 gap-1.5"
          aria-label={record ? t("grid.show_grid") : t("grid.show_record")}
          aria-pressed={record}
          onClick={() => onRecord(!record)}
        >
          {record ? <Table2 className="size-3.5" /> : <TableProperties className="size-3.5" />}
          <span className="hidden @3xl:inline">{record ? t("grid.show_grid") : t("grid.show_record")}</span>
        </Button>
      </TooltipTrigger>
      <TooltipContent>{t("grid.record_hint")}</TooltipContent>
    </Tooltip>
  );
}

function PageButton(props: { label: string; disabled: boolean; onClick: () => void; children: React.ReactNode }) {
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <span>
          <Button size="icon" variant="ghost" className="size-7" disabled={props.disabled} onClick={props.onClick}>
            {props.children}
            <span className="sr-only">{props.label}</span>
          </Button>
        </span>
      </TooltipTrigger>
      <TooltipContent>{props.label}</TooltipContent>
    </Tooltip>
  );
}
