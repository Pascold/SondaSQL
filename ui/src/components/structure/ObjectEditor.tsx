import { ArrowDown, ArrowUp, CircleAlert, CircleX, Copy, Loader2, Plus, RotateCcw, Save, Trash2 } from "lucide-react";
import { useCallback, useEffect, useMemo, useState, type ReactNode } from "react";

import { SqlEditor } from "@/components/query/SqlEditor";
import { SqlViewer } from "@/components/query/SqlViewer";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import type { ObjectDesign, Parameter } from "@/lib/admin";
import { designApi } from "@/lib/design";
import { useI18n } from "@/lib/i18n";
import { queriesApi } from "@/lib/queries";
import { cn } from "@/lib/utils";
import type { ObjectKind } from "@/lib/worker";
import { connectionOf, useConnections } from "@/stores/connections";
import { useDriver } from "@/stores/drivers";
import { isObjectDirty, useObjectEditor, type ObjectSection } from "@/stores/objectEditor";
import { useTabs } from "@/stores/tabs";

/** The value of a select for "the server's default". */
const DEFAULT = "\u0000default";

interface Props {
  tab: string;
  conn: number;
  database: string;
  kind: ObjectKind;
  /** `null` for a new object. */
  name: string | null;
  /** The table of a new trigger. */
  table?: string;
  /** Called with the name once a new or renamed object is saved. */
  onSaved?: (name: string) => void;
  /** The columns of a view, shown in a section of their own. */
  columns?: ReactNode;
}

/** A view, procedure, function or trigger in fields and its body in an
 *  editor; saving shows the statements before they run. */
