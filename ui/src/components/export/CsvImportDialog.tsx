import { FileUp, FolderOpen, Loader2, Square, TriangleAlert } from "lucide-react";
import { useEffect, useMemo, useState } from "react";

import { Message, Statement, size } from "@/components/export/ImportDialog";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { useI18n, type I18n } from "@/lib/i18n";
import {
  csvApi,
  importsApi,
  type CsvEncoding,
  type CsvFormat,
  type CsvOptions,
  type CsvPreview,
  type ImportFile,
  type InsertMode,
} from "@/lib/imports";
import { onWorkerEvent, requestId, type ImportIssue, type ImportProgress, type ImportSummary, type UnevenRows } from "@/lib/worker";
import { useApp } from "@/stores/app";
import { connectionOf, useConnections } from "@/stores/connections";
import { loadStructure } from "@/stores/tools";

import { TableSelect } from "./TableSelect";
import { TransactionNote } from "./TransactionNote";

/** The value of a column select that skips the column. */
const SKIP = "\u0000skip";
/** The value of the quote select for files without quotes. */
const NO_QUOTE = "none";
const DELIMITERS: [string, string][] = [
  [",", "csv.delimiter_comma"],
  [";", "csv.delimiter_semicolon"],
  ["\t", "csv.delimiter_tab"],
  ["|", "csv.delimiter_pipe"],
];
/** Preview rows shown; the preview reads more to find the format. */
const SHOWN_ROWS = 20;

type Running = { request: number; progress: ImportProgress | null };
type Outcome =
  | { kind: "done"; summary: ImportSummary }
  | { kind: "failed"; issue: ImportIssue }
  | { kind: "cancelled"; progress: ImportProgress | null };

/** For each column of the file, the table column of the same name, or
 *  without a header the one at the same place; each table column once. */
function autoMapping(preview: CsvPreview, columns: string[]): (string | null)[] {
  const used = new Set<string>();
  return Array.from({ length: preview.columns }, (_, at) => {
    const name = preview.header?.[at]?.trim().toLowerCase();
    const found = name !== undefined ? columns.find((c) => c.toLowerCase() === name) : columns[at];
    if (!found || used.has(found)) return null;
    used.add(found);
    return found;
  });
}

/** Adds the rows of a CSV file or an Excel sheet to a table: the format and the columns are
 *  chosen on a preview, the rows go in as INSERT statements of many rows,
 *  over a connection of their own, with progress and cancel. */
