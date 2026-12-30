import { Copy, Diff, Loader2, Save, Square, SquareTerminal, TriangleAlert } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import { TransactionNote } from "@/components/export/TransactionNote";
import { SqlViewer } from "@/components/query/SqlViewer";
import { SyntaxOf } from "@/components/query/syntax";
import { DatabaseSelect } from "@/components/shell/DatabaseSelect";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Label } from "@/components/ui/label";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { useI18n } from "@/lib/i18n";
import { exportsApi, type CompareJob } from "@/lib/results";
import { cn } from "@/lib/utils";
import { onWorkerEvent, requestId, type ConnId, type DataComparison, type RowDifference } from "@/lib/worker";
import { showError, useApp } from "@/stores/app";
import { connectionOf, useConnections } from "@/stores/connections";
import { useTabs } from "@/stores/tabs";

import { tablesOf } from "./CompareDialog";

/** `path`: the statements go to this file. */
type Running = { request: number; path: string | null; rows: number };
type Ended = { request: number; result: { Ok: DataComparison } | { Err: string }; cancelled: boolean };

const CHANGE_COLORS: Record<RowDifference["change"], string> = {
  added: "text-success",
  changed: "text-warning",
  removed: "text-destructive",
};

/** Compares the rows of a table with those of another one and writes what
 *  makes the other one hold the same. */
