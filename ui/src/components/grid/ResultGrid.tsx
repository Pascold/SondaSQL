import {
  getCoreRowModel,
  useReactTable,
  type ColumnDef,
  type ColumnSizingState,
  type VisibilityState,
} from "@tanstack/react-table";
import { useVirtualizer } from "@tanstack/react-virtual";
import { ArrowDown, ArrowUp, ChevronDown, ChevronUp, Link2, X } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuShortcut,
  ContextMenuSub,
  ContextMenuSubContent,
  ContextMenuSubTrigger,
  ContextMenuTrigger,
} from "@/components/ui/context-menu";
import { useI18n } from "@/lib/i18n";
import { commandOf, eventKeys, keysLabel, useKeysLabel, withKeys } from "@/lib/keymap";
import {
  resultsApi,
  type CopyFormat,
  type CopyTarget,
  type CopyWhat,
  type FindResult,
  type ForeignKeyInfo,
  type GridCell,
  type ResultInfo,
  type Row,
  type Selection,
  type Summary,
} from "@/lib/results";
import { cn } from "@/lib/utils";
import type { SortOrder } from "@/lib/worker";
import { showError } from "@/stores/app";

import { CellViewer } from "./CellViewer";
import { ColumnsDialog } from "./ColumnsDialog";
import { FindBar } from "./FindBar";
import { loadLayout, moveColumn, saveLayout, type ColumnLayout } from "./gridLayout";

/** What Copy as offers, in its order. */
const COPY_FORMATS: CopyFormat[] = ["tsv", "csv", "json", "markdown", "insert", "update", "inList"];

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
  /** Pasted text from (row, columns[0]) on; one value with `fill` goes into all of it. */
  paste?: (row: number, columns: number[], text: string, fill: Selection | null) => void;
  /** Copies of rows as new rows. */
  duplicate?: (rows: number[]) => void;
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
  /** Where the order and the hidden columns are kept, such as the table
   *  of a Data tab; without it they last as long as the grid. */
  layoutKey?: string;
  /** One row at a time, as a list of its columns and values. */
  record?: boolean;
  /** The table that Copy as INSERT and UPDATE name. */
  copyTarget?: CopyTarget | null;
  /** Foreign keys of the table and those that point at it: a row leads
   *  to the rows they join it to. */
  keys?: { foreign: ForeignKeyInfo[]; references: ForeignKeyInfo[]; follow: (key: ForeignKeyInfo, row: number, back: boolean) => void };
  /** A row of filters under the column names (Data tab), by column name. */
  columnFilters?: { values: Record<string, string>; onApply: (values: Record<string, string>) => void };
}

interface Editor {
  row: number;
  column: number;
  text: string;
}

/** A column name being dragged to another place. */
interface Drag {
  id: string;
  startX: number;
  moved: boolean;
  /** The column it goes before; `null` for the end. */
  before: string | null;
}

/** Rows of a result, drawn only where they are visible: tens of thousands
 *  of rows scroll smoothly. The parent gives it a new `key` per result. */
