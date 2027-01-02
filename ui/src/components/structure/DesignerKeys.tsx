import { ArrowRight, Plus, Trash2, X } from "lucide-react";
import { useEffect, useMemo, useState, type ReactNode } from "react";

import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { uid, type ForeignKeyDesign, type IndexDesign, type IndexKind, type TableDesign } from "@/lib/design";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { connectionOf, useConnections, type DatabaseNode } from "@/stores/connections";
import { useDesigner } from "@/stores/designer";
import { loadStructure } from "@/stores/tools";

const KIND_LABELS: Record<IndexKind, string> = {
  primary: "PRIMARY KEY",
  unique: "UNIQUE",
  index: "INDEX",
  fulltext: "FULLTEXT",
  spatial: "SPATIAL",
};
const DEFAULT_ACTION = "\u0000default";

const field = "h-7 text-xs";

/** Names in a row, each with ×, and a list to add one more. */
function NameChips(props: {
  names: string[];
  choices: string[];
  disabled: boolean;
  placeholder: string;
  label?: (name: string, index: number) => ReactNode;
  onChange: (names: string[]) => void;
  onToggle?: (index: number) => void;
}) {
  const left = props.choices.filter((c) => !props.names.includes(c));
  return (
    <div className="flex min-h-7 flex-wrap items-center gap-1">
      {props.names.map((name, k) => (
        <span key={`${name}-${k}`} className="flex h-6 items-center gap-1 rounded-md border bg-muted/50 pr-0.5 pl-1.5 font-mono text-[11px]">
          <button
            type="button"
            disabled={props.disabled || !props.onToggle}
            className="disabled:cursor-default"
            onClick={() => props.onToggle?.(k)}
          >
            {props.label ? props.label(name, k) : name}
          </button>
          {!props.disabled && (
            <button
              type="button"
              className="grid size-4 place-items-center rounded-sm text-muted-foreground hover:bg-accent hover:text-foreground"
              onClick={() => props.onChange(props.names.filter((_, i) => i !== k))}
            >
              <X className="size-3" />
            </button>
          )}
        </span>
      ))}
      {!props.disabled && left.length > 0 && (
        <Select value="" onValueChange={(name) => props.onChange([...props.names, name])}>
          <SelectTrigger size="sm" className="h-6 w-28 border-dashed px-1.5 text-[11px] text-muted-foreground shadow-none">
            <SelectValue placeholder={props.placeholder} />
          </SelectTrigger>
          <SelectContent>
            {left.map((name) => (
              <SelectItem key={name} value={name} className="font-mono text-xs">
                {name}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
      )}
    </div>
  );
}

function Toolbar({ children }: { children: ReactNode }) {
  return <div className="sticky top-0 z-10 flex h-9 shrink-0 items-center gap-1 border-b bg-background px-2">{children}</div>;
}

function Empty({ text }: { text: string }) {
  return <p className="p-4 text-xs text-muted-foreground">{text}</p>;
}

/** The indexes of the table: kind, name and columns in order. */
export function IndexesSection({ tab, draft, kinds, readOnly }: { tab: string; draft: TableDesign; kinds: IndexKind[]; readOnly: boolean }) {
  const { t } = useI18n();
  const edit = (change: (d: TableDesign) => TableDesign) => useDesigner.getState().edit(tab, change);
  const columns = draft.columns.map((c) => c.name).filter(Boolean);
  const setIndex = (k: number, change: Partial<IndexDesign>) =>
    edit((d) => ({ ...d, indexes: d.indexes.map((i, n) => (n === k ? { ...i, ...change } : i)) }));
  const add = () =>
    edit((d) => {
      let n = d.indexes.length + 1;
      while (d.indexes.some((i) => i.name === `idx_${n}`)) n += 1;
      return {
        ...d,
        indexes: [...d.indexes, { uid: uid(), original: null, kind: "index", name: `idx_${n}`, columns: [], extra: "" }],
      };
    });

  return (
    <div>
      {!readOnly && (
        <Toolbar>
          <Button size="sm" variant="ghost" className="h-7 gap-1.5" onClick={add}>
            <Plus className="size-3.5" />
            {t("design.add_index")}
          </Button>
        </Toolbar>
      )}
      {draft.indexes.length === 0 && <Empty text={t("design.no_indexes")} />}
      <div className="divide-y">
        {draft.indexes.map((index, k) => (
          <div key={index.uid} className={cn("grid grid-cols-[9rem_14rem_1fr_auto] items-center gap-2 px-3 py-1.5", index.original === null && "bg-success/5")}>
            <Select
              value={index.kind}
              disabled={readOnly}
              onValueChange={(kind) => setIndex(k, { kind: kind as IndexKind, name: kind === "primary" ? "" : index.name || `idx_${k + 1}` })}
            >
              <SelectTrigger size="sm" className={cn(field, "w-full")}>
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {(kinds.includes(index.kind) ? kinds : [...kinds, index.kind]).filter((kind) => kind !== "primary" || index.kind === "primary" || !draft.indexes.some((i) => i.kind === "primary")).map((kind) => (
                  <SelectItem key={kind} value={kind} className="text-xs">
                    {KIND_LABELS[kind]}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
            <Input
              className={cn(field, "font-mono")}
              value={index.kind === "primary" ? "PRIMARY" : index.name}
              disabled={readOnly || index.kind === "primary"}
              placeholder={t("design.index_name")}
              onChange={(e) => setIndex(k, { name: e.target.value })}
            />
            <NameChips
              names={index.columns.map((c) => c.name)}
              choices={columns}
              disabled={readOnly}
              placeholder={t("design.add_to_index")}
              label={(name, n) => {
                const column = index.columns[n];
                return (
                  <span title={t("design.toggle_order")}>
                    {name}
                    {column.length && `(${column.length})`}
                    {column.descending && <span className="text-muted-foreground"> DESC</span>}
                  </span>
                );
              }}
              onToggle={(n) =>
                setIndex(k, { columns: index.columns.map((c, i) => (i === n ? { ...c, descending: !c.descending } : c)) })
              }
              onChange={(names) =>
                setIndex(k, {
                  columns: names.map((name) => index.columns.find((c) => c.name === name) ?? { name, length: "", descending: false }),
                })
              }
            />
            {!readOnly && (
              <Button
                size="sm"
                variant="ghost"
                className="h-7 text-muted-foreground hover:text-destructive"
                title={t("design.remove")}
                onClick={() => edit((d) => ({ ...d, indexes: d.indexes.filter((_, n) => n !== k) }))}
              >
                <Trash2 className="size-3.5" />
              </Button>
            )}
          </div>
        ))}
      </div>
    </div>
  );
}

const refColumnsCache = new Map<string, Promise<string[]>>();

/** The columns of a table another key refers to, read once. */
function useRefColumns(conn: number, database: string, table: string): string[] {
  const [columns, setColumns] = useState<string[]>([]);
  useEffect(() => {
    if (!table) {
      setColumns([]);
      return;
    }
    const key = `${conn}/${database}/${table}`;
    let found = refColumnsCache.get(key);
    if (!found) {
      found = loadStructure(conn, database, table, "table").then((info) => info.structure.columns.map((c) => c.name));
      found.catch(() => refColumnsCache.delete(key));
      refColumnsCache.set(key, found);
    }
    let live = true;
    found.then((names) => live && setColumns(names), () => live && setColumns([]));
    return () => {
      live = false;
    };
  }, [conn, database, table]);
  return columns;
}

/** The foreign keys of the table: columns, the table and columns they
 *  refer to, and what happens on delete and update. */
export function ForeignKeysSection(props: { tab: string; draft: TableDesign; actions: string[]; conn: number; database: string; readOnly: boolean }) {
  const { tab, draft, conn, database, readOnly } = props;
  const { t } = useI18n();
  const edit = (change: (d: TableDesign) => TableDesign) => useDesigner.getState().edit(tab, change);
  // The selector returns what the store holds: a list made here would be
  // new on every read, and the store would render without end.
  const databases = useConnections((s) => {
    const node = connectionOf(s.list, conn)?.databases;
    return node?.state === "loaded" ? node.value : undefined;
  });
  // The database and, with schemas (PostgreSQL), the other schemas of its
  // database, whose tables keys may refer to too.
  const sources = useMemo(() => {
    const own = databases?.find((d) => d.name === database);
    if (!own) return [];
    const others = own.parent ? databases!.filter((d) => d.parent === own.parent && d.name !== database) : [];
    return [own, ...others];
  }, [databases, database]);
  const tables = useMemo<RefTable[]>(
    () =>
      sources.flatMap((d, k) =>
        d.objects.state === "loaded"
          ? d.objects.value
              .filter((o) => o.kind === "table")
              .map((o) => ({ refDatabase: k === 0 ? "" : (d.label ?? d.name), table: o.name, namespace: d.name }))
          : [],
      ),
    [sources],
  );
  const idle = sources.filter((d) => d.objects.state === "idle").map((d) => d.name).join("\u0001");
  useEffect(() => {
    for (const name of idle ? idle.split("\u0001") : []) useConnections.getState().loadObjects(conn, name);
  }, [idle, conn]);

  const add = () =>
    edit((d) => {
      let n = d.foreignKeys.length + 1;
      const base = `fk_${d.name || "table"}`;
      while (d.foreignKeys.some((k) => k.name === `${base}_${n}`)) n += 1;
      return {
        ...d,
        foreignKeys: [
          ...d.foreignKeys,
          { uid: uid(), original: null, name: `${base}_${n}`, columns: [], refDatabase: "", refTable: "", refColumns: [], onDelete: "", onUpdate: "" },
        ],
      };
    });

  return (
    <div>
      {!readOnly && (
        <Toolbar>
          <Button size="sm" variant="ghost" className="h-7 gap-1.5" onClick={add}>
            <Plus className="size-3.5" />
            {t("design.add_foreign_key")}
          </Button>
        </Toolbar>
      )}
      {draft.foreignKeys.length === 0 && <Empty text={t("design.no_foreign_keys")} />}
      <div className="divide-y">
        {draft.foreignKeys.map((key, k) => (
          <ForeignKeyRow
            key={key.uid}
            value={key}
            columns={draft.columns.map((c) => c.name).filter(Boolean)}
            actions={props.actions}
            tables={tables}
            sources={sources}
            conn={conn}
            database={database}
            readOnly={readOnly}
            onChange={(change) => edit((d) => ({ ...d, foreignKeys: d.foreignKeys.map((f, n) => (n === k ? { ...f, ...change } : f)) }))}
            onRemove={() => edit((d) => ({ ...d, foreignKeys: d.foreignKeys.filter((_, n) => n !== k) }))}
          />
        ))}
      </div>
    </div>
  );
}

/** A table a key can refer to: `refDatabase` is empty for one of the
 *  table's own database (or schema). */
interface RefTable {
  refDatabase: string;
  table: string;
  namespace: string;
}

/** The value of a referenced table in the list. */
const refValue = (refDatabase: string, table: string) => `${refDatabase}\u0001${table}`;

function ForeignKeyRow(props: {
  value: ForeignKeyDesign;
  columns: string[];
  actions: string[];
  tables: RefTable[];
  sources: DatabaseNode[];
  conn: number;
  database: string;
  readOnly: boolean;
  onChange: (change: Partial<ForeignKeyDesign>) => void;
  onRemove: () => void;
}) {
  const { t } = useI18n();
  const { value, readOnly } = props;
  // A key to another schema names the schema; its columns are read in its
  // namespace. Another database (MySQL) is its own namespace.
  const refNamespace = !value.refDatabase
    ? props.database
    : (props.sources.find((d, k) => k > 0 && (d.label ?? d.name) === value.refDatabase)?.name ?? value.refDatabase);
  const refColumns = useRefColumns(props.conn, refNamespace, value.refTable);
  const current = refValue(value.refDatabase, value.refTable);
  const tables =
    value.refTable && !props.tables.some((t) => refValue(t.refDatabase, t.table) === current)
      ? [{ refDatabase: value.refDatabase, table: value.refTable, namespace: refNamespace }, ...props.tables]
      : props.tables;
  const action = (which: "onDelete" | "onUpdate") => (
    <Select
      value={value[which] || DEFAULT_ACTION}
      disabled={readOnly}
      onValueChange={(v) => props.onChange({ [which]: v === DEFAULT_ACTION ? "" : v })}
    >
      <SelectTrigger size="sm" className={cn(field, "w-32")}>
        <SelectValue />
      </SelectTrigger>
      <SelectContent>
        {/* `""` is the server's default. */}
        {["", ...props.actions].map((a) => (
          <SelectItem key={a || "default"} value={a || DEFAULT_ACTION} className="text-xs">
            {a || t("design.action_default")}
          </SelectItem>
        ))}
      </SelectContent>
    </Select>
  );
  return (
    <div className={cn("space-y-1.5 px-3 py-2", value.original === null && "bg-success/5")}>
      <div className="flex items-center gap-2">
        <Input
          className={cn(field, "w-64 font-mono")}
          value={value.name}
          disabled={readOnly}
          placeholder={t("design.key_name")}
          onChange={(e) => props.onChange({ name: e.target.value })}
        />
        <span className="ml-auto flex items-center gap-1.5 text-xs text-muted-foreground">
          ON DELETE {action("onDelete")}
          ON UPDATE {action("onUpdate")}
        </span>
        {!readOnly && (
          <Button size="sm" variant="ghost" className="h-7 text-muted-foreground hover:text-destructive" title={t("design.remove")} onClick={props.onRemove}>
            <Trash2 className="size-3.5" />
          </Button>
        )}
      </div>
      <div className="grid grid-cols-[1fr_auto_14rem_1fr] items-center gap-2">
        <NameChips
          names={value.columns}
          choices={props.columns}
          disabled={readOnly}
          placeholder={t("design.add_column_short")}
          onChange={(columns) => props.onChange({ columns })}
        />
        <ArrowRight className="size-3.5 text-muted-foreground" />
        <Select
          value={value.refTable ? current : undefined}
          disabled={readOnly}
          onValueChange={(picked) => {
            const [refDatabase, refTable] = picked.split("\u0001");
            props.onChange({ refDatabase, refTable, refColumns: [] });
          }}
        >
          <SelectTrigger size="sm" className={cn(field, "w-full font-mono")}>
            <SelectValue placeholder={t("design.ref_table")} />
          </SelectTrigger>
          <SelectContent>
            {tables.map((ref) => (
              <SelectItem key={refValue(ref.refDatabase, ref.table)} value={refValue(ref.refDatabase, ref.table)} className="font-mono text-xs">
                {ref.refDatabase ? `${ref.refDatabase}.${ref.table}` : ref.table}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
        <NameChips
          names={value.refColumns}
          choices={refColumns}
          disabled={readOnly || !value.refTable}
          placeholder={t("design.add_column_short")}
          onChange={(refColumns) => props.onChange({ refColumns })}
        />
      </div>
    </div>
  );
}
