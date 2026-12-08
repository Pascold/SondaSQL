import { getCoreRowModel, useReactTable, type ColumnDef, type ColumnSizingState } from "@tanstack/react-table";
import { useVirtualizer } from "@tanstack/react-virtual";
import { ArrowDown, ArrowUp } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuShortcut,
  ContextMenuTrigger,
} from "@/components/ui/context-menu";
import { useI18n } from "@/lib/i18n";
import { hasCommandKey, shortcutLabel } from "@/lib/platform";
import { resultsApi, type CopyWhat, type ResultInfo, type Row } from "@/lib/results";
import { cn } from "@/lib/utils";
import type { SortOrder } from "@/lib/worker";
import { showError } from "@/stores/app";

import { CellViewer } from "./CellViewer";

/** Rows fetched from the Rust side at once. */
const CHUNK = 200;
const ROW_HEIGHT = 24;

/** Editing of cells and rows, for a Data tab whose table has a key. */
export interface GridEditing {
  /** Rows shown: loaded and new. */
  rowCount: number;
  /** Grows with every change, so the rows are fetched again. */
  version: number;
  /** False while the key is unknown or a save runs. */
  enabled: boolean;
  /** The text to type in, or `null` if the cell cannot be edited. */
  start: (row: number, column: number) => Promise<string | null>;
  commit: (row: number, column: number, text: string) => void;
  setNull: (row: number, column: number) => void;
  /** DEFAULT for a new row, the loaded value for a loaded one. */
  setDefault: (row: number, column: number) => void;
  toggleDelete: (rows: number[]) => void;
  /** Asks for a file and puts it in a cell. */
  loadFile?: (row: number, column: number) => Promise<void>;
}

interface Props {
  result: ResultInfo;
  /** Sorting by a click on a column name; without it the names only show. */
  sort?: { order: SortOrder | null; onSort: (column: string) => void; disabled?: boolean };
  /** Number of the first row, for the row numbers (1 for the first page). */
  firstRowNumber?: number;
  editing?: GridEditing;
  /** The selected rows (or the row of the selected cell) changed. */
  onSelectRows?: (rows: number[]) => void;
  /** Filters the table by the value of a loaded cell (Data tab). */
  onFilter?: (row: number, column: number, kind: "equal" | "notEqual") => void;
}

interface Editor {
  row: number;
  column: number;
  text: string;
}

/** Rows of a result, drawn only where they are visible: tens of thousands
 *  of rows scroll smoothly. The parent gives it a new `key` per result. */