export function ResultGrid({ result, sort, firstRowNumber = 1, editing, onSelectRows, onFilter, layoutKey, record = false, copyTarget, columnFilters, keys }: Props) {
  const { t, tf } = useI18n();
  const scrollRef = useRef<HTMLDivElement>(null);
  const rowCount = editing?.rowCount ?? result.rowCount;
  const rows = useRows(result.id, rowCount, editing?.version ?? 0);

  // Selection: whole rows by their number, or one cell.
  const [selected, setSelected] = useState<Set<number>>(new Set());
  const [anchor, setAnchor] = useState<number | null>(null);
  const [cell, setCell] = useState<[number, number] | null>(null);
  // The other corner of a range of cells, from `cell` (Shift+click or a drag).
  const [rangeEnd, setRangeEnd] = useState<[number, number] | null>(null);
  const dragging = useRef(false);
  const [editor, setEditor] = useState<Editor | null>(null);
  // The cell shown in the cell window.
  const [viewer, setViewer] = useState<[number, number] | null>(null);

  useEffect(() => {
    const rows = selected.size > 0 ? [...selected].sort((a, b) => a - b) : cell ? [cell[0]] : [];
    onSelectRows?.(rows);
  }, [selected, cell, onSelectRows]);

  // Which columns show, in what order; kept for the table.
  const names = useMemo(() => result.columns.map((c) => c.name), [result]);
  const [layout, setLayoutState] = useState<ColumnLayout>(() => loadLayout(layoutKey, names));
  const setLayout = (next: ColumnLayout) => {
    setLayoutState(next);
    saveLayout(layoutKey, names, next);
  };
  const [columnsOpen, setColumnsOpen] = useState(false);
  const visibility = useMemo<VisibilityState>(
    () => Object.fromEntries([...layout.hidden].map((id) => [id, false])),
    [layout.hidden],
  );

  const clickRow = (row: number, event: React.MouseEvent) => {
    setCell(null);
    setRangeEnd(null);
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
    // Shift+click on a cell: the range from the selected cell.
    if (event?.shiftKey && cell && !command) {
      extendTo(row, column);
      return;
    }
    setRangeEnd(null);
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

  /** The other corner of a range from the selected cell; the rows of the
   *  range are selected too. */
  const extendTo = (row: number, column: number) => {
    if (!cell) return;
    setRangeEnd(row === cell[0] && column === cell[1] ? null : [row, column]);
    const next = new Set<number>();
    for (let i = Math.min(cell[0], row); i <= Math.max(cell[0], row); i++) next.add(i);
    setSelected(next);
  };

  /** One row with a selected cell copies the cell; more rows, or rows
   *  picked by their numbers, copy the rows. */
  const copiesCell = cell !== null && selected.size <= 1 && rangeEnd === null;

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
    const chosen = selectionOf();
    if (range && chosen) {
      copyAs("cells");
    } else if (copiesCell) {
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
    state: { columnSizing: sizing, columnOrder: layout.order, columnVisibility: visibility },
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
      selectCell(row, Number(layout.order.find((id) => !layout.hidden.has(id)) ?? 0));
    }
    previousCount.current = rowCount;
  }, [rowCount]);

  const numberWidth = Math.max(44, String(firstRowNumber + rowCount).length * 8 + 20);
  const headers = table.getHeaderGroups()[0].headers;
  const totalWidth = numberWidth + table.getTotalSize();
  /** The indexes of the shown columns, in their order. */
  const shown = headers.map((header) => Number(header.column.id));

  // ---- A range of cells and what is selected ----
  const range = useMemo(() => {
    if (!cell || !rangeEnd) return null;
    const a = shown.indexOf(cell[1]);
    const b = shown.indexOf(rangeEnd[1]);
    if (a < 0 || b < 0) return null;
    return {
      top: Math.min(cell[0], rangeEnd[0]),
      bottom: Math.max(cell[0], rangeEnd[0]),
      columns: new Set(shown.slice(Math.min(a, b), Math.max(a, b) + 1)),
      left: Math.min(a, b),
      right: Math.max(a, b),
    };
    // `shown` follows `shownKey`.
  }, [cell, rangeEnd, shown.join(",")]);
  const inRange = (row: number, column: number) =>
    range !== null && row >= range.top && row <= range.bottom && range.columns.has(column);

  /** The selected cells: the range, the selected rows with every shown
   *  column, or the one cell. */
  function selectionOf(): Selection | null {
    if (range) {
      const rows = Array.from({ length: range.bottom - range.top + 1 }, (_, i) => range.top + i);
      return { rows, columns: shown.slice(range.left, range.right + 1) };
    }
    if (selected.size > 1 || (selected.size > 0 && !cell)) {
      return { rows: [...selected].sort((a, b) => a - b), columns: shown };
    }
    if (cell) return { rows: [cell[0]], columns: [cell[1]] };
    return null;
  }

  const copyAs = (format: CopyFormat) => {
    const chosen = selectionOf();
    if (!chosen) return;
    const target = copyTarget ?? { driver: "", database: null, table: "table_name", key: [] };
    resultsApi
      .copyAs(result.id, chosen, format, target)
      .then((text) => navigator.clipboard.writeText(text))
      .catch(showError);
  };

  // Count, sum, average, smallest and largest of the selected cells.
  const [summary, setSummary] = useState<Summary | null>(null);
  const selectionKey = (() => {
    const chosen = selectionOf();
    if (!chosen) return "";
    const rows = chosen.rows;
    return `${rows.length}:${rows[0]}:${rows[rows.length - 1]}:${rows.length > 2 ? rows.join(",") : ""}|${chosen.columns.join(",")}`;
  })();
  useEffect(() => {
    const chosen = selectionOf();
    if (!chosen || chosen.rows.length * chosen.columns.length < 2) {
      setSummary(null);
      return;
    }
    const timer = setTimeout(() => {
      resultsApi.summary(result.id, chosen).then(setSummary, () => setSummary(null));
    }, 120);
    return () => clearTimeout(timer);
  }, [selectionKey, result.id, editing?.version]);

  /** Pastes `text` at the selected cell (or range, or first selected row). */
  const pasteText = (text: string) => {
    if (!editing?.enabled || !editing.paste || !text) return;
    const top = range ? range.top : cell ? cell[0] : selected.size > 0 ? Math.min(...selected) : null;
    if (top === null) return;
    const from = range ? range.left : cell ? Math.max(0, shown.indexOf(cell[1])) : 0;
    const fill = range ? selectionOf() : null;
    editing.paste(top, shown.slice(from), text, fill);
  };
  const pasteFromClipboard = () => {
    navigator.clipboard.readText().then(pasteText, showError);
  };
  const duplicateRows = () => {
    if (!editing?.enabled || !editing.duplicate) return;
    const rowsToCopy = selected.size > 0 ? [...selected].sort((a, b) => a - b) : cell ? [cell[0]] : [];
    if (rowsToCopy.length > 0) editing.duplicate(rowsToCopy);
  };

  // ---- Finding text (Ctrl+F) ----
  const [finding, setFinding] = useState(false);
  const [needle, setNeedle] = useState("");
  const [found, setFound] = useState<FindResult | null>(null);
  const [focusKey, setFocusKey] = useState(0);
  const lowerNeedle = finding ? needle.toLowerCase() : "";
  const shownKey = shown.join(",");

  /** Selects a found cell and scrolls to it. */
  const goTo = (at: GridCell) => {
    const column = shown[at.column];
    if (column === undefined) return;
    selectCell(at.row, column);
    if (!record) virtualizer.scrollToIndex(at.row, { align: "auto" });
    const scroller = scrollRef.current;
    if (!scroller || record) return;
    let left = numberWidth;
    for (const header of headers.slice(0, at.column)) left += header.getSize();
    const width = headers[at.column]?.getSize() ?? 0;
    if (left - numberWidth < scroller.scrollLeft) scroller.scrollLeft = left - numberWidth;
    else if (left + width > scroller.scrollLeft + scroller.clientWidth) scroller.scrollLeft = left + width - scroller.clientWidth;
  };

  /** Where the next search starts: the selected cell among the shown. */
  const findFrom = (): GridCell | null => {
    if (!cell) return null;
    const place = shown.indexOf(cell[1]);
    return place < 0 ? null : { row: cell[0], column: place };
  };

  const findNext = (backwards: boolean) => {
    if (!needle) return;
    resultsApi.find(result.id, needle, shown, findFrom(), backwards).then((answer) => {
      setFound(answer);
      if (answer.found) goTo(answer.found);
    }, showError);
  };

  // While typing: the first match from the top, a moment after the last key.
  // Opening the bar again with the same text keeps the shown match.
  const searched = useRef("");
  useEffect(() => {
    if (!finding) return;
    const query = `${result.id}/${shownKey}/${needle}`;
    if (query === searched.current) return;
    searched.current = query;
    if (!needle) {
      setFound(null);
      return;
    }
    const timer = setTimeout(() => {
      resultsApi.find(result.id, needle, shown, null, false).then((answer) => {
        setFound(answer);
        if (answer.found) goTo(answer.found);
      }, showError);
    }, 150);
    return () => clearTimeout(timer);
    // `shown` and `goTo` follow `shownKey` and the result.
  }, [finding, needle, result.id, shownKey]);

  // Changed rows count again; the shown match stays.
  useEffect(() => {
    if (!finding || !needle) return;
    resultsApi.find(result.id, needle, shown, null, false).then(
      (answer) => setFound((old) => (old ? { ...old, count: answer.count, number: Math.min(old.number, answer.count) } : answer)),
      () => {},
    );
  }, [editing?.version]);

  const openFind = () => {
    setFinding(true);
    setFocusKey((k) => k + 1);
  };
  const closeFind = () => {
    setFinding(false);
    scrollRef.current?.focus();
  };

  /** True if the text of a cell holds what is searched. */
  const matches = (value: string | null | undefined) => lowerNeedle !== "" && value != null && value.toLowerCase().includes(lowerNeedle);

  // ---- Moving columns by their names ----
  const [drag, setDrag] = useState<Drag | null>(null);
  const headerCells = useRef(new Map<string, HTMLDivElement>());
  const dragged = useRef(false);

  const dragTo = (x: number): string | null => {
    for (const header of headers) {
      const element = headerCells.current.get(header.column.id);
      if (!element) continue;
      const box = element.getBoundingClientRect();
      if (x < box.left + box.width / 2) return header.column.id;
    }
    return null;
  };

  const hideColumn = (column: number) => {
    const id = String(column);
    if (headers.length <= 1) return;
    setLayout({ ...layout, hidden: new Set([...layout.hidden, id]) });
    if (cell?.[1] === column) setCell(null);
  };

  // The right-click menu of a column name.
  const [menuColumn, setMenuColumn] = useState<number | null>(null);

  const findKeys = useKeysLabel("grid.find");
  const duplicateKeys = useKeysLabel("grid.duplicate");
  const editKeys = useKeysLabel("grid.edit");
  const pasteKeys = keysLabel("mod+v");
  const viewCellKeys = useKeysLabel("grid.view_cell");
  const copyKeys = useKeysLabel("grid.copy");
  const recordNextKeys = useKeysLabel("grid.record_next");
  const recordPreviousKeys = useKeysLabel("grid.record_previous");

  // ---- One row as a list (record view) ----
  const recordRow = Math.min(Math.max(cell?.[0] ?? anchor ?? 0, 0), Math.max(rowCount - 1, 0));
  useEffect(() => {
    if (record && rowCount > 0) rows.need(recordRow, recordRow);
  }, [record, rows, recordRow, rowCount]);
  // The toggle keeps the focus, so PageDown and PageUp would go nowhere.
  const shownRecord = useRef(record);
  useEffect(() => {
    if (shownRecord.current === record) return;
    shownRecord.current = record;
    scrollRef.current?.focus({ preventScroll: true });
  }, [record]);
  const showRecord = (row: number) => {
    if (row < 0 || row >= rowCount) return;
    const column = cell?.[1] ?? shown[0] ?? 0;
    setSelected(new Set([row]));
    setAnchor(row);
    setCell([row, column]);
  };

  const menuRow = cell?.[0] ?? anchor;
  const menuValues = menuRow !== null ? rows.get(menuRow) : undefined;
  const menuChanged = cell !== null && (menuValues?.changed?.includes(cell[1]) ?? false);

  /** A cell's value as the grid and the record view show it. */
  const valueOf = (row: Row | undefined, column: number, editingHere: boolean, wrap = false) => {
    const value = row?.cells[column];
    const isDefault = row?.defaults?.includes(column) ?? false;
    if (editingHere && editor) {
      return (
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
      );
    }
    if (row === undefined) return <span className="h-2 w-3/5 rounded bg-muted" />;
    if (isDefault) return <span className="font-sans text-[11px] text-null italic">DEFAULT</span>;
    if (value === null || value === undefined) return <span className="font-sans text-[11px] text-null italic">NULL</span>;
    return <span className={wrap ? "break-all whitespace-pre-wrap" : "truncate"}>{value}</span>;
  };

  const record_ = record ? rows.get(recordRow) : undefined;

  /** The first foreign key a column belongs to. */
  const keyOf = (name: string) => keys?.foreign.find((key) => key.columns.some((c) => c.toLowerCase() === name.toLowerCase()));
  /** "table (column, …)", without the database when it is this one. */
  const keyName = (key: ForeignKeyInfo, columns = key.referencedColumns) => `${key.referencedTable} (${columns.join(", ")})`;
  const menuColumnName = cell ? result.columns[cell[1]]?.name : undefined;
  const menuKeys = menuColumnName
    ? (keys?.foreign ?? []).filter((key) => key.columns.some((c) => c.toLowerCase() === menuColumnName.toLowerCase()))
    : [];

  return (
    <div className="relative flex h-full flex-col">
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
      <ColumnsDialog
        open={columnsOpen}
        columns={result.columns}
        layout={layout}
        onChange={setLayout}
        onClose={() => {
          setColumnsOpen(false);
          scrollRef.current?.focus();
        }}
      />
      {finding && (
        <FindBar text={needle} found={found} focusKey={focusKey} onText={setNeedle} onNext={findNext} onClose={closeFind} />
      )}
      <ContextMenu>
        <ContextMenuTrigger asChild>
          <div
            ref={scrollRef}
            tabIndex={0}
            className="relative min-h-0 flex-1 overflow-auto font-mono text-[12px] outline-none"
            onPaste={(event) => {
              if (editor || !editing) return;
              event.preventDefault();
              pasteText(event.clipboardData.getData("text/plain"));
            }}
            onMouseUp={() => (dragging.current = false)}
            onKeyDown={(event) => {
              if (editor) return;
              const keys = eventKeys(event.nativeEvent);
              const command = commandOf(keys, "grid");
              if (command === "grid.copy") {
                event.preventDefault();
                copySelection();
              } else if (command === "grid.find") {
                event.preventDefault();
                openFind();
              } else if (command === "grid.find_next" || command === "grid.find_previous") {
                event.preventDefault();
                if (needle) {
                  setFinding(true);
                  findNext(command === "grid.find_previous");
                } else openFind();
              } else if (event.key === "Escape" && finding) {
                event.preventDefault();
                closeFind();
              } else if (command === "grid.duplicate" && editing) {
                event.preventDefault();
                duplicateRows();
              } else if (event.key === "Escape" && rangeEnd) {
                event.preventDefault();
                setRangeEnd(null);
              } else if (command === "grid.view_cell" && cell) {
                event.preventDefault();
                setViewer(cell);
              } else if ((command === "grid.edit" || keys === "enter") && cell && editing) {
                event.preventDefault();
                startEdit(cell[0], cell[1]);
              } else if (record && (command === "grid.record_next" || command === "grid.record_previous")) {
                event.preventDefault();
                showRecord(recordRow + (command === "grid.record_next" ? 1 : -1));
              }
            }}
          >
            {record ? (
              <div className="min-w-full font-sans">
                {/* The row shown, and the way to the others. */}
                <div className="sticky top-0 z-20 flex h-7 items-center gap-1 border-b bg-sidebar px-2 text-xs">
                  <button
                    type="button"
                    title={withKeys(t("grid.record_previous"), recordPreviousKeys)}
                    disabled={recordRow <= 0}
                    onClick={() => showRecord(recordRow - 1)}
                    className="grid size-6 place-items-center rounded-sm text-muted-foreground hover:bg-accent hover:text-foreground disabled:opacity-40"
                  >
                    <ChevronUp className="size-3.5" />
                  </button>
                  <button
                    type="button"
                    title={withKeys(t("grid.record_next"), recordNextKeys)}
                    disabled={recordRow >= rowCount - 1}
                    onClick={() => showRecord(recordRow + 1)}
                    className="grid size-6 place-items-center rounded-sm text-muted-foreground hover:bg-accent hover:text-foreground disabled:opacity-40"
                  >
                    <ChevronDown className="size-3.5" />
                  </button>
                  <span className="text-muted-foreground tabular-nums">
                    {rowCount === 0
                      ? t("data.no_rows")
                      : record_?.state === "new"
                        ? tf("grid.record_new", { count: rowCount })
                        : tf("grid.record_of", { number: firstRowNumber + recordRow, count: rowCount })}
                  </span>
                  {record_?.state === "deleted" && <span className="ml-2 text-destructive">{t("grid.record_deleted")}</span>}
                </div>
                {rowCount > 0 && (
                  <div className={cn("grid grid-cols-[minmax(8rem,max-content)_1fr]", record_?.state === "deleted" && "text-muted-foreground line-through")}>
                    {shown.map((column) => {
                      const info = result.columns[column];
                      const isCell = cell?.[0] === recordRow && cell[1] === column;
                      const editingHere = editor?.row === recordRow && editor.column === column;
                      const changed = record_?.changed?.includes(column) ?? false;
                      return (
                        <div key={column} className="contents">
                          <div
                            className="flex min-h-7 items-center gap-2 border-r border-b border-border/60 bg-sidebar px-2 text-xs"
                            title={info.typeName}
                          >
                            <span className="font-medium">{info.name}</span>
                            <span className="text-[11px] text-muted-foreground">{info.typeName}</span>
                          </div>
                          <div
                            onMouseDown={(event) => {
                              if (event.button === 0 && !editingHere) selectCell(recordRow, column);
                            }}
                            onDoubleClick={() => startEdit(recordRow, column)}
                            onContextMenu={() => {
                              setMenuColumn(null);
                              selectCell(recordRow, column);
                            }}
                            className={cn(
                              "flex min-h-7 items-center border-b border-border/60 font-mono text-[12px]",
                              editingHere ? "p-0" : "px-2 py-0.5",
                              changed && "bg-warning/20",
                              matches(record_?.cells[column]) && !isCell && "bg-highlight",
                              isCell && !editingHere && "bg-primary/20 outline-1 -outline-offset-1 outline-primary",
                            )}
                          >
                            {valueOf(record_, column, editingHere, true)}
                          </div>
                        </div>
                      );
                    })}
                  </div>
                )}
              </div>
            ) : (
              <div style={{ width: totalWidth, minWidth: "100%" }}>
                {/* Column names. */}
                <div className="sticky top-0 z-20 flex h-7 border-b bg-sidebar font-sans text-xs font-medium">
                  <div className="sticky left-0 z-10 shrink-0 border-r bg-sidebar" style={{ width: numberWidth }} />
                  {headers.map((header) => {
                    const index = Number(header.column.id);
                    const column = result.columns[index];
                    const order = sort?.order?.column === column.name ? sort.order : null;
                    const dropHere = drag?.moved && drag.before === header.column.id && drag.id !== header.column.id;
                    return (
                      <div
                        key={header.id}
                        ref={(element) => {
                          if (element) headerCells.current.set(header.column.id, element);
                          else headerCells.current.delete(header.column.id);
                        }}
                        className={cn("relative flex shrink-0 items-center border-r", drag?.moved && drag.id === header.column.id && "opacity-50")}
                        style={{ width: header.getSize() }}
                        onContextMenu={() => setMenuColumn(index)}
                      >
                        {dropHere && <span className="absolute inset-y-0 left-0 z-20 w-0.5 bg-primary" />}
                        <button
                          type="button"
                          aria-disabled={!sort || sort.disabled}
                          title={`${column.typeName}${keyOf(column.name) ? `\n→ ${keyName(keyOf(column.name)!)}` : ""}${sort ? ` – ${t("data.sort_hint")}` : ""}\n${t("grid.drag_hint")}`}
                          onPointerDown={(event) => {
                            if (event.button !== 0) return;
                            dragged.current = false;
                            setDrag({ id: header.column.id, startX: event.clientX, moved: false, before: null });
                          }}
                          onPointerMove={(event) => {
                            if (!drag || drag.id !== header.column.id) return;
                            const moved = drag.moved || Math.abs(event.clientX - drag.startX) > 5;
                            if (moved && !drag.moved) event.currentTarget.setPointerCapture(event.pointerId);
                            if (moved) setDrag({ ...drag, moved, before: dragTo(event.clientX) });
                          }}
                          onPointerUp={() => {
                            if (drag?.moved) {
                              dragged.current = true;
                              if (drag.before !== drag.id) setLayout({ ...layout, order: moveColumn(layout.order, drag.id, drag.before) });
                            }
                            setDrag(null);
                          }}
                          onPointerCancel={() => setDrag(null)}
                          onClick={() => {
                            // The end of a drag is no click.
                            if (dragged.current) {
                              dragged.current = false;
                              return;
                            }
                            if (sort && !sort.disabled) sort.onSort(column.name);
                          }}
                          className={cn(
                            "flex h-full min-w-0 flex-1 cursor-default items-center gap-1 px-2 text-left",
                            sort && !sort.disabled && "hover:bg-accent/60",
                          )}
                        >
                          <span className="truncate">{column.name}</span>
                          {keyOf(column.name) && (
                            <Link2 className="size-3 shrink-0 text-muted-foreground" aria-label={t("grid.key_column")} />
                          )}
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
                  {drag?.moved && drag.before === null && <span className="w-0.5 shrink-0 bg-primary" />}
                </div>
                {columnFilters && (
                  <FilterRow
                    headers={headers.map((header) => ({ id: header.id, name: result.columns[Number(header.column.id)].name, width: header.getSize() }))}
                    numberWidth={numberWidth}
                    values={columnFilters.values}
                    onApply={columnFilters.onApply}
                  />
                )}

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
                          // A range marks its cells, not whole rows.
                          rowSelected && !range ? "bg-primary/15" : state === "loaded" && index % 2 === 1 && "bg-muted/30",
                        )}
                        style={{ height: ROW_HEIGHT, transform: `translateY(${item.start}px)` }}
                      >
                        <div
                          onMouseDown={(event) => {
                            if (event.button === 0) clickRow(index, event);
                          }}
                          onContextMenu={() => {
                            setMenuColumn(null);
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
                          const isCell = cell?.[0] === index && cell[1] === column;
                          const changed = row?.changed?.includes(column) ?? false;
                          const editingHere = editor?.row === index && editor.column === column;
                          return (
                            <div
                              key={header.id}
                              onMouseDown={(event) => {
                                if (event.button !== 0 || editingHere) return;
                                selectCell(index, column, event);
                                dragging.current = !event.shiftKey && !event.ctrlKey && !event.metaKey;
                              }}
                              onMouseEnter={(event) => {
                                if (dragging.current && event.buttons === 1) extendTo(index, column);
                              }}
                              onDoubleClick={() => startEdit(index, column)}
                              onContextMenu={() => {
                                setMenuColumn(null);
                                if (!selected.has(index) && !inRange(index, column)) selectCell(index, column);
                              }}
                              className={cn(
                                "flex shrink-0 items-center overflow-hidden border-r border-border/60 whitespace-pre",
                                editingHere ? "p-0" : "px-2",
                                result.numeric[column] && "justify-end tabular-nums",
                                changed && "bg-warning/20",
                                matches(row?.cells[column]) && !isCell && "bg-highlight",
                                inRange(index, column) && !isCell && "bg-primary/25",
                                isCell && !editingHere && "bg-primary/20 outline-1 -outline-offset-1 outline-primary",
                              )}
                              style={{ width: header.getSize() }}
                            >
                              {valueOf(row, column, editingHere)}
                            </div>
                          );
                        })}
                      </div>
                    );
                  })}
                </div>
              </div>
            )}
          </div>
        </ContextMenuTrigger>
        <ContextMenuContent>
          {menuColumn !== null ? (
            <>
              <ContextMenuItem disabled={headers.length <= 1} onSelect={() => hideColumn(menuColumn)}>
                {tf("grid.hide_column", { column: result.columns[menuColumn]?.name ?? "" })}
              </ContextMenuItem>
              <ContextMenuItem disabled={layout.hidden.size === 0} onSelect={() => setLayout({ ...layout, hidden: new Set() })}>
                {t("grid.show_all")}
              </ContextMenuItem>
              <ContextMenuSeparator />
              <ContextMenuItem onSelect={() => setColumnsOpen(true)}>{t("grid.columns")}</ContextMenuItem>
              <ContextMenuItem onSelect={openFind}>
                {t("grid.find")}
                <ContextMenuShortcut>{findKeys}</ContextMenuShortcut>
              </ContextMenuItem>
            </>
          ) : (
            <>
              <ContextMenuItem disabled={!cell} onSelect={() => cell && setViewer(cell)}>
                {t("cell.open")}
                <ContextMenuShortcut>{viewCellKeys}</ContextMenuShortcut>
              </ContextMenuItem>
              <ContextMenuSeparator />
              {editing && (
                <>
                  <ContextMenuItem
                    disabled={!editing.enabled || !cell}
                    onSelect={() => cell && startEdit(cell[0], cell[1])}
                  >
                    {t("edit.edit_value")}
                    {editKeys && <ContextMenuShortcut>{editKeys}</ContextMenuShortcut>}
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
                  <ContextMenuItem disabled={!editing.enabled || !editing.paste || (!cell && selected.size === 0)} onSelect={pasteFromClipboard}>
                    {t("grid.paste")}
                    <ContextMenuShortcut>{pasteKeys}</ContextMenuShortcut>
                  </ContextMenuItem>
                  <ContextMenuItem disabled={!editing.enabled || !editing.duplicate || menuRow === null} onSelect={duplicateRows}>
                    {t("grid.duplicate")}
                    {duplicateKeys && <ContextMenuShortcut>{duplicateKeys}</ContextMenuShortcut>}
                  </ContextMenuItem>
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
              {keys && menuRow !== null && (menuKeys.length > 0 || keys.references.length > 0) && (
                <>
                  {menuKeys.map((key) => (
                    <ContextMenuItem key={key.name} disabled={menuValues?.state === "deleted"} onSelect={() => keys.follow(key, menuRow, false)}>
                      {tf("grid.go_to_key", { table: keyName(key) })}
                    </ContextMenuItem>
                  ))}
                  {keys.references.length > 0 && (
                    <ContextMenuSub>
                      <ContextMenuSubTrigger disabled={menuValues?.state === "deleted"}>{t("grid.referring_rows")}</ContextMenuSubTrigger>
                      <ContextMenuSubContent className="max-w-md">
                        {keys.references.map((key) => (
                          <ContextMenuItem key={`${key.referencedDatabase}.${key.referencedTable}.${key.name}`} onSelect={() => keys.follow(key, menuRow, true)}>
                            {keyName(key, key.columns)}
                          </ContextMenuItem>
                        ))}
                      </ContextMenuSubContent>
                    </ContextMenuSub>
                  )}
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
                {copiesCell && copyKeys && <ContextMenuShortcut>{copyKeys}</ContextMenuShortcut>}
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
                {!copiesCell && selected.size > 0 && copyKeys && <ContextMenuShortcut>{copyKeys}</ContextMenuShortcut>}
              </ContextMenuItem>
              <ContextMenuItem disabled={result.rowCount === 0} onSelect={() => copy({ kind: "all" })}>
                {t("data.copy_all")}
              </ContextMenuItem>
              <ContextMenuSub>
                <ContextMenuSubTrigger disabled={!cell && selected.size === 0}>{t("grid.copy_as")}</ContextMenuSubTrigger>
                <ContextMenuSubContent>
                  {COPY_FORMATS.map((format) => (
                    <ContextMenuItem
                      key={format}
                      disabled={
                        (format === "update" && !(copyTarget && copyTarget.key.length > 0)) ||
                        ((format === "insert" || format === "update") && !copyTarget)
                      }
                      onSelect={() => copyAs(format)}
                    >
                      {t(`grid.copy_${format}`)}
                    </ContextMenuItem>
                  ))}
                </ContextMenuSubContent>
              </ContextMenuSub>
              <ContextMenuSeparator />
              <ContextMenuItem onSelect={openFind}>
                {t("grid.find")}
                <ContextMenuShortcut>{findKeys}</ContextMenuShortcut>
              </ContextMenuItem>
              <ContextMenuItem onSelect={() => setColumnsOpen(true)}>{t("grid.columns")}</ContextMenuItem>
            </>
          )}
        </ContextMenuContent>
      </ContextMenu>
      {summary && !record && (
        <div className="flex h-6 shrink-0 items-center justify-end gap-3 border-t bg-sidebar px-3 font-sans text-[11px] text-muted-foreground tabular-nums">
          <span>{tf("grid.summary_cells", { count: summary.cells })}</span>
          {summary.values !== summary.cells && <span>{tf("grid.summary_values", { count: summary.values })}</span>}
          {summary.sum !== null && (
            <>
              <span>{t("grid.summary_sum")} <span className="selectable text-foreground">{summary.sum}</span></span>
              <span>{t("grid.summary_average")} <span className="selectable text-foreground">{summary.average}</span></span>
              <span>{t("grid.summary_min")} <span className="selectable text-foreground">{summary.min}</span></span>
              <span>{t("grid.summary_max")} <span className="selectable text-foreground">{summary.max}</span></span>
            </>
          )}
        </div>
      )}
    </div>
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

/** Filters typed under the column names: Enter filters the rows by all of
 *  them, Esc clears the one in the field. */
function FilterRow(props: {
  headers: { id: string; name: string; width: number }[];
  numberWidth: number;
  values: Record<string, string>;
  onApply: (values: Record<string, string>) => void;
}) {
  const { t } = useI18n();
  const [draft, setDraft] = useState(props.values);
  useEffect(() => setDraft(props.values), [props.values]);
  const any = Object.values(props.values).some((v) => v.trim() !== "");
  return (
    <div className="sticky top-7 z-20 flex h-7 border-b bg-sidebar font-sans text-xs">
      <div className="sticky left-0 z-10 flex shrink-0 items-center justify-center border-r bg-sidebar" style={{ width: props.numberWidth }}>
        {any && (
          <button
            type="button"
            title={t("grid.filters_clear")}
            aria-label={t("grid.filters_clear")}
            onClick={() => props.onApply({})}
            className="grid size-5 place-items-center rounded-sm text-muted-foreground hover:bg-accent hover:text-foreground"
          >
            <X className="size-3.5" />
          </button>
        )}
      </div>
      {props.headers.map((header) => {
        const value = draft[header.name] ?? "";
        const active = (props.values[header.name] ?? "").trim() !== "";
        return (
          <div key={header.id} className="flex shrink-0 items-center border-r px-0.5" style={{ width: header.width }}>
            <input
              value={value}
              spellCheck={false}
              placeholder={t("grid.filter_placeholder")}
              title={t("grid.filter_hint")}
              aria-label={`${t("grid.filter_placeholder")}: ${header.name}`}
              onChange={(e) => setDraft({ ...draft, [header.name]: e.target.value })}
              onKeyDown={(e) => {
                e.stopPropagation();
                if (e.key === "Enter") props.onApply(draft);
                else if (e.key === "Escape") {
                  const next = { ...draft, [header.name]: "" };
                  setDraft(next);
                  props.onApply(next);
                }
              }}
              className={cn(
                "h-5.5 w-full min-w-0 rounded-sm bg-transparent px-1.5 font-mono text-[11px] outline-none placeholder:text-muted-foreground/50 focus:bg-background focus:ring-1 focus:ring-primary",
                active && "bg-primary/10 text-foreground",
              )}
            />
          </div>
        );
      })}
    </div>
  );
}
