import { CircleAlert, CircleX, Copy, Loader2, RotateCcw, Save } from "lucide-react";
import { useEffect, useState } from "react";

import { SqlViewer } from "@/components/query/SqlViewer";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { designApi, type DesignChoices } from "@/lib/design";
import { useI18n } from "@/lib/i18n";
import { resultsApi } from "@/lib/results";
import { execute } from "@/lib/tools";
import { cn } from "@/lib/utils";
import { connectionOf, useConnections } from "@/stores/connections";
import { useDriver } from "@/stores/drivers";
import { isDirty, useDesigner, type DesignerSection } from "@/stores/designer";
import { useTabs } from "@/stores/tabs";

import { ColumnsSection } from "./DesignerColumns";
import { ForeignKeysSection, IndexesSection } from "./DesignerKeys";
import { OptionsSection } from "./DesignerOptions";

/** Data types, engines and collations offered by the designer. */
export interface Choices {
  types: string[];
  /** Engines, character sets and unsigned numbers (MariaDB, MySQL). */
  tableOptions: boolean;
  comments: boolean;
  /** What a column that counts by itself is called. */
  counter: string;
  indexKinds: DesignChoices["indexKinds"];
  foreignKeyActions: string[];
  /** The columns of a table that is there can change places. */
  movesColumns: boolean;
  engines: string[];
  /** Collation → its character set. */
  collations: Map<string, string>;
}

/** Before the lists came. */
const NO_CHOICES: Choices = {
  types: [],
  tableOptions: false,
  comments: true,
  counter: "AUTO_INCREMENT",
  indexKinds: ["primary", "unique", "index"],
  foreignKeyActions: ["CASCADE", "SET NULL", "NO ACTION"],
  movesColumns: true,
  engines: [],
  collations: new Map(),
};

const choicesCache = new Map<number, Promise<Choices>>();

/** The choices of a connection, read once. */
function loadChoices(conn: number, driver: string): Promise<Choices> {
  let found = choicesCache.get(conn);
  if (!found) {
    found = (async () => {
      const lists: DesignChoices = await designApi.choices(driver);
      const read = async (sql: string | null) => {
        if (!sql) return [];
        const done = await execute(conn, null, [sql], true);
        const rows = done.done[0]?.outcomes.find((o) => o.kind === "rows");
        if (!rows || rows.kind !== "rows") return [];
        try {
          const all = await resultsApi.rows(rows.result.id, 0, rows.result.rowCount);
          const names = rows.result.columns.map((c) => c.name.toLowerCase());
          return all.map((row) => Object.fromEntries(names.map((name, k) => [name, row.cells[k] ?? ""])));
        } finally {
          resultsApi.release(rows.result.id);
        }
      };
      const [engines, collations] = await Promise.all([read(lists.engines), read(lists.collations)]);
      return {
        types: lists.types,
        tableOptions: lists.tableOptions,
        comments: lists.comments,
        counter: lists.counter,
        indexKinds: lists.indexKinds,
        foreignKeyActions: lists.foreignKeyActions,
        movesColumns: lists.movesColumns,
        engines: engines.filter((e) => (e.support ?? "").toUpperCase() !== "NO").map((e) => e.engine).sort(),
        collations: new Map(collations.map((c): [string, string] => [c.collation, c.charset]).sort()),
      };
    })();
    found.catch(() => choicesCache.delete(conn));
    choicesCache.set(conn, found);
  }
  return found;
}

interface Props {
  tab: string;
  conn: number;
  database: string;
  /** `null` for a new table. */
  table: string | null;
  /** Called with the name once a new or renamed table is saved. */
  onSaved?: (name: string) => void;
}

/** The structure of a table as a designer, like HeidiSQL's: columns,
 *  indexes, foreign keys and options are edited in place, and saving shows
 *  the `ALTER TABLE` (or `CREATE TABLE`) statements before they run. */