export function ObjectEditor({ tab, conn, database, kind, name, table, onSaved, columns }: Props) {
  const { t, tf } = useI18n();
  const view = useObjectEditor((s) => s.views[tab]);
  const connection = useConnections((s) => connectionOf(s.list, conn));
  const readOnly = connection?.session.read_only ?? false;
  const driver = useDriver(conn);
  const end = driver?.statementEnd ?? ";";
  // A trigger of SQL Server runs once, however many rows change.
  const bodyLabel = t(kind === "trigger" && driver?.id === "mssql" ? "objects.body_trigger_once" : `objects.body_${kind}`);

  useEffect(() => {
    useObjectEditor.getState().open(tab, conn, database, kind, name, table);
  }, [tab, conn, database, kind, name, table]);

  const store = useObjectEditor.getState();
  const edit = useCallback(
    (change: Partial<ObjectDesign>) => useObjectEditor.getState().edit(tab, (d) => ({ ...d, ...change })),
    [tab],
  );
  const complete = useCallback(
    (text: string, cursor: number, explicit: boolean) =>
      queriesApi.complete(conn, database, text, cursor, explicit, connection?.session.driver ?? "", []).then((found) =>
        found
          ? {
              from: found.from,
              to: found.to,
              options: found.items.map((item, index) => ({
                boost: 99 - index,
                label: item.label,
                apply: item.text,
                type: item.kind === "keyword" ? "keyword" : item.kind === "table" ? "type" : item.kind === "function" ? "function" : "property",
              })),
            }
          : null,
      ),
    [conn, database, connection?.session.driver],
  );
  const phrases = useMemo(
    () => ({
      Find: t("editor.find"),
      Replace: t("editor.replace"),
      next: t("editor.next"),
      previous: t("editor.previous"),
      all: t("editor.all"),
      "match case": t("editor.match_case"),
      regexp: t("editor.regexp"),
      "by word": t("editor.by_word"),
      replace: t("editor.replace_one"),
      "replace all": t("editor.replace_all"),
      close: t("editor.close"),
    }),
    [t],
  );

  // A preview tab with changes stays open.
  const changed = isObjectDirty(view);
  useEffect(() => {
    if (changed) useTabs.getState().keep(tab);
  }, [changed, tab]);

  if (!view) return null;
  const draft = view.draft;
  if (view.loading && !draft) {
    return (
      <div className="grid h-full place-items-center">
        <Loader2 className="size-5 animate-spin text-muted-foreground" />
      </div>
    );
  }
  if (view.error && !draft) return <p className="selectable m-3 font-mono text-xs break-words text-destructive">{view.error}</p>;
  if (!draft) return null;

  const dirty = isObjectDirty(view);
  const problems = view.plan?.problems ?? [];
  const sections: ObjectSection[] = kind === "view" && view.name !== null && columns ? ["definition", "columns", "sql"] : ["definition", "sql"];
  const disabled = readOnly || view.saving;

  return (
    <div className="flex h-full flex-col">
      <div className="flex h-11 shrink-0 items-center gap-2 border-b px-3">
        <label className="text-xs text-muted-foreground" htmlFor={`${tab}-name`}>
          {t(`objects.kind_${kind}`)}
        </label>
        <Input
          id={`${tab}-name`}
          className="h-7 w-60 font-mono text-xs"
          value={draft.name}
          disabled={disabled}
          placeholder={t("objects.name_hint")}
          autoFocus={view.name === null}
          spellCheck={false}
          onChange={(e) => edit({ name: e.target.value })}
        />
        <div className="ml-auto flex items-center gap-2">
          {readOnly && <span className="text-xs text-muted-foreground">{t("design.read_only")}</span>}
          {dirty && !readOnly && (
            <Button size="sm" variant="ghost" className="h-7 gap-1.5" onClick={() => store.discard(tab)} disabled={view.saving}>
              <RotateCcw className="size-3.5" />
              {t("design.discard")}
            </Button>
          )}
          <Button size="sm" className="h-7 gap-1.5" disabled={!dirty || disabled} onClick={() => store.askSave(tab)}>
            {view.saving ? <Loader2 className="size-3.5 animate-spin" /> : <Save className="size-3.5" />}
            {view.name === null ? t("design.create") : t("design.save")}
          </Button>
        </div>
      </div>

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
            {t(`objects.section_${section}`)}
          </button>
        ))}
        {view.loading && <Loader2 className="my-auto ml-2 size-3.5 animate-spin text-muted-foreground" />}
      </div>

      {(view.saveError || (problems.length > 0 && dirty)) && (
        <div className="selectable shrink-0 space-y-0.5 border-b bg-destructive/5 px-3 py-1.5 text-xs text-destructive">
          {view.saveError && (
            <p className="flex items-start gap-1.5 break-all whitespace-pre-wrap">
              <CircleX className="mt-px size-3.5 shrink-0" />
              {view.saveError}
            </p>
          )}
          {view.restored && <p className="pl-5 text-muted-foreground">{t("objects.restored")}</p>}
          {dirty &&
            problems.map((p, k) => (
              <p key={k} className="flex items-start gap-1.5">
                <CircleAlert className="mt-px size-3.5 shrink-0" />
                {tf(p.key, p.args)}
              </p>
            ))}
        </div>
      )}

      <div className="min-h-0 flex-1">
        {view.section === "definition" && (
          <div className="flex h-full flex-col">
            <div className="shrink-0 border-b">
              <Fields tab={tab} kind={kind} draft={draft} conn={conn} database={database} disabled={disabled} edit={edit} />
            </div>
            <p className="shrink-0 border-b bg-sidebar px-3 py-1 text-[11px] font-medium text-muted-foreground">
              {bodyLabel}
            </p>
            <div className="min-h-0 flex-1">
              <SqlEditor
                value={draft.body}
                onChange={(body) => !disabled && edit({ body })}
                onRun={() => {}}
                onSelection={() => {}}
                onCancel={() => false}
                complete={complete}
                errorMark={null}
                placeholder={bodyLabel}
                phrases={phrases}
              />
            </div>
          </div>
        )}
        {view.section === "columns" && columns}
        {view.section === "sql" && (
          <SqlSection createStatement={view.createStatement} pending={dirty ? (view.plan?.statements ?? []) : []} end={end} />
        )}
      </div>

      <Dialog open={view.confirming !== null} onOpenChange={(open) => !open && !view.saving && store.cancelSave(tab)}>
        <DialogContent className="sm:max-w-3xl" showCloseButton={!view.saving}>
          <DialogHeader>
            <DialogTitle>
              {view.name === null
                ? t(`objects.confirm_create_${kind}`)
                : tf("objects.confirm_title", { name: view.name })}
            </DialogTitle>
            <DialogDescription>
              {view.confirming?.dropsFirst ? t("objects.confirm_drops_first") : t("design.confirm_text")}
            </DialogDescription>
          </DialogHeader>
          <div className="h-80 overflow-hidden rounded-md border">
            <SqlViewer text={(view.confirming?.statements ?? []).map((s) => `${s}${end}`).join("\n\n")} />
          </div>
          <div className="flex justify-end gap-2">
            <Button variant="outline" onClick={() => store.cancelSave(tab)} disabled={view.saving}>
              {t("common.cancel")}
            </Button>
            <Button
              disabled={view.saving}
              onClick={async () => {
                const saved = await store.save(tab);
                if (saved) onSaved?.(saved);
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

/** The fields of the CREATE statement above the body. */
function Fields(props: {
  tab: string;
  kind: ObjectKind;
  draft: ObjectDesign;
  conn: number;
  database: string;
  disabled: boolean;
  edit: (change: Partial<ObjectDesign>) => void;
}) {
  const { tab, kind, draft, conn, database, disabled, edit } = props;
  const { t } = useI18n();
  // MariaDB and MySQL have the most fields; the other databases their own.
  const flavor = useDriver(conn)?.id ?? "mysql";
  if (flavor === "postgres" || flavor === "sqlite" || flavor === "mssql") {
    return <OtherFields {...props} flavor={flavor} />;
  }
  const definer = (
    <Field label={t("objects.definer")}>
      <Input
        className="h-7 w-56 font-mono text-xs"
        value={draft.definer}
        disabled={disabled}
        placeholder={t("objects.definer_hint")}
        spellCheck={false}
        onChange={(e) => edit({ definer: e.target.value })}
      />
    </Field>
  );
  const security = (
    <Field label={t("objects.security")}>
      <Choose
        value={draft.security}
        values={["DEFINER", "INVOKER"]}
        disabled={disabled}
        onChange={(security) => edit({ security })}
      />
    </Field>
  );

  if (kind === "view") {
    return (
      <div className="flex flex-wrap items-end gap-x-5 gap-y-2 px-3 py-2.5">
        <Field label={t("objects.algorithm")}>
          <Choose
            value={draft.algorithm}
            values={["UNDEFINED", "MERGE", "TEMPTABLE"]}
            disabled={disabled}
            onChange={(algorithm) => edit({ algorithm })}
          />
        </Field>
        {security}
        <Field label={t("objects.check_option")}>
          <Choose
            value={draft.checkOption}
            values={["CASCADED", "LOCAL"]}
            disabled={disabled}
            none={t("objects.no_check_option")}
            onChange={(checkOption) => edit({ checkOption })}
          />
        </Field>
        {definer}
      </div>
    );
  }

  if (kind === "event") {
    const presets = ["EVERY 1 HOUR", "EVERY 1 DAY", "EVERY 1 WEEK", "AT CURRENT_TIMESTAMP + INTERVAL 1 HOUR"];
    return (
      <div className="space-y-2.5 px-3 py-2.5">
        <Field label={t("objects.schedule")}>
          <div className="flex flex-wrap items-center gap-2">
            <Input
              className="h-7 w-[28rem] max-w-full font-mono text-xs"
              value={draft.schedule}
              disabled={disabled}
              spellCheck={false}
              placeholder="EVERY 1 DAY STARTS '2027-01-01 02:00:00'"
              onChange={(e) => edit({ schedule: e.target.value })}
            />
            {presets.map((preset) => (
              <Button
                key={preset}
                size="sm"
                variant="ghost"
                className="h-6 px-2 font-mono text-[11px] text-muted-foreground"
                disabled={disabled}
                onClick={() => edit({ schedule: preset })}
              >
                {preset}
              </Button>
            ))}
          </div>
        </Field>
        <div className="flex flex-wrap items-end gap-x-5 gap-y-2">
          <Field label={t("objects.status")}>
            <Choose
              value={draft.status}
              values={["ENABLE", "DISABLE", "DISABLE ON SLAVE"]}
              disabled={disabled}
              required
              onChange={(status) => edit({ status })}
            />
          </Field>
          <label className="flex h-7 items-center gap-2 text-xs">
            <Checkbox checked={draft.preserve} disabled={disabled} onCheckedChange={(v) => edit({ preserve: v === true })} />
            {t("objects.preserve")}
          </label>
          {definer}
          <Field label={t("objects.comment")}>
            <Input
              className="h-7 w-72 text-xs"
              value={draft.comment}
              disabled={disabled}
              onChange={(e) => edit({ comment: e.target.value })}
            />
          </Field>
        </div>
      </div>
    );
  }

  if (kind === "trigger") {
    return <TriggerFields {...props} definer={definer} />;
  }

  const routine = kind === "procedure" || kind === "function";
  if (!routine) return null;
  return (
    <div className="flex max-h-72 flex-col overflow-auto">
      <ParametersGrid tab={tab} kind={kind} draft={draft} conn={conn} database={database} disabled={disabled} edit={edit} />
      <div className="flex flex-wrap items-end gap-x-5 gap-y-2 border-t px-3 py-2.5">
        {kind === "function" && (
          <Field label={t("objects.returns")}>
            <Input
              className="h-7 w-44 font-mono text-xs"
              value={draft.returns}
              disabled={disabled}
              list={`${tab}-types`}
              spellCheck={false}
              onChange={(e) => edit({ returns: e.target.value })}
            />
          </Field>
        )}
        <Field label={t("objects.data_access")}>
          <Choose
            value={draft.dataAccess}
            values={["CONTAINS SQL", "NO SQL", "READS SQL DATA", "MODIFIES SQL DATA"]}
            disabled={disabled}
            onChange={(dataAccess) => edit({ dataAccess })}
          />
        </Field>
        {security}
        <label className="flex h-7 items-center gap-2 text-xs">
          <Checkbox checked={draft.deterministic} disabled={disabled} onCheckedChange={(v) => edit({ deterministic: v === true })} />
          {t("objects.deterministic")}
        </label>
        {definer}
        <Field label={t("objects.comment")}>
          <Input
            className="h-7 w-72 text-xs"
            value={draft.comment}
            disabled={disabled}
            onChange={(e) => edit({ comment: e.target.value })}
          />
        </Field>
      </div>
    </div>
  );
}

/** The fields of PostgreSQL, SQLite and SQL Server. PostgreSQL routines keep the
 *  attributes without a field of their own (`STRICT`, `COST`, `SET …`)
 *  in the definer field, shown as Options; so do all objects of SQL Server
 *  (`WITH SCHEMABINDING`). */
function OtherFields(props: {
  tab: string;
  kind: ObjectKind;
  draft: ObjectDesign;
  conn: number;
  database: string;
  disabled: boolean;
  edit: (change: Partial<ObjectDesign>) => void;
  flavor: "postgres" | "sqlite" | "mssql";
}) {
  const { tab, kind, draft, conn, database, disabled, edit, flavor } = props;
  const { t } = useI18n();
  const mssql = flavor === "mssql";
  const options = (
    <Field label={t("objects.options")}>
      <Input
        className="h-7 w-72 font-mono text-xs"
        value={draft.definer}
        disabled={disabled}
        placeholder={mssql ? "WITH SCHEMABINDING" : "STRICT COST 100"}
        spellCheck={false}
        onChange={(e) => edit({ definer: e.target.value })}
      />
    </Field>
  );
  if (kind === "view" && mssql) {
    return <div className="flex flex-wrap items-end gap-x-5 gap-y-2 px-3 py-2.5">{options}</div>;
  }
  if (kind === "view") {
    return (
      <div className="flex flex-wrap items-end gap-x-5 gap-y-2 px-3 py-2.5">
        {flavor === "postgres" ? (
          <label className="flex h-7 items-center gap-2 text-xs">
            <Checkbox
              checked={draft.algorithm === "MATERIALIZED"}
              disabled={disabled}
              onCheckedChange={(v) => edit({ algorithm: v === true ? "MATERIALIZED" : "" })}
            />
            {t("objects.materialized")}
          </label>
        ) : (
          <Field label={t("objects.view_columns")}>
            <Input
              className="h-7 w-72 font-mono text-xs"
              value={draft.definer}
              disabled={disabled}
              placeholder="(a, b)"
              spellCheck={false}
              onChange={(e) => edit({ definer: e.target.value })}
            />
          </Field>
        )}
      </div>
    );
  }
  if (kind === "trigger") {
    return <TriggerFields draft={draft} conn={conn} database={database} disabled={disabled} edit={edit} definer={mssql ? options : null} free={mssql ? "mssql" : "sql"} />;
  }
  if (kind !== "procedure" && kind !== "function") return null;
  return (
    <div className="flex max-h-72 flex-col overflow-auto">
      <ParametersGrid tab={tab} kind={kind} draft={draft} conn={conn} database={database} disabled={disabled} edit={edit} modes={mssql ? (kind === "function" ? ["IN", "READONLY"] : ["IN", "OUTPUT", "READONLY"]) : ["IN", "OUT", "INOUT", "VARIADIC"]} type={mssql ? "int" : "integer"} />
      <div className="flex flex-wrap items-end gap-x-5 gap-y-2 border-t px-3 py-2.5">
        {kind === "function" && (
          <Field label={t("objects.returns")}>
            <Input
              className="h-7 w-44 font-mono text-xs"
              value={draft.returns}
              disabled={disabled}
              list={`${tab}-types`}
              spellCheck={false}
              onChange={(e) => edit({ returns: e.target.value })}
            />
          </Field>
        )}
        {!mssql && (
          <>
            <Field label={t("objects.language")}>
              <Input
                className="h-7 w-32 font-mono text-xs"
                value={draft.language}
                disabled={disabled}
                list={`${tab}-languages`}
                spellCheck={false}
                onChange={(e) => edit({ language: e.target.value })}
              />
              <datalist id={`${tab}-languages`}>
                {["plpgsql", "sql"].map((name) => (
                  <option key={name} value={name} />
                ))}
              </datalist>
            </Field>
            {kind === "function" && (
              <Field label={t("objects.volatility")}>
                <Choose
                  value={draft.dataAccess}
                  values={["VOLATILE", "STABLE", "IMMUTABLE"]}
                  disabled={disabled}
                  onChange={(dataAccess) => edit({ dataAccess, deterministic: dataAccess === "IMMUTABLE" })}
                />
              </Field>
            )}
            <Field label={t("objects.security")}>
              <Choose value={draft.security} values={["DEFINER", "INVOKER"]} disabled={disabled} onChange={(security) => edit({ security })} />
            </Field>
          </>
        )}
        {options}
      </div>
    </div>
  );
}

function TriggerFields(props: {
  draft: ObjectDesign;
  conn: number;
  database: string;
  disabled: boolean;
  edit: (change: Partial<ObjectDesign>) => void;
  definer: ReactNode;
  /** The event as text (`UPDATE OF a, b`, `INSERT OR UPDATE`), and
   *  `INSTEAD OF` as a time. */
  free?: "sql" | "mssql";
}) {
  const { draft, conn, database, disabled, edit, definer, free } = props;
  const { t } = useI18n();
  const objects = useConnections((s) => {
    const connection = connectionOf(s.list, conn);
    return connection?.databases.state === "loaded"
      ? connection.databases.value.find((d) => d.name === database)?.objects
      : undefined;
  });
  const tables = objects?.state === "loaded" ? objects.value.filter((o) => o.kind === "table").map((o) => o.name) : [];
  const idle = objects?.state === "idle";
  useEffect(() => {
    if (idle) useConnections.getState().loadObjects(conn, database);
  }, [idle, conn, database]);
  const choices = tables.includes(draft.table) || !draft.table ? tables : [draft.table, ...tables];
  return (
    <div className="flex flex-wrap items-end gap-x-5 gap-y-2 px-3 py-2.5">
      <Field label={t("objects.timing")}>
        <Choose
          value={draft.timing}
          values={free === "mssql" ? ["AFTER", "INSTEAD OF"] : free ? ["BEFORE", "AFTER", "INSTEAD OF"] : ["BEFORE", "AFTER"]}
          disabled={disabled}
          required
          onChange={(timing) => edit({ timing })}
        />
      </Field>
      <Field label={t("objects.event")}>
        {free ? (
          <Input
            className="h-7 w-64 font-mono text-xs"
            value={draft.event}
            disabled={disabled}
            list="trigger-events"
            spellCheck={false}
            onChange={(e) => edit({ event: e.target.value })}
          />
        ) : (
          <Choose
            value={draft.event}
            values={["INSERT", "UPDATE", "DELETE"]}
            disabled={disabled}
            required
            onChange={(event) => edit({ event })}
          />
        )}
        <datalist id="trigger-events">
          {["INSERT", "UPDATE", "DELETE", ...(free === "mssql" ? ["INSERT, UPDATE", "INSERT, UPDATE, DELETE"] : ["INSERT OR UPDATE", "UPDATE OF"])].map((e) => (
            <option key={e} value={e} />
          ))}
        </datalist>
      </Field>
      <Field label={t("objects.table")}>
        <Select value={draft.table || undefined} disabled={disabled} onValueChange={(table) => edit({ table })}>
          <SelectTrigger size="sm" className="h-7 w-56 text-xs">
            <SelectValue placeholder={t("objects.table_hint")} />
          </SelectTrigger>
          <SelectContent>
            {choices.map((name) => (
              <SelectItem key={name} value={name} className="text-xs">
                {name}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
      </Field>
      {definer}
    </div>
  );
}

const types = new Map<string, Promise<string[]>>();

/** Parameters of a routine, one row each. */
function ParametersGrid(props: {
  tab: string;
  kind: ObjectKind;
  draft: ObjectDesign;
  conn: number;
  database: string;
  disabled: boolean;
  edit: (change: Partial<ObjectDesign>) => void;
  /** The modes of a parameter, where functions have them too. */
  modes?: string[];
  /** The type of a new parameter. */
  type?: string;
}) {
  const { tab, kind, draft, conn, disabled, edit, modes, type = "int" } = props;
  const { t } = useI18n();
  const driver = useConnections((s) => connectionOf(s.list, conn)?.session.driver);
  const [typeList, setTypeList] = useState<string[]>([]);
  const [selected, setSelected] = useState<number | null>(null);
  useEffect(() => {
    if (!driver) return;
    let found = types.get(driver);
    if (!found) {
      found = designApi.choices(driver).then((c) => c.types);
      types.set(driver, found);
    }
    found.then(setTypeList, () => {});
  }, [driver]);

  const procedure = kind === "procedure" || !!modes;
  const list = draft.parameters;
  const set = (parameters: Parameter[]) => edit({ parameters });
  const change = (k: number, part: Partial<Parameter>) => set(list.map((p, i) => (i === k ? { ...p, ...part } : p)));
  const move = (step: number) => {
    if (selected === null) return;
    const to = selected + step;
    if (to < 0 || to >= list.length) return;
    const next = [...list];
    [next[selected], next[to]] = [next[to], next[selected]];
    set(next);
    setSelected(to);
  };
  const cell = "h-7 rounded-sm border-transparent bg-transparent px-1.5 text-xs shadow-none hover:border-input focus-visible:border-ring";

  return (
    <div>
      <datalist id={`${tab}-types`}>
        {typeList.map((type) => (
          <option key={type} value={type} />
        ))}
      </datalist>
      <div className="flex h-8 items-center gap-1 px-2">
        <span className="px-1 text-[11px] font-medium text-muted-foreground">{t("objects.parameters")}</span>
        <Button
          size="sm"
          variant="ghost"
          className="h-6 gap-1 text-xs"
          disabled={disabled}
          onClick={() => {
            set([...list, { mode: procedure ? "IN" : "", name: `p${list.length + 1}`, dataType: type }]);
            setSelected(list.length);
          }}
        >
          <Plus className="size-3.5" />
          {t("objects.add_parameter")}
        </Button>
        <Button
          size="sm"
          variant="ghost"
          className="h-6 gap-1 text-xs"
          disabled={disabled || selected === null}
          onClick={() => {
            if (selected === null) return;
            set(list.filter((_, i) => i !== selected));
            setSelected(null);
          }}
        >
          <Trash2 className="size-3.5" />
          {t("objects.remove_parameter")}
        </Button>
        <Button size="icon" variant="ghost" className="size-6" disabled={disabled || selected === null} onClick={() => move(-1)}>
          <ArrowUp className="size-3.5" />
        </Button>
        <Button size="icon" variant="ghost" className="size-6" disabled={disabled || selected === null} onClick={() => move(1)}>
          <ArrowDown className="size-3.5" />
        </Button>
      </div>
      {list.length === 0 ? (
        <p className="px-3 pb-2 text-xs text-muted-foreground">{t("objects.no_parameters")}</p>
      ) : (
        <table className="w-full border-collapse text-xs">
          <thead>
            <tr className="text-left text-[11px] text-muted-foreground">
              <th className="w-8 px-2 font-normal">#</th>
              {procedure && <th className="w-28 px-1.5 font-normal">{t("objects.mode")}</th>}
              <th className="w-56 px-1.5 font-normal">{t("objects.parameter_name")}</th>
              <th className="px-1.5 font-normal">{t("objects.parameter_type")}</th>
            </tr>
          </thead>
          <tbody>
            {list.map((p, k) => (
              <tr
                key={k}
                onClick={() => setSelected(k)}
                className={cn("border-t", selected === k ? "bg-accent/60" : "hover:bg-accent/30")}
              >
                <td className="px-2 text-muted-foreground tabular-nums">{k + 1}</td>
                {procedure && (
                  <td className="px-1">
                    <Select value={p.mode || "IN"} disabled={disabled} onValueChange={(mode) => change(k, { mode })}>
                      <SelectTrigger size="sm" className="h-7 w-24 border-transparent text-xs shadow-none hover:border-input">
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        {(modes ?? ["IN", "OUT", "INOUT"]).map((mode) => (
                          <SelectItem key={mode} value={mode} className="text-xs">
                            {mode}
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                  </td>
                )}
                <td className="px-1">
                  <Input
                    className={cn(cell, "font-mono")}
                    value={p.name}
                    disabled={disabled}
                    spellCheck={false}
                    onFocus={() => setSelected(k)}
                    onChange={(e) => change(k, { name: e.target.value })}
                  />
                </td>
                <td className="px-1">
                  <Input
                    className={cn(cell, "font-mono")}
                    value={p.dataType}
                    list={`${tab}-types`}
                    disabled={disabled}
                    spellCheck={false}
                    onFocus={() => setSelected(k)}
                    onChange={(e) => change(k, { dataType: e.target.value })}
                  />
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </div>
  );
}

function Field({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="grid gap-1">
      <span className="text-[11px] text-muted-foreground">{label}</span>
      {children}
    </div>
  );
}

/** A select of fixed words; empty for the server's default (or `none`). */
function Choose(props: {
  value: string;
  values: string[];
  disabled: boolean;
  onChange: (value: string) => void;
  /** No empty choice. */
  required?: boolean;
  /** The text of the empty choice. */
  none?: string;
}) {
  const { t } = useI18n();
  const known = props.values.includes(props.value) || !props.value ? props.values : [props.value, ...props.values];
  return (
    <Select
      value={props.value || DEFAULT}
      disabled={props.disabled}
      onValueChange={(value) => props.onChange(value === DEFAULT ? "" : value)}
    >
      <SelectTrigger size="sm" className="h-7 min-w-36 text-xs">
        <SelectValue />
      </SelectTrigger>
      <SelectContent>
        {!props.required && (
          <SelectItem value={DEFAULT} className="text-xs text-muted-foreground">
            {props.none ?? t("objects.server_default")}
          </SelectItem>
        )}
        {known.map((value) => (
          <SelectItem key={value} value={value} className="text-xs">
            {value}
          </SelectItem>
        ))}
      </SelectContent>
    </Select>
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
            <p className="px-3 text-xs text-muted-foreground">{t("objects.not_created")}</p>
          )}
        </div>
      </div>
    </div>
  );
}
