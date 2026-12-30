import { Loader2 } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { designApi, newColumn, newTable, type ColumnDesign, type TableDesign } from "@/lib/design";
import { useI18n } from "@/lib/i18n";
import { csvApi, type CsvPreview, type ImportFile } from "@/lib/imports";
import { cn } from "@/lib/utils";

/** A column of the file and what it becomes. */
interface NewColumn {
  design: ColumnDesign;
  include: boolean;
  /** Changed by hand: a new guess keeps these. */
  named: boolean;
  typed: boolean;
}

/** `new`: a column that counts; `none`: no key; else the number of a column. */
type Key = "new" | "none" | number;

export interface NewTable {
  name: string;
  setName: (name: string) => void;
  columns: NewColumn[] | null;
  change: (at: number, change: Partial<Omit<NewColumn, "design">> & { design?: Partial<ColumnDesign> }) => void;
  key: Key;
  setKey: (key: Key) => void;
  /** The name of the column that counts. */
  counter: string;
  types: string[];
  /** The types come from this many rows, not from the whole file. */
  partOf: number | null;
  guessing: boolean;
  error: string | null;
  /** The table to make, and the table column of each one of the file. */
  design: () => TableDesign;
  mapping: (string | null)[];
}

/** A name for a table from that of a file, or of its sheet if it has more
 *  than one. */
function nameFor(file: ImportFile, preview: CsvPreview | null): string {
  const sheet = preview && preview.sheets.length > 1 ? preview.format.sheet : null;
  const name = (sheet ?? file.name.replace(/(\.[a-z]{2,4})?\.[a-z0-9]{1,5}$/i, ""))
    .trim()
    .replace(/[^\p{L}\p{N}_$]+/gu, "_")
    .replace(/^_+|_+$/g, "");
  return [...name].slice(0, 30).join("") || "table_1";
}