export function CsvImportDialog() {
  const i18n = useI18n();
  const { t, tf } = i18n;
  const target = useApp((s) => s.csvImport);
  const connection = useConnections((s) => (target ? connectionOf(s.list, target.conn) : undefined));
  const driver = connection?.session.driver;
  const [options, setOptions] = useState<CsvOptions | null>(null);
  const [columns, setColumns] = useState<string[] | null>(null);
  const [file, setFile] = useState<ImportFile | null>(null);
  const [preview, setPreview] = useState<CsvPreview | null>(null);
  const [mapping, setMapping] = useState<(string | null)[]>([]);
  const [emptyAsNull, setEmptyAsNull] = useState(true);
  const [nullText, setNullText] = useState("\\N");
  const [mode, setMode] = useState<InsertMode>("insert");
  const [stopOnError, setStopOnError] = useState(true);
  const [running, setRunning] = useState<Running | null>(null);
  const [outcome, setOutcome] = useState<Outcome | null>(null);
  const [error, setError] = useState<string | null>(null);

  /** Reads the file again as `format`; the mapping stays where it can. */
  const reread = async (path: string, format: CsvFormat | null, keepMapping: boolean, known = columns) => {
    setError(null);
    try {
      const next = await csvApi.preview(path, format);
      setPreview(next);
      setOutcome(null);
      if (known) {
        setMapping((now) => (keepMapping && now.length === next.columns ? now : autoMapping(next, known)));
      }
    } catch (e) {
      setError(String(e));
    }
  };

  // A new window starts empty and reads the columns of the table.
  useEffect(() => {
    setFile(null);
    setPreview(null);
    setMapping([]);
    setColumns(null);
    setRunning(null);
    setOutcome(null);
    setError(null);
    setMode("insert");
    if (!target) return;
    if (target.file) {
      setFile(target.file);
      // The columns are matched once those of the table are here.
      void reread(target.file.path, null, false, null);
    }
    if (!target.table) return;
    let live = true;
    loadStructure(target.conn, target.database, target.table, "table").then(
      (info) =>
        live &&
        setColumns(
          // Generated columns take no values.
          info.structure.columns.filter((c) => !/\bGENERATED\b/i.test(c.extra)).map((c) => c.name),
        ),
      (e) => live && setError(String(e)),
    );
    return () => {
      live = false;
    };
  }, [target]);

  useEffect(() => {
    if (driver) csvApi.options(driver).then(setOptions, (e) => setError(String(e)));
  }, [driver]);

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
            return null;
          });
        }
      }),
    [],
  );

  // Files dropped meanwhile must not change the import.
  useEffect(() => useApp.setState({ importRunning: running !== null }), [running]);

  const shownRows = useMemo(() => preview?.rows.slice(0, SHOWN_ROWS) ?? [], [preview]);

  if (!target) return null;

  const choose = async () => {
    setError(null);
    try {
      const chosen = await csvApi.pick();
      if (!chosen) return;
      setFile(chosen);
      await reread(chosen.path, null, false);
    } catch (e) {
      setError(String(e));
    }
  };

  const changeFormat = (change: Partial<CsvFormat>) => {
    if (!file || !preview) return;
    // The header decides the names the columns are matched by, and another
    // sheet has other columns.
    reread(file.path, { ...preview.format, ...change }, change.header === undefined && change.sheet === undefined);
  };

  // Columns found once the table's columns arrive after the file.
  if (preview && columns && mapping.length !== preview.columns) setMapping(autoMapping(preview, columns));

  const mapped = mapping.filter((c) => c !== null).length;
  const canStart = !!file && !!preview && !preview.decodeError && mapped > 0 && !running;

  const start = async () => {
    if (!file || !preview) return;
    const request = requestId();
    setOutcome(null);
    setError(null);
    // Before the start: a short import is over before the call returns.
    setRunning({ request, progress: null });
    try {
      await csvApi.start(target.conn, request, file.path, {
        format: preview.format,
        database: target.database,
        table: target.table,
        columns: mapping,
        emptyAsNull,
        nullText,
        mode,
        stopOnError,
      });
    } catch (e) {
      setRunning(null);
      setError(String(e));
    }
  };

  const progress = running?.progress;
  const share = progress && progress.total > 0 ? Math.min(1, progress.bytes / progress.total) : 0;
  const format = preview?.format;
  const usedColumns = new Set(mapping.filter((c): c is string => c !== null));

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open && !running) useApp.setState({ csvImport: null });
      }}
    >
      <DialogContent className="flex max-h-[92vh] flex-col sm:max-w-4xl" showCloseButton={!running}>
        <DialogHeader>
          <DialogTitle>
            {target.table ? tf("csv.title", { table: `${target.database}.${target.table}` }) : t("csv.title_open")}
          </DialogTitle>
          <DialogDescription>{t("csv.hint")}</DialogDescription>
        </DialogHeader>
        <TransactionNote conn={target.conn} text="import.open_transaction" />

        <fieldset disabled={running !== null} className="flex min-h-0 flex-col gap-3">
          {target.file && (
            <TableSelect
              connection={connection}
              database={target.database}
              table={target.table}
              like={target.file.name}
              onChange={(database, table) => useApp.setState({ csvImport: { ...target, file: file ?? target.file, database, table } })}
            />
          )}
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

          {format && (
            <div className="flex flex-wrap items-end gap-x-4 gap-y-2">
              {format.sheet !== null ? (
                <Choice label={t("csv.sheet")}>
                  <Select value={format.sheet} onValueChange={(sheet) => changeFormat({ sheet })}>
                    <SelectTrigger size="sm" className="w-56">
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      {preview?.sheets.map((name) => (
                        <SelectItem key={name} value={name}>
                          {name}
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                </Choice>
              ) : (
                <>
                  <Choice label={t("csv.encoding")}>
                    <Select value={format.encoding} onValueChange={(v) => changeFormat({ encoding: v as CsvEncoding })}>
                      <SelectTrigger size="sm" className="w-36">
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        {options?.encodings.map((e) => (
                          <SelectItem key={e.id} value={e.id}>
                            {e.label}
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                  </Choice>
                  <Choice label={t("csv.delimiter")}>
                    <Select value={format.delimiter} onValueChange={(delimiter) => changeFormat({ delimiter })}>
                      <SelectTrigger size="sm" className="w-36">
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        {DELIMITERS.map(([value, key]) => (
                          <SelectItem key={key} value={value}>
                            {t(key)}
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                  </Choice>
                  <Choice label={t("csv.quote")}>
                    <Select
                      value={format.quote ?? NO_QUOTE}
                      onValueChange={(v) => changeFormat({ quote: v === NO_QUOTE ? null : v })}
                    >
                      <SelectTrigger size="sm" className="w-28">
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        <SelectItem value={'"'}>"</SelectItem>
                        <SelectItem value="'">'</SelectItem>
                        <SelectItem value={NO_QUOTE}>{t("csv.quote_none")}</SelectItem>
                      </SelectContent>
                    </Select>
                  </Choice>
                </>
              )}
              <label className="flex h-8 items-center gap-2 text-sm">
                <Checkbox checked={format.header} onCheckedChange={(v) => changeFormat({ header: v === true })} />
                {t("csv.header")}
              </label>
            </div>
          )}

          {preview?.decodeError && <Message ok={false} text={tf("csv.decode_error", { error: preview.decodeError })} />}

          {preview && !preview.decodeError && target.table && (
            <div className="min-h-0 flex-1 overflow-auto rounded-md border">
              <table className="text-xs">
                <thead className="sticky top-0 z-10 bg-background">
                  <tr>
                    {mapping.map((column, at) => (
                      <th key={at} className="min-w-36 border-b border-r p-1 text-left align-top font-normal last:border-r-0">
                        <Select
                          value={column ?? SKIP}
                          onValueChange={(v) =>
                            setMapping((now) => now.map((c, k) => (k === at ? (v === SKIP ? null : v) : c)))
                          }
                        >
                          <SelectTrigger size="sm" className={`h-7 w-full ${column ? "" : "text-muted-foreground"}`}>
                            <SelectValue />
                          </SelectTrigger>
                          <SelectContent>
                            <SelectItem value={SKIP}>{t("csv.skip")}</SelectItem>
                            {columns?.map((name) => (
                              <SelectItem key={name} value={name} disabled={usedColumns.has(name) && name !== column}>
                                {name}
                              </SelectItem>
                            ))}
                          </SelectContent>
                        </Select>
                        <p className="mt-1 truncate px-1 text-muted-foreground" title={preview.header?.[at]}>
                          {preview.header ? (preview.header[at] ?? "") : tf("csv.column", { number: at + 1 })}
                        </p>
                      </th>
                    ))}
                  </tr>
                </thead>
                <tbody className="selectable font-mono">
                  {shownRows.map((row, r) => (
                    <tr key={r} className="border-b last:border-b-0">
                      {mapping.map((column, at) => (
                        <td
                          key={at}
                          className={`max-w-64 truncate border-r px-2 py-0.5 last:border-r-0 ${column ? "" : "text-muted-foreground/60"}`}
                          title={row[at]}
                        >
                          {row[at] ?? ""}
                        </td>
                      ))}
                    </tr>
                  ))}
                </tbody>
              </table>
              {shownRows.length === 0 && <p className="p-3 text-xs text-muted-foreground">{t("csv.no_rows")}</p>}
            </div>
          )}

          {preview && !preview.decodeError && !outcome && (
            <UnevenNote uneven={preview.uneven} text="csv.uneven_preview" i18n={i18n} />
          )}

          {preview && !preview.decodeError && (
            <div className="grid grid-cols-[auto_1fr] items-center gap-x-4 gap-y-2">
              <span />
              <label className="flex items-center gap-2 text-sm">
                <Checkbox checked={emptyAsNull} onCheckedChange={(v) => setEmptyAsNull(v === true)} />
                {t("csv.empty_as_null")}
              </label>
              <Label htmlFor="csv-null" className="text-sm font-normal">
                {t("csv.null_text")}
              </Label>
              <Input
                id="csv-null"
                className="h-8 w-40 font-mono"
                placeholder={t("csv.null_text_none")}
                value={nullText}
                onChange={(e) => setNullText(e.target.value)}
              />
              {options && options.modes.length > 1 && (
                <>
                  <Label className="text-sm font-normal">{t("csv.mode")}</Label>
                  <Select value={mode} onValueChange={(v) => setMode(v as InsertMode)}>
                    <SelectTrigger size="sm" className="w-fit min-w-64">
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      {options.modes.map((m) => (
                        <SelectItem key={m} value={m}>
                          {t(`csv.mode_${m}`)}
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                </>
              )}
              <span />
              <label className="flex items-center gap-2 text-sm">
                <Checkbox checked={stopOnError} onCheckedChange={(v) => setStopOnError(v === true)} />
                {t("import.stop_on_error")}
              </label>
            </div>
          )}
        </fieldset>

        {running && (
          <div className="flex flex-col gap-1.5">
            <div className="h-1.5 overflow-hidden rounded-full bg-muted">
              <div className="h-full bg-primary transition-[width]" style={{ width: `${Math.round(share * 100)}%` }} />
            </div>
            <p className="flex items-center gap-1.5 truncate text-xs text-muted-foreground">
              <Loader2 className="size-3.5 shrink-0 animate-spin" />
              {progress
                ? tf("csv.running", {
                    read: size(progress.bytes),
                    total: size(progress.total),
                    rows: progress.rows,
                    errors: progress.errors,
                  })
                : t("import.starting")}
            </p>
          </div>
        )}
        {error && <Message ok={false} text={error} />}
        {outcome && <OutcomeView outcome={outcome} sheet={format?.sheet != null} i18n={i18n} />}

        <div className="flex items-center justify-end gap-2">
          {preview && !running && (
            <span className="mr-auto text-xs text-muted-foreground">
              {tf("csv.mapped", { mapped, columns: preview.columns })}
            </span>
          )}
          {running ? (
            <Button variant="outline" onClick={() => importsApi.cancel(running.request)}>
              <Square className="size-4" />
              {t("common.cancel")}
            </Button>
          ) : (
            <Button onClick={start} disabled={!canStart}>
              <FileUp className="size-4" />
              {t("import.start")}
            </Button>
          )}
        </div>
      </DialogContent>
    </Dialog>
  );
}

function Choice({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <div className="grid gap-1">
      <Label className="text-xs font-normal text-muted-foreground">{label}</Label>
      {children}
    </div>
  );
}

/** Says which rows of the file have too few or too many fields; `text` is
 *  a text key. */
function UnevenNote({ uneven, text, i18n }: { uneven: UnevenRows; text: string; i18n: I18n }) {
  if (uneven.rows === 0) return null;
  const lines = uneven.lines.join(", ") + (uneven.rows > uneven.lines.length ? ", …" : "");
  return (
    <p className="selectable flex items-start gap-1.5 rounded-md bg-warning/10 px-3 py-2 text-xs">
      <TriangleAlert className="mt-px size-3.5 shrink-0 text-warning" />
      {i18n.tf(text, { rows: uneven.rows, expected: uneven.expected, lines })}
    </p>
  );
}

/** `sheet`: the rows were those of an Excel sheet, not lines of a file. */
function OutcomeView({ outcome, sheet, i18n }: { outcome: Outcome; sheet: boolean; i18n: I18n }) {
  const { t, tf } = i18n;
  switch (outcome.kind) {
    case "cancelled":
      return <Message ok={false} text={tf("csv.cancelled", { rows: outcome.progress?.rows ?? 0 })} />;
    case "failed":
      return (
        <div className="flex flex-col gap-1.5">
          <Message
            ok={false}
            text={
              outcome.issue.line
                ? tf(sheet ? "csv.failed_at_row" : "csv.failed_at", { line: outcome.issue.line, error: outcome.issue.message })
                : tf("import.failed", { error: outcome.issue.message })
            }
          />
          {outcome.issue.statement && <Statement text={outcome.issue.statement} />}
          {outcome.issue.line && <p className="text-xs text-muted-foreground">{t("csv.failed_hint")}</p>}
        </div>
      );
    case "done": {
      const { rows, errors, issues, uneven } = outcome.summary;
      return (
        <div className="flex min-h-0 flex-col gap-1.5">
          <Message ok={errors === 0} text={errors === 0 ? tf("csv.done", { rows }) : tf("csv.done_errors", { rows, errors })} />
          <UnevenNote uneven={uneven} text="csv.uneven_done" i18n={i18n} />
          {issues.length > 0 && (
            <div className="selectable max-h-32 overflow-y-auto rounded-md border text-xs">
              {issues.map((issue, k) => (
                <div key={k} className="border-b px-2 py-1 last:border-b-0">
                  <p className="text-destructive">
                    {issue.line ? `${tf(sheet ? "csv.from_row" : "csv.from_line", { line: issue.line })}: ` : ""}
                    {issue.message}
                  </p>
                </div>
              ))}
            </div>
          )}
        </div>
      );
    }
  }
}
