import { ArrowDown, ArrowUp, KeyRound, Plus, Trash2 } from "lucide-react";
import { useState } from "react";

import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { newColumn, uid, type ColumnDesign, type DefaultValue, type TableDesign } from "@/lib/design";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { renameColumn, useDesigner } from "@/stores/designer";

import type { Choices } from "./TableDesigner";

interface Props {
  tab: string;
  draft: TableDesign;
  original: TableDesign | null;
  choices: Choices;
  readOnly: boolean;
}

/** Types whose values are numbers: `unsigned` makes sense for them. */
const NUMERIC = new Set(["tinyint", "smallint", "mediumint", "int", "integer", "bigint", "decimal", "numeric", "float", "double", "real", "bit"]);

const cell = "h-7 rounded-sm border-transparent bg-transparent px-1.5 text-xs shadow-none hover:border-input focus-visible:border-ring";

/** The columns of the table, one row each, edited in place. */
export function ColumnsSection({ tab, draft, original, choices, readOnly }: Props) {
  const { t } = useI18n();
  const [selected, setSelected] = useState<string | null>(null);
  const edit = (change: (d: TableDesign) => TableDesign) => useDesigner.getState().edit(tab, change);
  const at = draft.columns.findIndex((c) => c.uid === selected);
  const primary = draft.indexes.find((i) => i.kind === "primary");
  const inPrimary = (name: string) => primary?.columns.some((c) => c.name === name) ?? false;

  const setColumn = (index: number, change: Partial<ColumnDesign>) =>
    edit((d) => {
      const before = d.columns[index];
      const columns = d.columns.map((c, k) => (k === index ? { ...c, ...change } : c));
      const next = { ...d, columns };
      return change.name !== undefined ? renameColumn(next, before.name, change.name) : next;
    });

  const add = () => {
    const column = { ...newColumn(), name: `column${draft.columns.length + 1}` };
    edit((d) => {
      const columns = [...d.columns];
      columns.splice(at >= 0 ? at + 1 : columns.length, 0, column);
      return { ...d, columns };
    });
    setSelected(column.uid!);
  };
  const remove = () => {
    if (at < 0) return;
    const name = draft.columns[at].name;
    edit((d) => ({
      ...d,
      columns: d.columns.filter((_, k) => k !== at),
      // Indexes and keys lose the column, and go when nothing is left.
      indexes: d.indexes
        .map((i) => ({ ...i, columns: i.columns.filter((c) => c.name !== name) }))
        .filter((i) => i.columns.length > 0),
      foreignKeys: d.foreignKeys.filter((k) => !k.columns.includes(name)),
    }));
    setSelected(draft.columns[at + 1]?.uid ?? draft.columns[at - 1]?.uid ?? null);
  };
  const move = (step: number) => {
    const to = at + step;
    if (at < 0 || to < 0 || to >= draft.columns.length) return;
    edit((d) => {
      const columns = [...d.columns];
      const [column] = columns.splice(at, 1);
      columns.splice(to, 0, column);
      return { ...d, columns };
    });
  };
  const togglePrimary = () => {
    if (at < 0) return;
    const name = draft.columns[at].name;
    edit((d) => {
      const pk = d.indexes.find((i) => i.kind === "primary");
      if (!pk) {
        return {
          ...d,
          indexes: [
            { uid: uid(), original: null, kind: "primary", name: "", columns: [{ name, length: "", descending: false }], extra: "" },
            ...d.indexes,
          ],
          // A key column cannot be NULL.
          columns: d.columns.map((c) => (c.name === name ? { ...c, nullable: false } : c)),
        };
      }
      const has = pk.columns.some((c) => c.name === name);
      const columns = has ? pk.columns.filter((c) => c.name !== name) : [...pk.columns, { name, length: "", descending: false }];
      return {
        ...d,
        indexes: columns.length === 0 ? d.indexes.filter((i) => i !== pk) : d.indexes.map((i) => (i === pk ? { ...i, columns } : i)),
        columns: has ? d.columns : d.columns.map((c) => (c.name === name ? { ...c, nullable: false } : c)),
      };
    });
  };

  const state = (column: ColumnDesign): "new" | "changed" | null => {
    if (column.original === null) return "new";
    const before = original?.columns.find((c) => c.name === column.original);
    if (!before) return null;
    const { uid: _a, ...a } = before;
    const { uid: _b, ...b } = column;
    return JSON.stringify(a) === JSON.stringify(b) ? null : "changed";
  };

  return (
    <div className="flex min-h-full flex-col">
      {!readOnly && (
        <div className="sticky top-0 z-10 flex h-9 shrink-0 items-center gap-1 border-b bg-background px-2">
          <Button size="sm" variant="ghost" className="h-7 gap-1.5" onClick={add}>
            <Plus className="size-3.5" />
            {t("design.add_column")}
          </Button>
          <Button size="sm" variant="ghost" className="h-7 gap-1.5" onClick={remove} disabled={at < 0}>
            <Trash2 className="size-3.5" />
            {t("design.remove")}
          </Button>
          {(choices.movesColumns || original === null) && (
            <>
              <div className="mx-1 h-4 w-px bg-border" />
              <Button size="sm" variant="ghost" className="h-7" title={t("design.move_up")} onClick={() => move(-1)} disabled={at <= 0}>
                <ArrowUp className="size-3.5" />
              </Button>
              <Button
                size="sm"
                variant="ghost"
                className="h-7"
                title={t("design.move_down")}
                onClick={() => move(1)}
                disabled={at < 0 || at >= draft.columns.length - 1}
              >
                <ArrowDown className="size-3.5" />
              </Button>
            </>
          )}
          <div className="mx-1 h-4 w-px bg-border" />
          <Button size="sm" variant="ghost" className="h-7 gap-1.5" onClick={togglePrimary} disabled={at < 0}>
            <KeyRound className="size-3.5" />
            {at >= 0 && inPrimary(draft.columns[at].name) ? t("design.unset_primary") : t("design.set_primary")}
          </Button>
        </div>
      )}
      <datalist id={`${tab}-types`}>
        {choices.types.map((type) => (
          <option key={type} value={type} />
        ))}
      </datalist>
      <datalist id={`${tab}-collations`}>
        {[...choices.collations.keys()].map((name) => (
          <option key={name} value={name} />
        ))}
      </datalist>
      <table className="w-full border-collapse text-xs">
        <thead className={cn("sticky z-10 bg-sidebar text-left text-muted-foreground", readOnly ? "top-0" : "top-9")}>
          <tr>
            <th className="w-10 border-b px-2 py-1 font-medium">#</th>
            <th className="min-w-36 border-b px-1 py-1 font-medium">{t("design.col_name")}</th>
            <th className="w-32 min-w-28 border-b px-1 py-1 font-medium">{t("design.col_type")}</th>
            <th className="w-28 border-b px-1 py-1 font-medium">{t("design.col_length")}</th>
            {choices.tableOptions && (
              <th className="w-16 border-b px-1 py-1 text-center font-medium" title={t("design.col_unsigned_hint")}>
                {t("design.col_unsigned")}
              </th>
            )}
            <th className="w-12 border-b px-1 py-1 text-center font-medium" title={t("design.col_null_hint")}>
              NULL
            </th>
            <th className="w-10 border-b px-1 py-1 text-center font-medium" title={choices.counter}>
              {choices.counter === "IDENTITY" ? "ID" : "AI"}
            </th>
            <th className="min-w-56 border-b px-1 py-1 font-medium">{t("design.col_default")}</th>
            <th className="w-44 border-b px-1 py-1 font-medium">{t("design.col_collation")}</th>
            {choices.comments && <th className="min-w-40 border-b px-1 py-1 font-medium">{t("design.col_comment")}</th>}
          </tr>
        </thead>
        <tbody>
          {draft.columns.map((column, index) => {
            const mark = state(column);
            const numeric = NUMERIC.has(column.dataType.trim().toLowerCase());
            return (
              <tr
                key={column.uid}
                onMouseDown={() => setSelected(column.uid!)}
                className={cn(
                  "border-b",
                  selected === column.uid ? "bg-accent/70" : "hover:bg-accent/30",
                )}
              >
                <td
                  className={cn(
                    "border-l-2 px-2 text-muted-foreground tabular-nums",
                    mark === "new" ? "border-l-success" : mark === "changed" ? "border-l-warning" : "border-l-transparent",
                  )}
                  title={mark ? t(`design.mark_${mark}`) : undefined}
                >
                  <span className="flex items-center gap-1">
                    {index + 1}
                    {inPrimary(column.name) && <KeyRound className="size-3 text-warning" />}
                  </span>
                </td>
                <td className="px-0.5">
                  <Input
                    className={cn(cell, "font-mono")}
                    value={column.name}
                    disabled={readOnly}
                    onChange={(e) => setColumn(index, { name: e.target.value })}
                  />
                </td>
                <td className="px-0.5">
                  <Input
                    className={cn(cell, "font-mono")}
                    list={`${tab}-types`}
                    value={column.dataType}
                    disabled={readOnly}
                    onChange={(e) => setColumn(index, { dataType: e.target.value.toLowerCase() })}
                  />
                </td>
                <td className="px-0.5">
                  <Input
                    className={cn(cell, "font-mono")}
                    value={column.length}
                    disabled={readOnly}
                    placeholder={column.dataType === "enum" || column.dataType === "set" ? "'a','b'" : undefined}
                    onChange={(e) => setColumn(index, { length: e.target.value })}
                  />
                </td>
                {choices.tableOptions && (
                  <td className="text-center">
                    <Checkbox
                      checked={column.unsigned}
                      disabled={readOnly || (!numeric && !column.unsigned)}
                      onCheckedChange={(v) => setColumn(index, { unsigned: v === true })}
                    />
                  </td>
                )}
                <td className="text-center">
                  <Checkbox
                    checked={column.nullable}
                    disabled={readOnly}
                    onCheckedChange={(v) => setColumn(index, { nullable: v === true })}
                  />
                </td>
                <td className="text-center">
                  <Checkbox
                    checked={column.autoIncrement}
                    disabled={readOnly || (!numeric && !column.autoIncrement)}
                    onCheckedChange={(v) => setColumn(index, { autoIncrement: v === true })}
                  />
                </td>
                <td className="px-0.5">
                  <DefaultEditor
                    value={column.default}
                    disabled={readOnly || column.autoIncrement}
                    onChange={(value) => setColumn(index, { default: value })}
                  />
                </td>
                <td className="px-0.5">
                  <Input
                    className={cn(cell, "font-mono")}
                    list={`${tab}-collations`}
                    value={column.collation}
                    disabled={readOnly}
                    placeholder={t("design.from_table")}
                    onChange={(e) => {
                      const collation = e.target.value;
                      setColumn(index, { collation, charset: choices.collations.get(collation) ?? (collation ? column.charset : "") });
                    }}
                  />
                </td>
                {choices.comments && (
                  <td className="px-0.5">
                    <Input
                      className={cell}
                      value={column.comment}
                      disabled={readOnly}
                      onChange={(e) => setColumn(index, { comment: e.target.value })}
                    />
                  </td>
                )}
              </tr>
            );
          })}
        </tbody>
      </table>
      {draft.columns.some((c) => c.extra || c.onUpdate) && (
        <div className="mt-auto border-t px-3 py-2 text-xs text-muted-foreground">
          {draft.columns
            .filter((c) => c.extra || c.onUpdate)
            .map((c) => (
              <p key={c.uid} className="font-mono">
                <span className="text-foreground">{c.name}</span>
                {c.onUpdate && ` ON UPDATE ${c.onUpdate}`}
                {c.extra && ` ${c.extra}`}
              </p>
            ))}
        </div>
      )}
    </div>
  );
}

