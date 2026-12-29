import { ArrowRight, CircleCheck, CircleX, CopyPlus, Loader2, Square, TriangleAlert } from "lucide-react";
import { useEffect, useMemo, useState } from "react";

import { DatabaseSelect } from "@/components/shell/DatabaseSelect";
import { SessionMark } from "@/components/shell/SessionMark";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Label } from "@/components/ui/label";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { useI18n } from "@/lib/i18n";
import { exportsApi, type CopyJob, type DumpContent } from "@/lib/results";
import { cn } from "@/lib/utils";
import {
  onWorkerEvent,
  requestId,
  type CollationChange,
  type ConnId,
  type DbObject,
  type ExportProgress,
  type ImportIssue,
} from "@/lib/worker";
import { useApp } from "@/stores/app";
import { connectionOf, tableDatabases, useConnections, type Connection } from "@/stores/connections";
import { useDriver } from "@/stores/drivers";

import { TransactionNote } from "./TransactionNote";

type Running = { request: number; conn: ConnId; database: string; progress: ExportProgress | null };
type Outcome = { ok: boolean; text: string; issues: ImportIssue[] };

const isTable = (o: DbObject) => o.kind === "table" || o.kind === "view";

/** The tables and views of a database, `null` while they are not known. */
function tablesOf(connection: Connection | undefined, database: string): DbObject[] | null {
  if (connection?.databases.state !== "loaded") return null;
  const objects = connection.databases.value.find((d) => d.name === database)?.objects;
  return objects?.state === "loaded" ? objects.value.filter(isTable) : null;
}

/** Copies tables to another database or server of the same type. The core
 *  reads and writes at the same time, without a file between. */
export function CopyTablesDialog() {
  const source = useApp((s) => s.copyTables);
  return source ? <CopyWindow key={`${source.conn}/${source.database}/${source.table}`} source={source} /> : null;
}

