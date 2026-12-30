import { CircleCheck, CircleX, FileUp, FolderOpen, Loader2, Square } from "lucide-react";
import { useEffect, useState } from "react";

import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Label } from "@/components/ui/label";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { useI18n, type I18n } from "@/lib/i18n";
import { importsApi, type ImportFile } from "@/lib/imports";
import { cn } from "@/lib/utils";
import { onWorkerEvent, requestId, type ImportIssue, type ImportProgress, type ImportSummary } from "@/lib/worker";
import { useApp } from "@/stores/app";
import { connectionOf, useConnections } from "@/stores/connections";

import { TransactionNote } from "./TransactionNote";

/** The value of the database list for the session's default database. */
const DEFAULT_DATABASE = "\u0000default";

type Running = { request: number; progress: ImportProgress | null };
type Outcome =
  | { kind: "done"; summary: ImportSummary }
  | { kind: "failed"; issue: ImportIssue }
  | { kind: "cancelled"; progress: ImportProgress | null };

/** "12.5 MB" */
export function size(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
  return `${(bytes / 1024 / 1024 / 1024).toFixed(2)} GB`;
}

/** Runs the statements of an SQL file, such as a dump, over a connection
 *  of its own, with progress, cancel and the failed statements listed. */
export function ImportDialog() {
  const i18n = useI18n();
  const { t, tf } = i18n;
  const target = useApp((s) => s.importTarget);
  const connection = useConnections((s) => (target ? connectionOf(s.list, target.conn) : undefined));
  const [file, setFile] = useState<ImportFile | null>(null);
  const [database, setDatabase] = useState<string | null>(null);
  const [stopOnError, setStopOnError] = useState(true);
  const [running, setRunning] = useState<Running | null>(null);
  const [outcome, setOutcome] = useState<Outcome | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    setFile(null);
    setDatabase(target?.database ?? null);
    setRunning(null);
    setOutcome(null);
    setError(null);
  }, [target]);

  useEffect(
    () =>
      onWorkerEvent((event) => {
        if (event.type === "importProgress") {
          setRunning((r) => (r && r.request === event.request ? { ...r, progress: event.progress } : r));
        } else if (event.type === "imported") {
          setRunning((r) => {
            if (!r || r.request !== event.request) return r;
            if ("Ok" in event.result) setOutcome({ kind: "done", summary: event.result.Ok });
            else if (event.cancelled) setOutcome({ kind: "cancelled", progress: r.progress });
            else setOutcome({ kind: "failed", issue: event.result.Err });
            // Tables and databases the file made show up in the tree.
            const target = useApp.getState().importTarget;
            if (target) useConnections.getState().refresh({ kind: "server", conn: target.conn });
            return null;
          });
        }
      }),
    [],
  );

  // Files dropped meanwhile must not change the import.
  useEffect(() => useApp.setState({ importRunning: running !== null }), [running]);
  const dropped = useApp((s) => s.importDropped);
  useEffect(() => {
    if (!dropped) return;
    setFile(dropped);
    setOutcome(null);
    setError(null);
    useApp.setState({ importDropped: null });
  }, [dropped]);

  if (!target) return null;
  const databases = connection?.databases.state === "loaded" ? connection.databases.value.map((d) => d.name) : [];

  const choose = async () => {
    setError(null);
    try {
      const chosen = await importsApi.pick();
      if (chosen) {
        setFile(chosen);
        setOutcome(null);
      }
    } catch (e) {
      setError(String(e));
    }
  };

  const start = async () => {
    if (!file) return;
    const request = requestId();
    setOutcome(null);
    setError(null);
    // Before the start: a short import is over before the call returns.
    setRunning({ request, progress: null });
    try {
      await importsApi.start(target.conn, request, file.path, { database, stopOnError });
    } catch (e) {
      setRunning(null);
      setError(String(e));
    }
  };

  const progress = running?.progress;
  const share = progress && progress.total > 0 ? Math.min(1, progress.bytes / progress.total) : 0;

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        // A running import is stopped with its button first.
        if (!open && !running) useApp.setState({ importTarget: null });
      }}
    >
      <DialogContent className="sm:max-w-xl" showCloseButton={!running}>
        <DialogHeader>
          <DialogTitle>{tf("import.title", { session: connection?.session.name ?? "" })}</DialogTitle>
          <DialogDescription>{t("import.hint")}</DialogDescription>
        </DialogHeader>
        <TransactionNote conn={target.conn} text="import.open_transaction" />

        <fieldset disabled={running !== null} className="grid grid-cols-[9rem_1fr] items-center gap-x-4 gap-y-3">
          <Label>{t("import.file")}</Label>
          <div className="flex min-w-0 items-center gap-2">
            <Button variant="outline" size="sm" onClick={choose}>
              <FolderOpen className="size-4" />
              {t("import.choose")}
            </Button>
            {file ? (
              <span className="min-w-0 truncate text-xs" title={file.path}>
                <span className="font-mono">{file.name}</span>
                <span className="text-muted-foreground"> · {size(file.size)}</span>
              </span>
            ) : (
              <span className="text-xs text-muted-foreground">{t("import.no_file")}</span>
            )}
          </div>

          <Label>{t("import.database")}</Label>
          <Select value={database ?? DEFAULT_DATABASE} onValueChange={(v) => setDatabase(v === DEFAULT_DATABASE ? null : v)}>
            <SelectTrigger className="w-full">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value={DEFAULT_DATABASE}>{t("import.default_database")}</SelectItem>
              {databases.map((name) => (
                <SelectItem key={name} value={name}>
                  {name}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>

          <span />
          <label className="flex items-center gap-2 text-sm">
            <Checkbox checked={stopOnError} onCheckedChange={(value) => setStopOnError(value === true)} />
            {t("import.stop_on_error")}
          </label>
        </fieldset>

        {running && (
          <div className="flex flex-col gap-1.5">
            <div className="h-1.5 overflow-hidden rounded-full bg-muted">
              <div className="h-full bg-primary transition-[width]" style={{ width: `${Math.round(share * 100)}%` }} />
            </div>
            <p className="flex items-center gap-1.5 truncate text-xs text-muted-foreground">
              <Loader2 className="size-3.5 shrink-0 animate-spin" />
              {progress ? progressText(i18n, progress) : t("import.starting")}
            </p>
          </div>
        )}
        {error && <Message ok={false} text={error} />}
        {outcome && <OutcomeView outcome={outcome} i18n={i18n} />}

        <div className="flex justify-end gap-2">
          {running ? (
            <Button variant="outline" onClick={() => importsApi.cancel(running.request)}>
              <Square className="size-4" />
              {t("common.cancel")}
            </Button>
          ) : (
            <Button onClick={start} disabled={!file}>
              <FileUp className="size-4" />
              {t("import.start")}
            </Button>
          )}
        </div>
      </DialogContent>
    </Dialog>
  );
}

function progressText({ tf }: I18n, progress: ImportProgress): string {
  return tf("import.running", {
    read: size(progress.bytes),
    total: size(progress.total),
    statements: progress.statements,
    errors: progress.errors,
  });
}

function OutcomeView({ outcome, i18n }: { outcome: Outcome; i18n: I18n }) {
  const { t, tf } = i18n;
  switch (outcome.kind) {
    case "cancelled":
      return (
        <Message
          ok={false}
          text={tf("import.cancelled", { statements: outcome.progress?.statements ?? 0 })}
        />
      );
    case "failed":
      return (
        <div className="flex flex-col gap-1.5">
          <Message
            ok={false}
            text={
              outcome.issue.line
                ? tf("import.failed_at", { line: outcome.issue.line, error: outcome.issue.message })
                : tf("import.failed", { error: outcome.issue.message })
            }
          />
          {outcome.issue.statement && <Statement text={outcome.issue.statement} />}
          {outcome.issue.line && <p className="text-xs text-muted-foreground">{t("import.failed_hint")}</p>}
        </div>
      );
    case "done": {
      const { statements, errors, issues } = outcome.summary;
      return (
        <div className="flex min-h-0 flex-col gap-1.5">
          <Message
            ok={errors === 0}
            text={errors === 0 ? tf("import.done", { statements }) : tf("import.done_errors", { statements, errors })}
          />
          {issues.length > 0 && (
            <div className="selectable max-h-48 overflow-y-auto rounded-md border text-xs">
              {issues.map((issue, k) => (
                <div key={k} className="border-b px-2 py-1 last:border-b-0">
                  <p className="text-destructive">
                    {issue.line ? `${tf("import.line", { line: issue.line })}: ` : ""}
                    {issue.message}
                  </p>
                  {issue.statement && <p className="truncate font-mono text-muted-foreground">{issue.statement}</p>}
                </div>
              ))}
              {errors > issues.length && (
                <p className="px-2 py-1 text-muted-foreground">{tf("import.more_errors", { count: errors - issues.length })}</p>
              )}
            </div>
          )}
        </div>
      );
    }
  }
}

export function Statement({ text }: { text: string }) {
  return <p className="selectable truncate rounded-md border bg-muted/40 px-2 py-1 font-mono text-xs" title={text}>{text}</p>;
}

export function Message({ ok, text }: { ok: boolean; text: string }) {
  return (
    <p className={cn("selectable flex items-start gap-1.5 text-xs break-all", ok ? "text-success" : "text-destructive")}>
      {ok ? <CircleCheck className="mt-px size-3.5 shrink-0" /> : <CircleX className="mt-px size-3.5 shrink-0" />}
      {text}
    </p>
  );
}