export function TableDesigner({ tab, conn, database, table, onSaved }: Props) {
  const { t, tf } = useI18n();
  const view = useDesigner((s) => s.views[tab]);
  const connection = useConnections((s) => connectionOf(s.list, conn));
  const readOnly = connection?.session.read_only ?? false;
  const driver = connection?.session.driver;
  const end = useDriver(conn)?.statementEnd ?? ";";
  const [choices, setChoices] = useState<Choices>(NO_CHOICES);

  useEffect(() => {
    useDesigner.getState().open(tab, conn, database, table);
  }, [tab, conn, database, table]);
  useEffect(() => {
    if (!driver) return;
    loadChoices(conn, driver).then(setChoices, () => {});
  }, [conn, driver]);

  // A preview tab with changes stays open.
  const changed = isDirty(view);
  useEffect(() => {
    if (changed) useTabs.getState().keep(tab);
  }, [changed, tab]);

  if (!view) return null;
  const store = useDesigner.getState();
  const draft = view.draft;
  const dirty = isDirty(view);
  const problems = view.plan?.problems ?? [];

  if (view.loading && !draft) {
    return (
      <div className="grid h-full place-items-center">
        <Loader2 className="size-5 animate-spin text-muted-foreground" />
      </div>
    );
  }
  if (view.error && !draft) {
    return <p className="selectable m-3 font-mono text-xs break-words text-destructive">{view.error}</p>;
  }
  if (!draft) return null;

  const counts: Record<DesignerSection, number | null> = {
    columns: draft.columns.length,
    indexes: draft.indexes.length,
    foreignKeys: draft.foreignKeys.length,
    options: null,
    sql: null,
  };
  const sections: DesignerSection[] = ["columns", "indexes", "foreignKeys", "options", "sql"];

  return (
    <div className="flex h-full flex-col">
      {/* The table: its name, then what to save. */}
      <div className="flex h-11 shrink-0 items-center gap-2 border-b px-3">
        <label className="text-xs text-muted-foreground" htmlFor={`${tab}-name`}>
          {t("design.table")}
        </label>
        <Input
          id={`${tab}-name`}
          className="h-7 w-60 font-mono text-xs"
          value={draft.name}
          disabled={readOnly}
          placeholder={t("design.table_hint")}
          autoFocus={view.table === null}
          onChange={(e) => store.edit(tab, (d) => ({ ...d, name: e.target.value }))}
        />
        <div className="ml-auto flex items-center gap-2">
          {readOnly && <span className="text-xs text-muted-foreground">{t("design.read_only")}</span>}
          {problems.length > 0 && dirty && (
            <span className="flex items-center gap-1 text-xs text-destructive" title={problems.map((p) => tf(p.key, p.args)).join("\n")}>
              <CircleAlert className="size-3.5" />
              {tf("design.problems", { count: problems.length })}
            </span>
          )}
          {dirty && !readOnly && (
            <Button size="sm" variant="ghost" className="h-7 gap-1.5" onClick={() => store.discard(tab)} disabled={view.saving}>
              <RotateCcw className="size-3.5" />
              {t("design.discard")}
            </Button>
          )}
          <Button
            size="sm"
            className="h-7 gap-1.5"
            disabled={!dirty || readOnly || view.saving}
            onClick={() => store.askSave(tab)}
          >
            {view.saving ? <Loader2 className="size-3.5 animate-spin" /> : <Save className="size-3.5" />}
            {view.table === null ? t("design.create") : t("design.save")}
          </Button>
        </div>
      </div>

      {/* Sections. */}
      <div className="flex h-8 shrink-0 items-stretch border-b bg-sidebar text-xs">
        {sections.map((section) => (
          <button
            key={section}
            type="button"
            onClick={() => store.setSection(tab, section)}
            className={cn(
              "relative border-r px-3 whitespace-nowrap",
              view.section === section ? "bg-background text-foreground" : "text-muted-foreground hover:text-foreground",
            )}
          >
            {view.section === section && <span className="absolute inset-x-0 top-0 h-0.5 bg-primary" />}
            {counts[section] === null ? t(`design.section_${section}`) : tf(`design.section_${section}`, { count: counts[section]! })}
          </button>
        ))}
        {view.loading && <Loader2 className="my-auto ml-2 size-3.5 animate-spin text-muted-foreground" />}
      </div>

      {(view.saveError || (problems.length > 0 && dirty)) && (
        <div className="selectable shrink-0 space-y-0.5 border-b bg-destructive/5 px-3 py-1.5 text-xs text-destructive">
          {view.saveError && (
            <p className="flex items-start gap-1.5 break-all">
              <CircleX className="mt-px size-3.5 shrink-0" />
              {view.saveError}
            </p>
          )}
          {dirty &&
            problems.map((p, k) => (
              <p key={k} className="flex items-start gap-1.5">
                <CircleAlert className="mt-px size-3.5 shrink-0" />
                {tf(p.key, p.args)}
              </p>
            ))}
        </div>
      )}

      <div className="min-h-0 flex-1 overflow-auto">
        {view.section === "columns" && <ColumnsSection tab={tab} draft={draft} original={view.original} choices={choices} readOnly={readOnly} />}
        {view.section === "indexes" && <IndexesSection tab={tab} draft={draft} kinds={choices.indexKinds} readOnly={readOnly} />}
        {view.section === "foreignKeys" && (
          <ForeignKeysSection tab={tab} draft={draft} actions={choices.foreignKeyActions} conn={conn} database={database} readOnly={readOnly} />
        )}
        {view.section === "options" && <OptionsSection tab={tab} draft={draft} choices={choices} readOnly={readOnly} />}
        {view.section === "sql" && <SqlSection createStatement={view.createStatement} pending={dirty ? (view.plan?.statements ?? []) : []} end={end} />}
      </div>

      <Dialog open={view.confirming !== null} onOpenChange={(open) => !open && !view.saving && store.cancelSave(tab)}>
        <DialogContent className="sm:max-w-3xl" showCloseButton={!view.saving}>
          <DialogHeader>
            <DialogTitle>{view.table === null ? t("design.confirm_create") : tf("design.confirm_title", { table: view.table })}</DialogTitle>
            <DialogDescription>{t("design.confirm_text")}</DialogDescription>
          </DialogHeader>
          <div className="h-80 overflow-hidden rounded-md border">
            <SqlViewer text={(view.confirming ?? []).map((s) => `${s}${end}`).join("\n\n")} />
          </div>
          <div className="flex justify-end gap-2">
            <Button variant="outline" onClick={() => store.cancelSave(tab)} disabled={view.saving}>
              {t("common.cancel")}
            </Button>
            <Button
              variant={(view.confirming ?? []).some((s) => /\bDROP\b/i.test(s)) ? "destructive" : "default"}
              disabled={view.saving}
              onClick={async () => {
                const name = await store.save(tab);
                if (name) onSaved?.(name);
              }}
            >
              {view.saving && <Loader2 className="size-4 animate-spin" />}
              {t("design.run")}
            </Button>
          </div>
        </DialogContent>
      </Dialog>
    </div>
  );
}