function CopyWindow({ source }: { source: { conn: number; database: string; table: string | null } }) {
  const { t, tf } = useI18n();
  const list = useConnections((s) => s.list);
  const from = connectionOf(list, source.conn);
  const driver = useDriver(source.conn);
  // Only a database of the same type reads the same statements.
  const targets = list.filter((c) => c.session.driver === from?.session.driver);

  const [conn, setConn] = useState<ConnId | null>(null);
  const [database, setDatabase] = useState("");
  const [content, setContent] = useState<DumpContent>("structureAndData");
  /** `null`: everything. */
  const [chosen, setChosen] = useState<Set<string> | null>(source.table ? new Set([source.table]) : null);
  const [routines, setRoutines] = useState(false);
  const [replace, setReplace] = useState(false);
  const [running, setRunning] = useState<Running | null>(null);
  const [outcome, setOutcome] = useState<Outcome | null>(null);
  /** Collations the target does not have: the copy waits for a yes. */
  const [changes, setChanges] = useState<CollationChange[]>([]);

  const to = conn !== null ? connectionOf(list, conn) : undefined;
  const ours = useMemo(() => tablesOf(from, source.database), [from, source.database]);
  const theirs = useMemo(() => tablesOf(to, database), [to, database]);

  // What a finished copy says is about that choice only.
  useEffect(() => {
    setOutcome(null);
    setChanges([]);
  }, [conn, database, content, chosen, routines]);

  // The tree may not have read the source yet; the target is read anew.
  useEffect(() => {
    useConnections.getState().loadObjects(source.conn, source.database);
  }, [source]);
  useEffect(() => {
    if (conn !== null && database) useConnections.getState().loadObjects(conn, database);
  }, [conn, database]);

  useEffect(
    () =>
      onWorkerEvent((event) => {
        if (event.type === "exportProgress") {
          setRunning((r) => (r && r.request === event.request ? { ...r, progress: event.progress } : r));
        } else if (event.type === "copied") {
          setRunning((r) => {
            if (!r || r.request !== event.request) return r;
            if (event.collations.length > 0) {
              // What was chosen stays: it goes on after a yes.
              setChanges(event.collations);
              return null;
            }
            if ("Ok" in event.result) {
              const { objects, rows, issues } = event.result.Ok;
              setOutcome({ ok: true, text: tf("copy.done", { objects, rows }), issues });
            } else {
              const { message, statement } = event.result.Err;
              setOutcome({
                ok: false,
                text: event.cancelled ? t("copy.cancelled") : tf("copy.failed", { error: message }),
                issues: statement ? [{ line: null, statement, message }] : [],
              });
            }
            setReplace(false);
            useConnections.getState().loadObjects(r.conn, r.database);
            return null;
          });
        }
      }),
    [t, tf],
  );

  const structure = content !== "data";
  const offered = (ours ?? []).filter((o) => structure || o.kind === "table");
  const all = chosen === null;
  const copied = offered.filter((o) => all || chosen.has(o.name));
  const sameName = (a: string, b: string) => (driver?.schemas ? a === b : a.toLowerCase() === b.toLowerCase());
  const known = theirs !== null;
  const has = (name: string) => (theirs ?? []).some((o) => sameName(o.name, name));
  const there = known && structure ? copied.filter((o) => has(o.name)).map((o) => o.name) : [];
  const missing = known && !structure ? copied.filter((o) => !has(o.name)).map((o) => o.name) : [];
  const onItself = conn === source.conn && database === source.database;
  const ready = conn !== null && known && !onItself && copied.length > 0 && missing.length === 0 && (there.length === 0 || replace);

  const toggle = (name: string, on: boolean) => {
    const next = new Set(all ? offered.map((o) => o.name) : chosen);
    if (on) next.add(name);
    else next.delete(name);
    setChosen(next.size === (ours ?? []).length ? null : next);
  };

  const start = async () => {
    if (conn === null) return;
    const job: CopyJob = {
      database: source.database,
      toDatabase: database,
      content,
      objects: all ? [] : copied.map((o) => o.name),
      routines: all && structure && routines,
      replace: structure && replace,
      collations: Object.fromEntries(changes.map((c) => [c.from, c.to])),
    };
    const request = requestId();
    setOutcome(null);
    setChanges([]);
    setRunning({ request, conn, database, progress: null });
    try {
      await exportsApi.copyTables(source.conn, request, conn, job);
    } catch (error) {
      setRunning(null);
      setOutcome({ ok: false, text: tf("copy.failed", { error: String(error) }), issues: [] });
    }
  };

  const names = (list: string[]) => (list.length > 8 ? `${list.slice(0, 8).join(", ")}… (${list.length})` : list.join(", "));
  const shown = (connection: Connection | undefined, name: string) =>
    tableDatabases(connection).find((d) => d.name === name)?.label ?? name;
  const progress = running?.progress;
  const share = progress && progress.total > 0 ? Math.min(1, progress.done / progress.total) : 0;

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        // A running copy is stopped with its button first.
        if (!open && !running) useApp.setState({ copyTables: null });
      }}
    >
      <DialogContent className="sm:max-w-xl" showCloseButton={!running}>
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2">
            <CopyPlus className="size-4" />
            {t("copy.title")}
          </DialogTitle>
          <DialogDescription>{t("copy.text")}</DialogDescription>
        </DialogHeader>

        <TransactionNote conn={source.conn} text="copy.open_transaction" />

        <fieldset disabled={running !== null} className="grid grid-cols-[8rem_minmax(0,1fr)] items-center gap-x-4 gap-y-3">
          <Label>{t("copy.from")}</Label>
          <span className="flex min-w-0 items-center gap-2 text-sm">
            <span className="truncate">
              {from?.session.name}: {shown(from, source.database)}
            </span>
            {from && <SessionMark session={from.session} />}
          </span>

          <Label>{t("copy.to")}</Label>
          <Select
            value={conn !== null ? String(conn) : ""}
            onValueChange={(v) => {
              setConn(Number(v));
              setDatabase("");
              setReplace(false);
            }}
          >
            <SelectTrigger className="w-full" aria-label={t("copy.to")}>
              <SelectValue placeholder={t("compare.choose")} />
            </SelectTrigger>
            <SelectContent>
              {targets.map((c) => (
                <SelectItem key={c.id} value={String(c.id)} disabled={c.session.read_only}>
                  {c.session.name}
                  <SessionMark session={c.session} />
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
          <Label>{t("compare.database")}</Label>
          <DatabaseSelect
            connection={to}
            value={database}
            onChange={(v) => {
              setDatabase(v);
              setReplace(false);
            }}
          />

          <Label>{t("dump.content")}</Label>
          <Select
            value={content}
            onValueChange={(v) => {
              setContent(v as DumpContent);
              setReplace(false);
            }}
          >
            <SelectTrigger className="w-full" aria-label={t("dump.content")}>
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="structureAndData">{t("dump.content_both")}</SelectItem>
              <SelectItem value="structure">{t("dump.content_structure")}</SelectItem>
              <SelectItem value="data">{t("copy.content_data")}</SelectItem>
            </SelectContent>
          </Select>

          <Label className="self-start pt-1">{t("dump.objects")}</Label>
          <div className="flex min-w-0 flex-col gap-1.5">
            <div className="flex items-center gap-2 text-xs text-muted-foreground">
              {tf("dump.objects_count", { chosen: copied.length, total: offered.length })}
              <button type="button" className="text-primary hover:underline" onClick={() => setChosen(null)}>
                {t("dump.select_all")}
              </button>
              <button type="button" className="text-primary hover:underline" onClick={() => setChosen(new Set())}>
                {t("dump.select_none")}
              </button>
            </div>
            <div className="max-h-40 overflow-y-auto rounded-md border p-1.5">
              {ours === null ? (
                <Loader2 className="m-1 size-4 animate-spin text-muted-foreground" />
              ) : (
                offered.map((o) => (
                  <label key={o.name} className="flex cursor-pointer items-center gap-2 rounded px-1.5 py-0.5 hover:bg-accent/60">
                    <Checkbox checked={all || chosen.has(o.name)} onCheckedChange={(value) => toggle(o.name, value === true)} />
                    <span className="truncate font-mono text-xs">{o.name}</span>
                    {o.kind === "view" && <span className="ml-auto text-[11px] text-muted-foreground">{t("tree.view")}</span>}
                  </label>
                ))
              )}
            </div>
            {structure && (
              <label className={cn("flex items-center gap-2 text-sm", !all && "opacity-50")}>
                <Checkbox checked={routines && all} disabled={!all} onCheckedChange={(value) => setRoutines(value === true)} />
                {t("dump.routines")}
              </label>
            )}
          </div>
        </fieldset>

        {!running && onItself && <p className="text-xs text-destructive">{t("copy.on_itself")}</p>}
        {!running && !onItself && missing.length > 0 && (
          <p className="selectable text-xs break-words text-destructive">{tf("copy.missing", { names: names(missing) })}</p>
        )}
        {!running && !onItself && !outcome?.ok && there.length > 0 && (
          <div className="flex flex-col gap-2 rounded-md bg-warning/10 px-3 py-2 text-xs">
            <p className="selectable flex items-start gap-1.5 break-words">
              <TriangleAlert className="mt-px size-3.5 shrink-0 text-warning" />
              <span className="min-w-0">
                {tf("copy.there", { target: `${to?.session.name}: ${shown(to, database)}`, names: names(there) })}
                {driver?.schemas && ` ${t("copy.there_cascade")}`}
              </span>
            </p>
            <label className="flex items-center gap-2 font-medium">
              <Checkbox checked={replace} onCheckedChange={(value) => setReplace(value === true)} />
              {t("copy.replace")}
            </label>
          </div>
        )}

        {!running && changes.length > 0 && (
          <div className="flex flex-col gap-1.5 rounded-md bg-warning/10 px-3 py-2 text-xs">
            <p className="flex items-start gap-1.5">
              <TriangleAlert className="mt-px size-3.5 shrink-0 text-warning" />
              {t("copy.collations")}
            </p>
            <div className="selectable max-h-32 overflow-y-auto pl-5">
              {changes.map((c) => (
                <div key={c.from} className="py-0.5 break-words">
                  <p className="font-mono text-[11px]">{tf("copy.collation_use", { from: c.from, to: c.to })}</p>
                  <p className="text-muted-foreground">{tf("copy.collation_objects", { names: names(c.objects) })}</p>
                </div>
              ))}
            </div>
            <p className="pl-5">{t("copy.collations_hint")}</p>
          </div>
        )}

        {running && (
          <div className="flex flex-col gap-1.5">
            <div className="h-1.5 overflow-hidden rounded-full bg-muted">
              <div className="h-full bg-primary transition-[width]" style={{ width: `${Math.round(share * 100)}%` }} />
            </div>
            <p className="flex items-center gap-1.5 truncate text-xs text-muted-foreground">
              <Loader2 className="size-3.5 shrink-0 animate-spin" />
              {progress ? tf("dump.running", { ...progress }) : t("tree.loading")}
            </p>
          </div>
        )}
        {outcome && (
          <div className="flex min-w-0 flex-col gap-1.5 text-xs">
            <p className={cn("selectable flex items-start gap-1.5 break-words", outcome.ok ? "text-success" : "text-destructive")}>
              {outcome.ok ? <CircleCheck className="mt-px size-3.5 shrink-0" /> : <CircleX className="mt-px size-3.5 shrink-0" />}
              <span className="min-w-0">{outcome.text}</span>
            </p>
            {outcome.issues.length > 0 && (
              <div className="selectable max-h-32 overflow-y-auto rounded-md border p-2">
                <p className="pb-1">{t(outcome.ok ? "copy.keys" : "copy.partial")}</p>
                {outcome.issues.map((issue, k) => (
                  <div key={k} className="py-0.5">
                    <p className="font-mono text-[11px] break-all text-muted-foreground">{issue.statement}</p>
                    {outcome.ok && <p className="text-destructive">{issue.message}</p>}
                  </div>
                ))}
              </div>
            )}
          </div>
        )}

        <div className="flex justify-end gap-2">
          {running ? (
            <Button variant="outline" onClick={() => exportsApi.cancel(running.request)}>
              <Square className="size-4" />
              {t("common.cancel")}
            </Button>
          ) : outcome?.ok ? (
            <Button onClick={() => useApp.setState({ copyTables: null })}>{t("common.close")}</Button>
          ) : (
            <Button onClick={start} disabled={!ready} variant={there.length > 0 ? "destructive" : "default"}>
              <ArrowRight className="size-4" />
              {t(changes.length > 0 ? "copy.collations_agree" : there.length > 0 ? "copy.start_replace" : "copy.start")}
            </Button>
          )}
        </div>
      </DialogContent>
    </Dialog>
  );
}
