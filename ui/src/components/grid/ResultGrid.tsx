import {
  flexRender,
  getCoreRowModel,
  useReactTable,
  type ColumnDef,
  type ColumnSizingState,
} from "@tanstack/react-table";
import { useVirtualizer } from "@tanstack/react-virtual";
import { ArrowDown, ArrowUp } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuShortcut,
  ContextMenuTrigger,
} from "@/components/ui/context-menu";
import { useI18n } from "@/lib/i18n";
import { shortcutLabel, hasCommandKey } from "@/lib/platform";
import { resultsApi, type CopyWhat, type ResultInfo, type Row } from "@/lib/results";
import { cn } from "@/lib/utils";
import type { SortOrder } from "@/lib/worker";
import { showError } from "@/stores/app";

/** Rows fetched from the Rust side at once. */
const CHUNK = 200;
const ROW_HEIGHT = 24;

interface Props {
  result: ResultInfo;
  /** Sorting by a click on a column name; without it the names only show. */
  sort?: { order: SortOrder | null; onSort: (column: string) => void; disabled?: boolean };
  /** Number of the first row, for the row numbers (1 for the first page). */
  firstRowNumber?: number;
}

/** Rows of a result, drawn only where they are visible: tens of thousands
 *  of rows scroll smoothly. The parent gives it a new `key` per result. */
