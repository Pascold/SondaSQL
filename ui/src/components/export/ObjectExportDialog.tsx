import { CircleCheck, CircleX, Loader2, Save, Square } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { useI18n } from "@/lib/i18n";
import { exportsApi, type DumpContent, type ExportJob } from "@/lib/results";
import { cn } from "@/lib/utils";
import { onWorkerEvent, requestId, type ExportProgress, type WorkerEvent } from "@/lib/worker";
import { useApp } from "@/stores/app";
import { useDriver } from "@/stores/drivers";
import { connectionOf, useConnections } from "@/stores/connections";

import { TransactionNote } from "./TransactionNote";

type Running = { request: number; path: string; progress: ExportProgress | null };
type Exported = Extract<WorkerEvent, { type: "exported" }>;
type Outcome = { ok: boolean; text: string };

/** Exports a whole database, or a whole table or view, to a file: SQL with
 *  structure, data or both, or one table as CSV or an Excel file. The core writes the file
 *  in the background and reports its progress. */
export function ObjectExportDialog() {
  const { t, tf } = useI18n();
  const target = useApp((s) => s.objectExport);
  const csvDefaults = useApp((s) => s.exportOptions.csv);
  const database = useConnections((s) => {
    if (!target) return undefined;
    const databases = connectionOf(s.list, target.conn)?.databases;
    return databases?.state === "loaded" ? databases.value.find((d) => d.name === target.database) : undefined;
  });

  const [format, setFormat] = useState<"sql" | "csv" | "xlsx">("sql");
  const [content, setContent] = useState<DumpContent>("structureAndData");
  const [chosen, setChosen] = useState<Set<string>>(new Set());
  const [routines, setRoutines] = useState(true);
  const [dropObjects, setDropObjects] = useState(true);
  const [createDatabase, setCreateDatabase] = useState(false);
  const [privileges, setPrivileges] = useState(true);
  // Only databases a script can make and switch to (not PostgreSQL schemas
  // or SQLite files).
  const driverInfo = useDriver(target?.conn);
  const [rowsPerInsert, setRowsPerInsert] = useState(100);
  const [running, setRunning] = useState<Running | null>(null);
  const ended = useRef<Exported | null>(null);
  const [outcome, setOutcome] = useState<Outcome | null>(null);

  // Tables and views of the database, loaded if the tree has not yet.
  const objects = database?.objects;
  const tables = useMemo(
    () => (objects?.state === "loaded" ? objects.value.filter((o) => o.kind === "table" || o.kind === "view") : []),
    [objects],
  );
  useEffect(() => {
    if (target && !target.table && objects?.state === "idle") {
      useConnections.getState().loadObjects(target.conn, target.database);
    }
  }, [target, objects?.state]);

  // A new target starts with everything chosen.
  useEffect(() => {
    setFormat("sql");
    setOutcome(null);
    setRunning(null);
    setCreateDatabase(false);
  }, [target]);
  useEffect(() => setChosen(new Set(tables.map((o) => o.name))), [tables]);

  const finish = useCallback(
    (event: Exported, path: string) => {
      if ("Ok" in event.result) {
        const { objects, rows, cut } = event.result.Ok;
        const note = cut > 0 ? ` ${tf("export.cut", { count: cut })}` : "";
        setOutcome({ ok: true, text: tf("dump.done", { objects, rows, path }) + note });
      } else {
        setOutcome({
          ok: false,
          text: event.cancelled ? t("dump.cancelled") : tf("dump.failed", { error: event.result.Err }),
        });
      }
    },
    [t, tf],
  );

  useEffect(
    () =>
      onWorkerEvent((event) => {
        if (event.type === "exportProgress") {
          setRunning((r) => (r && r.request === event.request ? { ...r, progress: event.progress } : r));
        } else if (event.type === "exported") {
          ended.current = event;
          setRunning((r) => {
            if (!r || r.request !== event.request) return r;
            finish(event, r.path);
            return null;
          });
        }
      }),
    [finish],
  );

  if (!target) return null;
  const single = target.table;
  const sql = format === "sql";

  const start = async () => {
    if (!single && chosen.size === 0) {
      setOutcome({ ok: false, text: t("dump.nothing") });
      return;
    }
    const job: ExportJob = sql
      ? {
          kind: "sql",
          database: target.database,
          options: {
            content,
            // Everything chosen is sent as "all", so new tables are not missed.
            objects: single ? [single] : chosen.size === tables.length ? [] : [...chosen],
            routines: !single && routines,
            dropObjects,
            createDatabase,
            privileges,
            rowsPerInsert,
          },
        }
      : format === "csv"
        ? { kind: "csv", database: target.database, table: single!, options: csvDefaults }
        : { kind: "xlsx", database: target.database, table: single! };
    const request = requestId();
    setOutcome(null);
    try {
      const path = await exportsApi.start(target.conn, request, job);
      if (!path) return;
      // A short export is over before the call returns.
      if (ended.current?.request === request) finish(ended.current, path);
      else setRunning({ request, path, progress: null });
    } catch (error) {
      setOutcome({ ok: false, text: tf("dump.failed", { error: String(error) }) });
    }
  };

  const progress = running?.progress;
  const share = progress && progress.total > 0 ? Math.min(1, progress.done / progress.total) : 0;

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        // A running export is stopped with its button first.
        if (!open && !running) useApp.setState({ objectExport: null });
      }}
    >
      <DialogContent className="sm:max-w-lg" showCloseButton={!running}>
        <DialogHeader>
          <DialogTitle>
            {single
              ? tf("dump.title_table", { table: `${target.database}.${single}` })
              : tf("dump.title_database", { database: target.database })}
          </DialogTitle>
          {single && <DialogDescription>{t("dump.whole_table")}</DialogDescription>}
        </DialogHeader>

        <TransactionNote conn={target.conn} text="dump.open_transaction" />

        <fieldset disabled={running !== null} className="grid grid-cols-[9rem_1fr] items-center gap-x-4 gap-y-3">
          {single && (
            <>
              <Label>{t("export.format")}</Label>
              <Segments
                value={format}
                onChange={(v) => setFormat(v as "sql" | "csv" | "xlsx")}
                items={[
                  ["sql", "SQL"],
                  ["csv", "CSV"],
                  ["xlsx", "Excel"],
                ]}
              />
            </>
          )}
          {sql ? (
            <>
              <Label>{t("dump.content")}</Label>
              <Select value={content} onValueChange={(v) => setContent(v as DumpContent)}>
                <SelectTrigger className="w-full">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="structureAndData">{t("dump.content_both")}</SelectItem>
                  <SelectItem value="structure">{t("dump.content_structure")}</SelectItem>
                  <SelectItem value="data">{t("dump.content_data")}</SelectItem>
                </SelectContent>
              </Select>

              {!single && (
                <>
                  <Label className="self-start pt-1">{t("dump.objects")}</Label>
                  <div className="flex min-w-0 flex-col gap-1.5">
                    <div className="flex items-center gap-2 text-xs text-muted-foreground">
                      {tf("dump.objects_count", { chosen: chosen.size, total: tables.length })}
                      <button type="button" className="text-primary hover:underline" onClick={() => setChosen(new Set(tables.map((o) => o.name)))}>
                        {t("dump.select_all")}
                      </button>
                      <button type="button" className="text-primary hover:underline" onClick={() => setChosen(new Set())}>
                        {t("dump.select_none")}
                      </button>
                    </div>
                    <div className="max-h-44 overflow-y-auto rounded-md border p-1.5">
                      {objects?.state !== "loaded" ? (
                        <Loader2 className="m-1 size-4 animate-spin text-muted-foreground" />
                      ) : (
                        tables.map((o) => (
                          <label key={o.name} className="flex cursor-pointer items-center gap-2 rounded px-1.5 py-0.5 hover:bg-accent/60">
                            <Checkbox
                              checked={chosen.has(o.name)}
                              onCheckedChange={(value) => {
                                const next = new Set(chosen);
                                if (value === true) next.add(o.name);
                                else next.delete(o.name);
                                setChosen(next);
                              }}
                            />
                            <span className="truncate font-mono text-xs">{o.name}</span>
                            {o.kind === "view" && <span className="ml-auto text-[11px] text-muted-foreground">{t("tree.view")}</span>}
                          </label>
                        ))
                      )}
                    </div>
                  </div>
                </>
              )}

              <span />
              <div className="flex flex-col gap-2">
                {!single && (
                  <Check checked={routines} onChange={setRoutines} disabled={content === "data"} label={t("dump.routines")} />
                )}
                <Check checked={dropObjects} onChange={setDropObjects} disabled={content === "data"} label={t("dump.drop")} />
                {(!driverInfo || (driverInfo.createsDatabases && !driverInfo.schemas)) && (
                  <Check checked={createDatabase} onChange={setCreateDatabase} label={t("dump.create_database")} />
                )}
                {driverInfo?.dumpsPrivileges && (
                  <Check checked={privileges} onChange={setPrivileges} disabled={content === "data"} label={t("dump.privileges")} />
                )}
              </div>

              <Label htmlFor="dump-rows">{t("export.rows_per_insert")}</Label>
              <Input
                id="dump-rows"
                type="number"
                min={1}
                className="w-28"
                disabled={content === "structure"}
                value={rowsPerInsert}
                onChange={(e) => setRowsPerInsert(Math.max(1, Number.parseInt(e.target.value, 10) || 1))}
              />
            </>
          ) : (
            <>
              <span />
              <p className="text-xs text-muted-foreground">{t(format === "csv" ? "dump.csv_hint" : "export.hint_xlsx")}</p>
            </>
          )}
        </fieldset>

        {running && (
          <div className="flex flex-col gap-1.5">
            <div className="h-1.5 overflow-hidden rounded-full bg-muted">
              <div className="h-full bg-primary transition-[width]" style={{ width: `${Math.round(share * 100)}%` }} />
            </div>
            <p className="flex items-center gap-1.5 truncate text-xs text-muted-foreground">
              <Loader2 className="size-3.5 shrink-0 animate-spin" />
              {progress ? tf("dump.running", { ...progress }) : running.path}
            </p>
          </div>
        )}
        {outcome && (
          <p className={cn("selectable flex items-start gap-1.5 text-xs break-all", outcome.ok ? "text-success" : "text-destructive")}>
            {outcome.ok ? <CircleCheck className="mt-px size-3.5 shrink-0" /> : <CircleX className="mt-px size-3.5 shrink-0" />}
            {outcome.text}
          </p>
        )}

        <div className="flex justify-end gap-2">
          {running ? (
            <Button variant="outline" onClick={() => exportsApi.cancel(running.request)}>
              <Square className="size-4" />
              {t("common.cancel")}
            </Button>
          ) : (
            <Button onClick={start}>
              <Save className="size-4" />
              {t("dump.start")}
            </Button>
          )}
        </div>
      </DialogContent>
    </Dialog>
  );
}

function Segments(props: { value: string; onChange: (value: string) => void; items: [string, string][] }) {
  return (
    <div className="flex rounded-md border p-0.5">
      {props.items.map(([value, label]) => (
        <button
          key={value}
          type="button"
          onClick={() => props.onChange(value)}
          className={cn(
            "flex-1 rounded px-3 py-1 text-xs",
            props.value === value ? "bg-accent font-medium" : "text-muted-foreground hover:text-foreground",
          )}
        >
          {label}
        </button>
      ))}
    </div>
  );
}

function Check(props: { checked: boolean; onChange: (checked: boolean) => void; label: string; disabled?: boolean }) {
  return (
    <label className={cn("flex items-center gap-2 text-sm", props.disabled && "opacity-50")}>
      <Checkbox
        checked={props.checked && !props.disabled}
        disabled={props.disabled}
        onCheckedChange={(value) => props.onChange(value === true)}
      />
      {props.label}
    </label>
  );
}
