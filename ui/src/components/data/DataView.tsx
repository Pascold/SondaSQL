import { ChevronLeft, ChevronRight, ChevronsLeft, Download, Loader2, X } from "lucide-react";
import { useEffect } from "react";

import { ResultGrid } from "@/components/grid/ResultGrid";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { useI18n } from "@/lib/i18n";
import { useApp } from "@/stores/app";
import { connectionOf, useConnections, type Node } from "@/stores/connections";
import { useData, type DataState } from "@/stores/data";

interface Props {
  tab: string;
  node: Extract<Node, { kind: "object" }>;
}

/** The rows of a table or view, page by page, with sorting and a `WHERE`
 *  filter. */
export function DataView({ tab, node }: Props) {
  const view = useData((s) => s.views[tab]);
  useEffect(() => {
    useData.getState().open(tab, node.conn, node.database, node.object.name);
  }, [tab, node.conn, node.database, node.object.name]);
  if (!view) return null;
  return (
    <div className="flex h-full flex-col">
      <Toolbar tab={tab} view={view} />
      <div className="relative min-h-0 flex-1">
        {view.error && (
          <p className="selectable m-3 rounded-md border border-destructive/40 bg-destructive/10 p-3 font-mono text-xs break-words whitespace-pre-wrap text-destructive">
            {view.error}
          </p>
        )}
        {view.page && !view.error && (
          <ResultGrid
            key={view.page.result.id}
            result={view.page.result}
            firstRowNumber={view.offset + 1}
            sort={{ order: view.order, onSort: (column) => useData.getState().sort(tab, column) }}
          />
        )}
        {view.loading !== null && !view.page && (
          <div className="grid h-full place-items-center">
            <Loader2 className="size-5 animate-spin text-muted-foreground" />
          </div>
        )}
      </div>
    </div>
  );
}

function Toolbar({ tab, view }: { tab: string; view: DataState }) {
  const { t, tf } = useI18n();
  const pageSize = useApp((s) => s.pageSize);
  const driver = useConnections((s) => connectionOf(s.list, view.conn)?.session.driver);
  const data = useData.getState();
  const page = view.page;
  const count = page?.result.rowCount ?? 0;
  const hasMore = page?.hasMore ?? false;

  const exportRows = () => {
    if (!page || !driver) return;
    useApp.getState().setExportSource({
      result: page.result,
      database: view.database,
      table: view.table,
      driver,
      what: tf("export.what_page", {
        table: `${view.database}.${view.table}`,
        from: view.offset + 1,
        to: view.offset + count,
      }),
    });
  };

  return (
    <div className="flex h-10 shrink-0 items-center gap-2 border-b px-2">
      <div className="flex min-w-0 flex-1 items-center gap-1.5">
        <span className="font-mono text-xs font-semibold text-muted-foreground">WHERE</span>
        <div className="relative max-w-xl min-w-40 flex-1">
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
              onClick={() => data.clearFilter(tab)}
              className="absolute inset-y-0 right-0 grid w-7 place-items-center text-muted-foreground hover:text-foreground"
            >
              <X className="size-3.5" />
            </button>
          )}
        </div>
        <Button size="sm" variant="secondary" className="h-7" onClick={() => data.applyFilter(tab)}>
          {t("data.apply")}
        </Button>
      </div>

      <div className="flex items-center gap-0.5">
        <PageButton label={t("data.first")} disabled={view.offset === 0} onClick={() => data.first(tab)}>
          <ChevronsLeft className="size-4" />
        </PageButton>
        <PageButton label={t("data.previous")} disabled={view.offset === 0} onClick={() => data.previous(tab)}>
          <ChevronLeft className="size-4" />
        </PageButton>
        <PageButton label={t("data.next")} disabled={!hasMore} onClick={() => data.next(tab)}>
          <ChevronRight className="size-4" />
        </PageButton>
      </div>

      {page && (
        <span className="text-xs whitespace-nowrap text-muted-foreground tabular-nums" title={tf("data.page_size", { size: pageSize })}>
          {count === 0
            ? t("data.no_rows")
            : tf(hasMore ? "data.rows_more" : "data.rows", { from: view.offset + 1, to: view.offset + count })}
          {" · "}
          {tf("data.time", { seconds: page.seconds.toFixed(3) })}
        </span>
      )}
      {view.loading !== null && page && <Loader2 className="size-3.5 animate-spin text-muted-foreground" />}

      <Tooltip>
        <TooltipTrigger asChild>
          <Button size="sm" variant="ghost" className="h-7 gap-1.5" disabled={count === 0} onClick={exportRows}>
            <Download className="size-3.5" />
            {t("export.open")}
          </Button>
        </TooltipTrigger>
        <TooltipContent>{t("export.open_hint")}</TooltipContent>
      </Tooltip>
    </div>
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