/** No default, NULL, a value or an expression such as CURRENT_TIMESTAMP. */
function DefaultEditor(props: { value: DefaultValue; disabled: boolean; onChange: (value: DefaultValue) => void }) {
  const { t } = useI18n();
  const { value } = props;
  const text = value.kind === "text" || value.kind === "expression" ? value.value : "";
  return (
    <div className="flex items-center gap-0.5">
      <Select
        value={value.kind}
        disabled={props.disabled}
        onValueChange={(kind) =>
          props.onChange(
            kind === "text" || kind === "expression"
              ? { kind, value: text || (kind === "expression" ? "CURRENT_TIMESTAMP" : "") }
              : ({ kind } as DefaultValue),
          )
        }
      >
        <SelectTrigger size="sm" className="h-7 w-28 shrink-0 border-transparent px-1.5 text-xs shadow-none hover:border-input">
          <SelectValue />
        </SelectTrigger>
        <SelectContent>
          <SelectItem value="none" className="text-xs">{t("design.default_none")}</SelectItem>
          <SelectItem value="null" className="text-xs">NULL</SelectItem>
          <SelectItem value="text" className="text-xs">{t("design.default_text")}</SelectItem>
          <SelectItem value="expression" className="text-xs">{t("design.default_expression")}</SelectItem>
        </SelectContent>
      </Select>
      {(value.kind === "text" || value.kind === "expression") && (
        <Input
          className={cn(cell, value.kind === "expression" && "font-mono")}
          value={text}
          disabled={props.disabled}
          onChange={(e) => props.onChange({ kind: value.kind, value: e.target.value } as DefaultValue)}
        />
      )}
    </div>
  );
}