/** Proposes a table for the rows of `file` and keeps what is changed of it. */
export function useNewTable(
  active: boolean,
  driver: string | undefined,
  file: ImportFile | null,
  preview: CsvPreview | null,
  emptyAsNull: boolean,
  nullText: string,
): NewTable {
  const [name, setName] = useState<string | null>(null);
  const [columns, setColumns] = useState<NewColumn[] | null>(null);
  const [key, setKey] = useState<Key | null>(null);
  const [guessedKey, setGuessedKey] = useState<number | null>(null);
  const [partOf, setPartOf] = useState<number | null>(null);
  const [guessing, setGuessing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [types, setTypes] = useState<string[]>([]);

  useEffect(() => {
    if (active && driver) designApi.choices(driver).then((c) => setTypes(c.types), () => setTypes([]));
  }, [active, driver]);

  // What was changed by hand holds for the same columns only.
  const path = file?.path;
  const format = preview?.format;
  const shape = JSON.stringify([path, format?.sheet, format?.header, preview?.columns, preview?.header]);
  const shapeNow = useRef("");
  const pathNow = useRef<string | undefined>(undefined);
  const readable = active && !!driver && !!path && !!preview && !preview.decodeError && preview.columns > 0;
  useEffect(() => {
    if (pathNow.current !== path) {
      pathNow.current = path;
      setName(null);
    }
    if (shapeNow.current !== shape) {
      shapeNow.current = shape;
      setColumns(null);
      setKey(null);
    }
    setError(null);
    setGuessing(readable);
    if (!readable) return;
    let live = true;
    const later = window.setTimeout(() => {
      csvApi
        .guess(path, driver, { format: preview.format, columns: preview.columns, emptyAsNull, nullText })
        .then((guess) => {
          if (!live) return;
          setColumns((now) =>
            guess.columns.map((design, at) => {
              const old = now?.length === guess.columns.length ? now[at] : undefined;
              return {
                design: {
                  ...design,
                  ...(old?.named ? { name: old.design.name } : {}),
                  ...(old?.typed ? { dataType: old.design.dataType, length: old.design.length } : {}),
                },
                include: old?.include ?? true,
                named: old?.named ?? false,
                typed: old?.typed ?? false,
              };
            }),
          );
          setGuessedKey(guess.key);
          setPartOf(guess.complete ? null : guess.rows);
        })
        .catch((e) => live && setError(String(e)))
        .finally(() => live && setGuessing(false));
    }, 250);
    return () => {
      live = false;
      window.clearTimeout(later);
    };
  }, [readable, driver, shape, JSON.stringify(format), emptyAsNull, nullText]);

  const taken = new Set(columns?.filter((c) => c.include).map((c) => c.design.name.trim().toLowerCase()));
  const counter = ["id", "row_id", "row_id_2", "row_id_3"].find((n) => !taken.has(n)) ?? "row_id_4";
  const wanted = key ?? guessedKey ?? "new";
  const used: Key = typeof wanted === "number" && !columns?.[wanted]?.include ? "new" : wanted;
  const shownName = name ?? (file ? nameFor(file, preview) : "");

  const design = (): TableDesign => {
    const base = newTable();
    const kept = (columns ?? []).flatMap((c, at) =>
      c.include ? [{ ...c.design, name: c.design.name.trim(), nullable: at !== used }] : [],
    );
    const id = { ...newColumn(), name: counter, dataType: "integer", nullable: false, autoIncrement: true };
    const primary = used === "new" ? counter : used === "none" ? null : columns![used].design.name.trim();
    return {
      ...base,
      name: shownName.trim(),
      columns: used === "new" ? [id, ...kept] : kept,
      indexes: primary === null ? [] : [{ ...base.indexes[0], columns: [{ name: primary, length: "", descending: false }] }],
    };
  };

  return {
    name: shownName,
    setName,
    columns,
    change: (at, change) =>
      setColumns(
        (now) =>
          now?.map((c, k) => (k === at ? { ...c, ...change, design: { ...c.design, ...change.design } } : c)) ?? null,
      ),
    key: used,
    setKey,
    counter,
    types,
    partOf,
    guessing,
    error,
    design,
    mapping: columns?.map((c) => (c.include ? c.design.name.trim() : null)) ?? [],
  };
}

/** The name of the new table and its key. */
export function NewTableOptions({ table, exists }: { table: NewTable; exists: boolean }) {
  const { t, tf } = useI18n();
  return (
    <div className="grid grid-cols-2 gap-4">
      <div className="flex min-w-0 flex-col gap-1">
        <Label htmlFor="new-table-name" className="text-xs text-muted-foreground">
          {t("csv.new_name")}
        </Label>
        <Input
          id="new-table-name"
          className="h-8 font-mono"
          aria-invalid={exists}
          value={table.name}
          onChange={(e) => table.setName(e.target.value)}
        />
        {exists && <p className="text-xs text-destructive">{t("csv.name_taken")}</p>}
      </div>
      <div className="flex min-w-0 flex-col gap-1">
        <Label className="text-xs text-muted-foreground">{t("csv.key")}</Label>
        <Select
          value={String(table.key)}
          onValueChange={(v) => table.setKey(v === "new" || v === "none" ? v : Number(v))}
          disabled={!table.columns}
        >
          <SelectTrigger size="sm" className="w-full" aria-label={t("csv.key")}>
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value="new">{tf("csv.key_new", { name: table.counter })}</SelectItem>
            {table.columns?.map(
              (c, at) =>
                c.include && (
                  <SelectItem key={at} value={String(at)}>
                    {c.design.name || tf("csv.column", { number: at + 1 })}
                  </SelectItem>
                ),
            )}
            <SelectItem value="none">{t("csv.key_none")}</SelectItem>
          </SelectContent>
        </Select>
      </div>
      <p className="col-span-2 flex items-center gap-1.5 text-xs text-muted-foreground">
        {table.guessing && <Loader2 className="size-3.5 animate-spin" />}
        {table.guessing
          ? t("csv.guessing")
          : table.partOf !== null
            ? tf("csv.guessed_part", { rows: table.partOf })
            : table.columns
              ? t("csv.guessed")
              : ""}
      </p>
      <datalist id="new-table-types">
        {table.types.map((type) => (
          <option key={type} value={type} />
        ))}
      </datalist>
    </div>
  );
}

/** The name and type of the new column for one of the file. */
export function NewColumnHead({ table, at }: { table: NewTable; at: number }) {
  const { t } = useI18n();
  const column = table.columns?.[at];
  if (!column) return <div className="h-15" />;
  const cell = "h-7 rounded-sm px-1.5 font-mono text-xs";
  return (
    <div className="flex flex-col gap-1">
      <div className="flex items-center gap-1.5">
        <Checkbox
          aria-label={t("csv.import_column")}
          title={t("csv.import_column")}
          checked={column.include}
          onCheckedChange={(v) => table.change(at, { include: v === true })}
        />
        <Input
          className={cell}
          aria-label={t("csv.column_name")}
          value={column.design.name}
          disabled={!column.include}
          onChange={(e) => table.change(at, { named: true, design: { name: e.target.value } })}
        />
      </div>
      <div className={cn("flex items-center gap-1 pl-5.5", !column.include && "opacity-50")}>
        <Input
          className={cn(cell, "min-w-24")}
          list="new-table-types"
          aria-label={t("csv.column_type")}
          value={column.design.dataType}
          disabled={!column.include}
          onChange={(e) => table.change(at, { typed: true, design: { dataType: e.target.value.toLowerCase() } })}
        />
        <Input
          className={cn(cell, "w-14 shrink-0")}
          aria-label={t("csv.column_length")}
          title={t("csv.column_length")}
          value={column.design.length}
          disabled={!column.include}
          onChange={(e) => table.change(at, { typed: true, design: { length: e.target.value } })}
        />
      </div>
    </div>
  );
}