function SqlSection({ createStatement, pending, end }: { createStatement: string; pending: string[]; end: string }) {
  const { t } = useI18n();
  return (
    <div className="flex h-full flex-col">
      {pending.length > 0 && (
        <div className="flex h-2/5 min-h-32 shrink-0 flex-col border-b">
          <p className="shrink-0 px-3 py-1 text-xs font-medium">{t("design.pending")}</p>
          <div className="min-h-0 flex-1">
            <SqlViewer text={pending.map((s) => `${s}${end}`).join("\n\n")} />
          </div>
        </div>
      )}
      <div className="flex min-h-0 flex-1 flex-col">
        <div className="flex shrink-0 items-center px-3 py-1">
          <p className="text-xs font-medium">{t("design.create_statement")}</p>
          {createStatement && (
            <Button
              size="sm"
              variant="ghost"
              className="ml-auto h-6 gap-1.5"
              onClick={() => navigator.clipboard.writeText(createStatement)}
            >
              <Copy className="size-3.5" />
              {t("structure.copy")}
            </Button>
          )}
        </div>
        <div className="min-h-0 flex-1">
          {createStatement ? (
            <SqlViewer text={createStatement} />
          ) : (
            <p className="px-3 text-xs text-muted-foreground">{t("design.not_created")}</p>
          )}
        </div>
      </div>
    </div>
  );
}