export function ResultGrid({ result, sort, firstRowNumber = 1 }: Props) {
  const { t } = useI18n();
  const scrollRef = useRef<HTMLDivElement>(null);
  const rows = useRows(result.id, result.rowCount);

  // Selection: whole rows by their number, or one cell.
  const [selected, setSelected] = useState<Set<number>>(new Set());
  const [anchor, setAnchor] = useState<number | null>(null);
  const [cell, setCell] = useState<[number, number] | null>(null);

  const clickRow = (row: number, event: React.MouseEvent) => {
    setCell(null);
    const command = event.ctrlKey || event.metaKey;
    if (event.shiftKey && anchor !== null) {
      const next = command ? new Set(selected) : new Set<number>();
      for (let i = Math.min(anchor, row); i <= Math.max(anchor, row); i++) next.add(i);
      setSelected(next);
    } else if (command) {
      const next = new Set(selected);
      if (!next.delete(row)) next.add(row);
      setSelected(next);
      setAnchor(row);
    } else {
      setSelected(new Set([row]));
      setAnchor(row);
    }
  };

  const copy = useCallback(
    (what: CopyWhat) => {
      resultsApi
        .copy(result.id, what)
        .then((text) => navigator.clipboard.writeText(text))
        .catch(showError);
    },
    [result.id],
  );

  const copySelection = () => {
    if (selected.size > 0) copy({ kind: "rows", rows: [...selected].sort((a, b) => a - b) });
    else if (cell) copy({ kind: "cell", row: cell[0], column: cell[1] });
  };

  const [sizing, setSizing] = useState<ColumnSizingState>({});
  const columns = useMemo<ColumnDef<number>[]>(
    () =>
      result.columns.map((column, index) => ({
        id: String(index),
        header: column.name,
        size: Math.min(420, Math.max(64, result.widths[index] * 7.5 + 28)),
        minSize: 40,
      })),
    [result],
  );
  const data = useMemo(() => Array.from({ length: result.rowCount }, (_, i) => i), [result.rowCount]);
  const table = useReactTable({
    data,
    columns,
    state: { columnSizing: sizing },
    onColumnSizingChange: setSizing,
    columnResizeMode: "onChange",
    getCoreRowModel: getCoreRowModel(),
  });

  const virtualizer = useVirtualizer({
    count: result.rowCount,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => ROW_HEIGHT,
    overscan: 24,
  });
  const items = virtualizer.getVirtualItems();
  const first = items[0]?.index ?? 0;
  const last = items[items.length - 1]?.index ?? 0;
  useEffect(() => rows.need(first, last), [rows, first, last]);

  const numberWidth = Math.max(44, String(firstRowNumber + result.rowCount).length * 8 + 20);
  const headers = table.getHeaderGroups()[0].headers;
  const totalWidth = numberWidth + table.getTotalSize();

  return (
    <ContextMenu>
      <ContextMenuTrigger asChild>
        <div
          ref={scrollRef}
          tabIndex={0}
          className="relative h-full overflow-auto font-mono text-[12px] outline-none"
          onKeyDown={(event) => {
            if (hasCommandKey(event.nativeEvent) && event.key.toLowerCase() === "c") {
              event.preventDefault();
              copySelection();
            }
          }}
        >
          <div style={{ width: totalWidth, minWidth: "100%" }}>
            {/* Column names. */}
            <div className="sticky top-0 z-20 flex h-7 border-b bg-sidebar font-sans text-xs font-medium">
              <div
                className="sticky left-0 z-10 shrink-0 border-r bg-sidebar"
                style={{ width: numberWidth }}
              />
              {headers.map((header) => {
                const name = result.columns[Number(header.column.id)].name;
                const order = sort?.order?.column === name ? sort.order : null;
                return (
                  <div
                    key={header.id}
                    className="group/header relative flex shrink-0 items-center border-r"
                    style={{ width: header.getSize() }}
                  >
                    <button
                      type="button"
                      disabled={!sort || sort.disabled}
                      title={`${result.columns[Number(header.column.id)].typeName}${sort ? ` – ${t("data.sort_hint")}` : ""}`}
                      onClick={() => sort?.onSort(name)}
                      className="flex h-full min-w-0 flex-1 items-center gap-1 px-2 text-left enabled:hover:bg-accent/60"
                    >
                      <span className="truncate">{flexRender(header.column.columnDef.header, header.getContext())}</span>
                      {order &&
                        (order.descending ? (
                          <ArrowDown className="size-3 shrink-0 text-primary" />
                        ) : (
                          <ArrowUp className="size-3 shrink-0 text-primary" />
                        ))}
                    </button>
                    <div
                      onMouseDown={header.getResizeHandler()}
                      onDoubleClick={() => header.column.resetSize()}
                      className={cn(
                        "absolute top-0 right-0 z-10 h-full w-1.5 translate-x-1/2 cursor-col-resize",
                        header.column.getIsResizing() ? "bg-primary" : "hover:bg-primary/50",
                      )}
                    />
                  </div>
                );
              })}
            </div>

            {/* Rows. */}
            <div className="relative" style={{ height: virtualizer.getTotalSize() }}>
              {items.map((item) => {
                const index = item.index;
                const values = rows.get(index);
                const rowSelected = selected.has(index);
                return (
                  <div
                    key={item.key}
                    className={cn(
                      "absolute left-0 flex w-full border-b border-border/60",
                      rowSelected ? "bg-primary/15" : index % 2 === 1 && "bg-muted/30",
                    )}
                    style={{ height: ROW_HEIGHT, transform: `translateY(${item.start}px)` }}
                  >
                    <div
                      onMouseDown={(event) => {
                        if (event.button === 0) clickRow(index, event);
                      }}
                      onContextMenu={() => {
                        if (!selected.has(index)) {
                          setSelected(new Set([index]));
                          setAnchor(index);
                          setCell(null);
                        }
                      }}
                      className={cn(
                        "sticky left-0 z-10 flex shrink-0 cursor-default items-center justify-end border-r px-2 font-sans text-[11px] text-muted-foreground tabular-nums",
                        rowSelected ? "bg-primary/25 text-foreground" : "bg-sidebar",
                      )}
                      style={{ width: numberWidth }}
                    >
                      {firstRowNumber + index}
                    </div>
                    {headers.map((header) => {
                      const column = Number(header.column.id);
                      const value = values?.[column];
                      const isCell = cell?.[0] === index && cell[1] === column;
                      return (
                        <div
                          key={header.id}
                          onMouseDown={(event) => {
                            if (event.button !== 0) return;
                            setSelected(new Set());
                            setCell([index, column]);
                          }}
                          onContextMenu={() => {
                            if (!selected.has(index)) {
                              setSelected(new Set());
                              setCell([index, column]);
                            }
                          }}
                          className={cn(
                            "flex shrink-0 items-center overflow-hidden border-r border-border/60 px-2 whitespace-pre",
                            result.numeric[column] && "justify-end tabular-nums",
                            isCell && "bg-primary/20 outline-1 -outline-offset-1 outline-primary",
                          )}
                          style={{ width: header.getSize() }}
                        >
                          {values === undefined ? (
                            <span className="h-2 w-3/5 rounded bg-muted" />
                          ) : value === null ? (
                            <span className="font-sans text-[11px] text-null italic">NULL</span>
                          ) : (
                            <span className="truncate">{value}</span>
                          )}
                        </div>
                      );
                    })}
                  </div>
                );
              })}
            </div>
          </div>
        </div>
      </ContextMenuTrigger>
      <ContextMenuContent>
        <ContextMenuItem
          disabled={!cell}
          onSelect={() => cell && copy({ kind: "cell", row: cell[0], column: cell[1] })}
        >
          {t("data.copy_value")}
          {selected.size === 0 && <ContextMenuShortcut>{shortcutLabel("Ctrl+C")}</ContextMenuShortcut>}
        </ContextMenuItem>
        <ContextMenuItem
          disabled={!cell && anchor === null}
          onSelect={() => {
            const row = cell?.[0] ?? anchor;
            if (row !== null) copy({ kind: "rows", rows: [row] });
          }}
        >
          {t("data.copy_row")}
        </ContextMenuItem>
        <ContextMenuItem disabled={selected.size === 0} onSelect={copySelection}>
          {t("data.copy_selection")}
          {selected.size > 0 && <ContextMenuShortcut>{shortcutLabel("Ctrl+C")}</ContextMenuShortcut>}
        </ContextMenuItem>
        <ContextMenuItem disabled={result.rowCount === 0} onSelect={() => copy({ kind: "all" })}>
          {t("data.copy_all")}
        </ContextMenuItem>
      </ContextMenuContent>
    </ContextMenu>
  );
}

/** Rows of a result, fetched in chunks as they come into view. */
function useRows(id: number, count: number) {
  const chunks = useRef(new Map<number, Row[]>());
  const asked = useRef(new Set<number>());
  const [, setVersion] = useState(0);
  return useMemo(
    () => ({
      get: (index: number): Row | undefined => chunks.current.get(Math.floor(index / CHUNK))?.[index % CHUNK],
      need: (first: number, last: number) => {
        if (count === 0) return;
        for (let chunk = Math.floor(first / CHUNK); chunk <= Math.floor(last / CHUNK); chunk++) {
          if (chunks.current.has(chunk) || asked.current.has(chunk)) continue;
          asked.current.add(chunk);
          resultsApi.rows(id, chunk * CHUNK, CHUNK).then(
            (rows) => {
              chunks.current.set(chunk, rows);
              setVersion((v) => v + 1);
            },
            (error) => {
              asked.current.delete(chunk);
              showError(error);
            },
          );
        }
      },
    }),
    [id, count],
  );
}