export function ResultGrid({ result, sort, firstRowNumber = 1, editing, onSelectRows, onFilter }: Props) {
  const { t } = useI18n();
  const scrollRef = useRef<HTMLDivElement>(null);
  const rowCount = editing?.rowCount ?? result.rowCount;
  const rows = useRows(result.id, rowCount, editing?.version ?? 0);

  // Selection: whole rows by their number, or one cell.
  const [selected, setSelected] = useState<Set<number>>(new Set());
  const [anchor, setAnchor] = useState<number | null>(null);
  const [cell, setCell] = useState<[number, number] | null>(null);
  const [editor, setEditor] = useState<Editor | null>(null);
  // The cell shown in the cell window.
  const [viewer, setViewer] = useState<[number, number] | null>(null);

  useEffect(() => {
    const rows = selected.size > 0 ? [...selected].sort((a, b) => a - b) : cell ? [cell[0]] : [];
    onSelectRows?.(rows);
  }, [selected, cell, onSelectRows]);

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

  /** A click on a cell selects it and its row; with Shift the rows from
   *  the last click, with Ctrl (Cmd) one more row, as on row numbers. */
  const selectCell = (row: number, column: number, event?: React.MouseEvent) => {
    const command = event ? event.ctrlKey || event.metaKey : false;
    if (event?.shiftKey && anchor !== null) {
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
    setCell([row, column]);
  };

  /** One row with a selected cell copies the cell; more rows, or rows
   *  picked by their numbers, copy the rows. */
  const copiesCell = cell !== null && selected.size <= 1;

  const copy = useCallback(
    (what: CopyWhat) => {
      resultsApi
        .copy(result.id, what)
        .then((text) => navigator.clipboard.writeText(text))
        .catch(showError);
    },
    [result.id],
  );

  // Copying works on loaded rows; new rows are not saved yet.
  const loaded = (row: number) => row < result.rowCount;
  const copySelection = () => {
    if (copiesCell) {
      if (loaded(cell[0])) copy({ kind: "cell", row: cell[0], column: cell[1] });
    } else if (selected.size > 0) {
      copy({ kind: "rows", rows: [...selected].filter(loaded).sort((a, b) => a - b) });
    }
  };

  // Enter or Esc end the edit, and then the field loses the focus too:
  // only the first of them counts.
  const editDone = useRef(true);
  const startEdit = (row: number, column: number) => {
    if (!editing?.enabled) return;
    editing.start(row, column).then((text) => {
      if (text === null) return;
      editDone.current = false;
      setEditor({ row, column, text });
    }, showError);
  };

  const finishEdit = (keep: boolean) => {
    if (editDone.current) return;
    editDone.current = true;
    if (editor && keep) editing?.commit(editor.row, editor.column, editor.text);
    setEditor(null);
    scrollRef.current?.focus();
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
  const data = useMemo(() => Array.from({ length: rowCount }, (_, i) => i), [rowCount]);
  const table = useReactTable({
    data,
    columns,
    state: { columnSizing: sizing },
    onColumnSizingChange: setSizing,
    columnResizeMode: "onChange",
    getCoreRowModel: getCoreRowModel(),
  });

  const virtualizer = useVirtualizer({
    count: rowCount,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => ROW_HEIGHT,
    overscan: 24,
  });
  const items = virtualizer.getVirtualItems();
  const first = items[0]?.index ?? 0;
  const last = items[items.length - 1]?.index ?? 0;
  useEffect(() => rows.need(first, last), [rows, first, last]);

  // A new row is shown and selected right away.
  const previousCount = useRef(rowCount);
  useEffect(() => {
    if (rowCount > previousCount.current && editing) {
      const row = rowCount - 1;
      virtualizer.scrollToIndex(row);
      selectCell(row, 0);
    }
    previousCount.current = rowCount;
  }, [rowCount]);

  const numberWidth = Math.max(44, String(firstRowNumber + rowCount).length * 8 + 20);
  const headers = table.getHeaderGroups()[0].headers;
  const totalWidth = numberWidth + table.getTotalSize();

  const menuRow = cell?.[0] ?? anchor;
  const menuValues = menuRow !== null ? rows.get(menuRow) : undefined;
  const menuChanged = cell !== null && (menuValues?.changed?.includes(cell[1]) ?? false);

  return (
    <>
      {viewer && (
        <CellViewer
          resultId={result.id}
          row={viewer[0]}
          column={viewer[1]}
          editing={editing}
          onClose={() => {
            setViewer(null);
            scrollRef.current?.focus();
          }}
        />
      )}
      <ContextMenu>
        <ContextMenuTrigger asChild>
          <div
            ref={scrollRef}
            tabIndex={0}
            className="relative h-full overflow-auto font-mono text-[12px] outline-none"
            onKeyDown={(event) => {
              if (editor) return;
              if (hasCommandKey(event.nativeEvent) && event.key.toLowerCase() === "c") {
                event.preventDefault();
                copySelection();
              } else if (event.key === "Enter" && event.shiftKey && cell) {
                event.preventDefault();
                setViewer(cell);
              } else if ((event.key === "F2" || event.key === "Enter") && cell && editing) {
                event.preventDefault();
                startEdit(cell[0], cell[1]);
              }
            }}
          >
            <div style={{ width: totalWidth, minWidth: "100%" }}>
              {/* Column names. */}
              <div className="sticky top-0 z-20 flex h-7 border-b bg-sidebar font-sans text-xs font-medium">
                <div className="sticky left-0 z-10 shrink-0 border-r bg-sidebar" style={{ width: numberWidth }} />
                {headers.map((header) => {
                  const column = result.columns[Number(header.column.id)];
                  const order = sort?.order?.column === column.name ? sort.order : null;
                  return (
                    <div
                      key={header.id}
                      className="relative flex shrink-0 items-center border-r"
                      style={{ width: header.getSize() }}
                    >
                      <button
                        type="button"
                        disabled={!sort || sort.disabled}
                        title={`${column.typeName}${sort ? ` – ${t("data.sort_hint")}` : ""}`}
                        onClick={() => sort?.onSort(column.name)}
                        className="flex h-full min-w-0 flex-1 items-center gap-1 px-2 text-left enabled:hover:bg-accent/60"
                      >
                        <span className="truncate">{column.name}</span>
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
                  const row = rows.get(index);
                  const rowSelected = selected.has(index);
                  const state = row?.state ?? "loaded";
                  return (
                    <div
                      key={item.key}
                      className={cn(
                        "absolute left-0 flex w-full border-b border-border/60",
                        state === "deleted" && "bg-destructive/12 text-muted-foreground line-through",
                        state === "new" && "bg-success/10",
                        rowSelected ? "bg-primary/15" : state === "loaded" && index % 2 === 1 && "bg-muted/30",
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
                          "sticky left-0 z-10 flex shrink-0 cursor-default items-center justify-end border-r px-2 font-sans text-[11px] text-muted-foreground tabular-nums no-underline",
                          rowSelected ? "bg-primary/25 text-foreground" : "bg-sidebar",
                        )}
                        style={{ width: numberWidth }}
                      >
                        {state === "new" ? "+" : firstRowNumber + index}
                      </div>
                      {headers.map((header) => {
                        const column = Number(header.column.id);
                        const value = row?.cells[column];
                        const isCell = cell?.[0] === index && cell[1] === column;
                        const isDefault = row?.defaults?.includes(column) ?? false;
                        const changed = row?.changed?.includes(column) ?? false;
                        const editingHere = editor?.row === index && editor.column === column;
                        return (
                          <div
                            key={header.id}
                            onMouseDown={(event) => {
                              if (event.button === 0 && !editingHere) selectCell(index, column, event);
                            }}
                            onDoubleClick={() => startEdit(index, column)}
                            onContextMenu={() => {
                              if (!selected.has(index)) selectCell(index, column);
                            }}
                            className={cn(
                              "flex shrink-0 items-center overflow-hidden border-r border-border/60 whitespace-pre",
                              editingHere ? "p-0" : "px-2",
                              result.numeric[column] && "justify-end tabular-nums",
                              changed && "bg-warning/20",
                              isCell && !editingHere && "bg-primary/20 outline-1 -outline-offset-1 outline-primary",
                            )}
                            style={{ width: header.getSize() }}
                          >
                            {editingHere ? (
                              <input
                                autoFocus
                                value={editor.text}
                                spellCheck={false}
                                onChange={(e) => setEditor({ ...editor, text: e.target.value })}
                                onBlur={() => finishEdit(true)}
                                onKeyDown={(e) => {
                                  e.stopPropagation();
                                  if (e.key === "Enter") finishEdit(true);
                                  else if (e.key === "Escape") finishEdit(false);
                                }}
                                className="h-full w-full bg-background px-2 font-mono text-[12px] outline-2 -outline-offset-2 outline-primary"
                              />
                            ) : row === undefined ? (
                              <span className="h-2 w-3/5 rounded bg-muted" />
                            ) : isDefault ? (
                              <span className="font-sans text-[11px] text-null italic">DEFAULT</span>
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
          <ContextMenuItem disabled={!cell} onSelect={() => cell && setViewer(cell)}>
            {t("cell.open")}
            <ContextMenuShortcut>{shortcutLabel("Shift+Enter")}</ContextMenuShortcut>
          </ContextMenuItem>
          <ContextMenuSeparator />
          {editing && (
            <>
              <ContextMenuItem
                disabled={!editing.enabled || !cell}
                onSelect={() => cell && startEdit(cell[0], cell[1])}
              >
                {t("edit.edit_value")}
                <ContextMenuShortcut>F2</ContextMenuShortcut>
              </ContextMenuItem>
              <ContextMenuItem
                disabled={!editing.enabled || !cell || menuValues?.state === "deleted"}
                onSelect={() => cell && editing.setNull(cell[0], cell[1])}
              >
                {t("edit.set_null")}
              </ContextMenuItem>
              {menuValues?.state === "new" && (
                <ContextMenuItem
                  disabled={!editing.enabled || !cell}
                  onSelect={() => cell && editing.setDefault(cell[0], cell[1])}
                >
                  {t("edit.set_default")}
                </ContextMenuItem>
              )}
              {menuChanged && (
                <ContextMenuItem
                  disabled={!editing.enabled}
                  onSelect={() => cell && editing.setDefault(cell[0], cell[1])}
                >
                  {t("edit.revert_value")}
                </ContextMenuItem>
              )}
              <ContextMenuItem
                disabled={!editing.enabled || menuRow === null}
                onSelect={() => {
                  const target = selected.size > 0 ? [...selected] : menuRow !== null ? [menuRow] : [];
                  editing.toggleDelete(target);
                  setSelected(new Set());
                }}
              >
                {menuValues?.state === "deleted" ? t("edit.restore_row") : t("edit.delete_row")}
              </ContextMenuItem>
              <ContextMenuSeparator />
            </>
          )}
          {onFilter && (
            <>
              <ContextMenuItem
                disabled={!cell || !loaded(cell[0]) || menuValues?.state !== "loaded"}
                onSelect={() => cell && onFilter(cell[0], cell[1], "equal")}
              >
                {t("data.filter_equal")}
              </ContextMenuItem>
              <ContextMenuItem
                disabled={!cell || !loaded(cell[0]) || menuValues?.state !== "loaded"}
                onSelect={() => cell && onFilter(cell[0], cell[1], "notEqual")}
              >
                {t("data.filter_not_equal")}
              </ContextMenuItem>
              <ContextMenuSeparator />
            </>
          )}
          <ContextMenuItem
            disabled={!cell || !loaded(cell[0])}
            onSelect={() => cell && copy({ kind: "cell", row: cell[0], column: cell[1] })}
          >
            {t("data.copy_value")}
            {copiesCell && <ContextMenuShortcut>{shortcutLabel("Ctrl+C")}</ContextMenuShortcut>}

          </ContextMenuItem>
          <ContextMenuItem
            disabled={menuRow === null || !loaded(menuRow)}
            onSelect={() => menuRow !== null && copy({ kind: "rows", rows: [menuRow] })}
          >
            {t("data.copy_row")}
          </ContextMenuItem>
          <ContextMenuItem
            disabled={selected.size === 0}
            onSelect={() => copy({ kind: "rows", rows: [...selected].filter(loaded).sort((a, b) => a - b) })}
          >
            {t("data.copy_selection")}
            {!copiesCell && selected.size > 0 && <ContextMenuShortcut>{shortcutLabel("Ctrl+C")}</ContextMenuShortcut>}

          </ContextMenuItem>
          <ContextMenuItem disabled={result.rowCount === 0} onSelect={() => copy({ kind: "all" })}>
            {t("data.copy_all")}
          </ContextMenuItem>
        </ContextMenuContent>
      </ContextMenu>
    </>
  );
}

/** Rows of a result, fetched in chunks as they come into view, and again
 *  when `version` changes. */
function useRows(id: number, count: number, version: number) {
  const chunks = useRef(new Map<number, Row[]>());
  const asked = useRef(new Set<number>());
  const [, setVersion] = useState(0);
  return useMemo(() => {
    // A new version: what was fetched is outdated, but shown until the
    // new rows arrive, so nothing flickers.
    const outdated = new Map(chunks.current);
    asked.current = new Set();
    const fresh = new Map<number, Row[]>();
    chunks.current = fresh;
    void version;
    return {
      get: (index: number): Row | undefined => {
        const chunk = Math.floor(index / CHUNK);
        return (fresh.get(chunk) ?? outdated.get(chunk))?.[index % CHUNK];
      },
      need: (first: number, last: number) => {
        if (count === 0) return;
        for (let chunk = Math.floor(first / CHUNK); chunk <= Math.floor(last / CHUNK); chunk++) {
          if (fresh.has(chunk) || asked.current.has(chunk)) continue;
          asked.current.add(chunk);
          resultsApi.rows(id, chunk * CHUNK, CHUNK).then(
            (rows) => {
              fresh.set(chunk, rows);
              setVersion((v) => v + 1);
            },
            (error) => {
              asked.current.delete(chunk);
              showError(error);
            },
          );
        }
      },
    };
  }, [id, count, version]);
}