export function DataCompareDialog() {
  const { t, tf } = useI18n();
  const source = useApp((s) => s.compareData);
  const list = useConnections((s) => s.list);
  const sourceConnection = source ? connectionOf(list, source.conn) : undefined;
  const driver = sourceConnection?.session.driver ?? "";
  // Only a database of the same type reads the same statements.
  const targets = list.filter((c) => c.session.driver === driver);

  const [conn, setConn] = useState<ConnId | null>(null);
  const [database, setDatabase] = useState("");
  const [table, setTable] = useState("");
  const [tables, setTables] = useState<string[] | null>(null);
  const [ignore, setIgnore] = useState<string[]>([]);
  const [deleteExtra, setDeleteExtra] = useState(false);
  const [running, setRunning] = useState<Running | null>(null);
  const [result, setResult] = useState<DataComparison | null>(null);
  const [stale, setStale] = useState(false);
  const [view, setView] = useState<"rows" | "sql">("rows");
  const [message, setMessage] = useState<{ ok: boolean; text: string } | null>(null);
  const ended = useRef<Ended | null>(null);

  const forget = () => {
    setResult(null);
    setMessage(null);
    setIgnore([]);
    setStale(false);
  };
  useEffect(() => {
    if (!source) return;
    setConn(source.conn);
    setDatabase("");
    setTable("");
    setDeleteExtra(false);
    setRunning(null);
    setView("rows");
    forget();
  }, [source]);

  // The table of the same name is chosen at once.
  useEffect(() => {
    setTables(null);
    if (conn === null || !database || !source) return;
    let live = true;
    tablesOf(conn, database).then(
      (names) => {
        if (!live) return;
        setTables(names);
        const name = source.table.toLowerCase();
        setTable(names.find((n) => n === source.table) ?? names.find((n) => n.toLowerCase() === name) ?? "");
      },
      () => live && setTables([]),
    );
    return () => {
      live = false;
    };
  }, [conn, database, source]);

  const finish = (event: Ended, path: string | null) => {
    if ("Err" in event.result) {
      const text = event.cancelled ? t("compare_data.cancelled") : tf("compare_data.failed", { error: event.result.Err });
      setMessage({ ok: false, text });
      return;
    }
    const found = event.result.Ok;
    setResult(found);
    setStale(false);
    if (path !== null) setMessage({ ok: true, text: tf("compare_data.saved", { count: found.statements, path }) });
  };
  const finishNow = useRef(finish);
  finishNow.current = finish;
  useEffect(
    () =>
      onWorkerEvent((event) => {
        if (event.type === "exportProgress") {
          setRunning((r) => (r && r.request === event.request ? { ...r, rows: event.progress.rows } : r));
        } else if (event.type === "dataCompared") {
          ended.current = event;
          setRunning((r) => {
            if (!r || r.request !== event.request) return r;
            finishNow.current(event, r.path);
            return null;
          });
        }
      }),
    [],
  );

  if (!source) return null;
  const close = () => useApp.setState({ compareData: null });
  const targetConnection = conn !== null ? connectionOf(list, conn) : undefined;
  const sameAsSource = conn === source.conn && database === source.database && table === source.table;
  const ready = conn !== null && database !== "" && table !== "" && !sameAsSource;

  const start = async (toFile: boolean) => {
    if (conn === null) return;
    const job: CompareJob = {
      database: source.database,
      table: source.table,
      toDatabase: database,
      toTable: table,
      ignore,
      deleteExtra,
    };
    const request = requestId();
    setMessage(null);
    try {
      if (toFile) {
        const path = await exportsApi.saveComparison(source.conn, request, conn, job);
        if (path === null) return;
        // A short one is over before the call returns.
        if (ended.current?.request === request) finish(ended.current, path);
        else setRunning({ request, path, rows: 0 });
      } else {
        setResult(null);
        setRunning({ request, path: null, rows: 0 });
        await exportsApi.compareData(source.conn, request, conn, job);
      }
    } catch (error) {
      setRunning(null);
      setMessage({ ok: false, text: tf("compare_data.failed", { error: String(error) }) });
    }
  };

  const target = `${targetConnection?.session.name ?? ""}: ${database}.${table}`;
  const openInQuery = () => {
    if (conn === null || !result) return;
    useTabs.getState().openQuery(conn, database, result.script);
    close();
  };
  const differing = result?.columns.filter((c) => c.rows > 0) ?? [];
  const different = result ? result.added + result.changed + result.removed : 0;

  return (
    <Dialog open onOpenChange={(open) => !open && !running && close()}>
      <DialogContent className="flex max-h-[92vh] flex-col sm:max-w-4xl" showCloseButton={!running}>
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2">
            <Diff className="size-4" />
            {t("compare_data.title")}
          </DialogTitle>
          <DialogDescription>
            {tf("compare_data.text", { source: `${sourceConnection?.session.name ?? ""}: ${source.database}.${source.table}` })}
          </DialogDescription>
        </DialogHeader>
        <TransactionNote conn={source.conn} text="compare_data.open_transaction" />
        {conn !== null && conn !== source.conn && <TransactionNote conn={conn} text="compare_data.open_transaction" />}

        <fieldset disabled={running !== null} className="grid grid-cols-[8rem_1fr] items-center gap-x-3 gap-y-2 text-sm">
          <Label>{t("compare.connection")}</Label>
          <Select
            value={conn !== null ? String(conn) : ""}
            onValueChange={(v) => {
              setConn(Number(v));
              setDatabase("");
              setTable("");
              forget();
            }}
          >
            <SelectTrigger className="h-8 w-full" aria-label={t("compare.connection")}>
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {targets.map((c) => (
                <SelectItem key={c.id} value={String(c.id)}>
                  {c.session.name}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
          <Label>{t("compare.database")}</Label>
          <DatabaseSelect
            connection={targetConnection}
            value={database}
            onChange={(v) => {
              setDatabase(v);
              forget();
            }}
          />
          <Label>{t("compare.table")}</Label>
          <Select
            value={table}
            disabled={!tables}
            onValueChange={(v) => {
              setTable(v);
              forget();
            }}
          >
            <SelectTrigger className="h-8 w-full" aria-label={t("compare.table")}>
              <SelectValue placeholder={t("compare.choose")} />
            </SelectTrigger>
            <SelectContent>
              {tables?.map((name) => (
                <SelectItem key={name} value={name}>
                  {name}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
          <span />
          <label className="flex items-center gap-2 text-xs">
            <Checkbox
              checked={deleteExtra}
              onCheckedChange={(v) => {
                setDeleteExtra(v === true);
                setStale(true);
              }}
            />
            {t("compare_data.delete_extra")}
          </label>
        </fieldset>
        {sameAsSource && <p className="text-xs text-muted-foreground">{t("compare.same_place")}</p>}

        {running && (
          <p className="flex items-center gap-1.5 text-xs text-muted-foreground">
            <Loader2 className="size-3.5 animate-spin" />
            {tf("compare_data.running", { rows: running.rows })}
          </p>
        )}
        {message && (
          <p className={cn("selectable text-xs break-all", message.ok ? "text-success" : "text-destructive")}>{message.text}</p>
        )}

        {result && (
          <div className="flex min-h-0 flex-col gap-2 overflow-y-auto *:shrink-0" data-comparison>
            <div className="grid grid-cols-4 gap-2 text-center">
              {(["added", "changed", "removed", "same"] as const).map((kind) => (
                <div key={kind} className="rounded-md border px-2 py-1">
                  <p className={cn("text-base font-semibold tabular-nums", kind !== "same" && result[kind] > 0 && CHANGE_COLORS[kind])}>
                    {result[kind]}
                  </p>
                  <p className="text-xs text-muted-foreground">{t(`compare_data.${kind}`)}</p>
                </div>
              ))}
            </div>
            {result.onlyHere.length > 0 && (
              <Note text={tf("compare_data.only_here", { columns: result.onlyHere.join(", ") })} />
            )}
            {result.onlyThere.length > 0 && (
              <Note text={tf("compare_data.only_there", { columns: result.onlyThere.join(", ") })} />
            )}
            {differing.length > 0 && (
              <div className="flex max-h-20 flex-wrap items-center gap-x-3 gap-y-1 overflow-y-auto text-xs">
                <span className="text-muted-foreground">{t("compare_data.columns")}</span>
                {differing.map((column) => (
                  <label key={column.name} className="flex items-center gap-1.5">
                    <Checkbox
                      disabled={running !== null}
                      checked={!ignore.includes(column.name)}
                      onCheckedChange={(v) => {
                        setIgnore((now) => (v === true ? now.filter((n) => n !== column.name) : [...now, column.name]));
                        setStale(true);
                      }}
                    />
                    <span className="font-mono">{column.name}</span>
                    <span className="text-muted-foreground tabular-nums">{column.rows}</span>
                  </label>
                ))}
              </div>
            )}
            {different === 0 ? (
              <p className="text-sm text-success">{t("compare_data.equal")}</p>
            ) : (
              <>
                <div className="flex w-fit rounded-md border p-0.5">
                  {(["rows", "sql"] as const).map((name) => (
                    <button
                      key={name}
                      type="button"
                      onClick={() => setView(name)}
                      className={cn(
                        "rounded px-3 py-1 text-xs",
                        view === name ? "bg-accent font-medium" : "text-muted-foreground hover:text-foreground",
                      )}
                    >
                      {name === "rows" ? t("compare_data.rows") : `SQL (${result.statements})`}
                    </button>
                  ))}
                </div>
                {view === "rows" ? (
                  <Differences result={result} shownOf={different} />
                ) : result.statements === 0 ? (
                  <p className="text-xs text-muted-foreground">{t("compare_data.no_statements")}</p>
                ) : result.complete ? (
                  <SyntaxOf conn={conn}>
                    <div className="h-72 overflow-hidden rounded-md border">
                      <SqlViewer key={result.script} text={result.script} />
                    </div>
                  </SyntaxOf>
                ) : (
                  <p className="text-xs text-warning">{tf("compare_data.too_long", { count: result.statements })}</p>
                )}
              </>
            )}
            {stale ? (
              <p className="text-xs text-warning">{t("compare_data.stale")}</p>
            ) : (
              result.statements > 0 && <p className="text-xs text-muted-foreground">{tf("compare_data.review", { target })}</p>
            )}
          </div>
        )}

        <DialogFooter>
          {running ? (
            <Button variant="outline" onClick={() => exportsApi.cancel(running.request)}>
              <Square className="size-4" />
              {t("common.cancel")}
            </Button>
          ) : (
            <>
              {result && result.statements > 0 && !stale && (
                <>
                  <Button variant="outline" onClick={() => start(true)}>
                    <Save className="size-3.5" />
                    {t("compare_data.save")}
                  </Button>
                  {result.complete && (
                    <>
                      <Button variant="outline" onClick={() => navigator.clipboard.writeText(result.script).catch(showError)}>
                        <Copy className="size-3.5" />
                        {t("compare.copy")}
                      </Button>
                      <Button variant="outline" onClick={openInQuery}>
                        <SquareTerminal className="size-3.5" />
                        {t("compare.open_query")}
                      </Button>
                    </>
                  )}
                </>
              )}
              <Button disabled={!ready} onClick={() => start(false)}>
                {t("compare.run")}
              </Button>
            </>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

function Note({ text }: { text: string }) {
  return (
    <p className="flex items-start gap-1.5 text-xs text-muted-foreground">
      <TriangleAlert className="mt-px size-3.5 shrink-0 text-warning" />
      {text}
    </p>
  );
}

/** The rows that differ: the old and the new value of each changed cell. */
function Differences({ result, shownOf }: { result: DataComparison; shownOf: number }) {
  const { t, tf } = useI18n();
  return (
    <>
      <div className="max-h-72 overflow-auto rounded-md border">
        <table className="w-full text-xs">
          <thead className="sticky top-0 bg-background text-left text-muted-foreground">
            <tr>
              <th className="border-b px-2 py-1 font-normal" />
              <th className="border-b px-2 py-1 font-normal" title={result.key.join(", ")}>
                {t("compare_data.key")}
              </th>
              <th className="w-full border-b px-2 py-1 font-normal">{t("compare_data.values")}</th>
            </tr>
          </thead>
          <tbody className="selectable align-top">
            {result.rows.map((row, at) => (
              <tr key={at} className="border-b last:border-b-0">
                <td className={cn("px-2 py-1 whitespace-nowrap", CHANGE_COLORS[row.change])}>{t(`compare_data.${row.change}`)}</td>
                <td className="max-w-56 truncate px-2 py-1 font-mono" title={row.key.join(", ")}>
                  {row.key.join(", ")}
                </td>
                <td className="px-2 py-1 font-mono break-all">
                  {row.cells.map((cell) => (
                    <span key={cell.column} className="mr-3 inline-block">
                      <span className="text-muted-foreground">{cell.column}: </span>
                      {row.change !== "added" && (
                        <span className={row.change === "changed" ? "text-destructive line-through" : undefined}>
                          <Cell value={cell.from} />
                        </span>
                      )}
                      {row.change === "changed" && " → "}
                      {row.change !== "removed" && <Cell value={cell.to} />}
                    </span>
                  ))}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      {result.rows.length < shownOf && (
        <p className="text-xs text-muted-foreground">{tf("compare_data.shown", { rows: result.rows.length })}</p>
      )}
    </>
  );
}

function Cell({ value }: { value: string | null }) {
  if (value === null) return <span className="text-muted-foreground italic">NULL</span>;
  return value === "" ? <span className="text-muted-foreground">''</span> : value;
}
