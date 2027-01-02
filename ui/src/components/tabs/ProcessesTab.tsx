import { CircleX, Loader2, OctagonX, RefreshCw, Square } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";

import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { useI18n } from "@/lib/i18n";
import { resultsApi } from "@/lib/results";
import { execute, toolsApi } from "@/lib/tools";
import { cn } from "@/lib/utils";
import { connectionOf, useConnections } from "@/stores/connections";
import { useDriver } from "@/stores/drivers";

/** Seconds between two reads of the list. */
const EVERY = 5;

interface List {
  columns: string[];
  rows: (string | null)[][];
}

type Kill = { id: number; queryOnly: boolean };

/** The connections of a server with what they run, read again every few
 *  seconds; a statement or a whole connection can be stopped. */
export function ProcessesTab({ conn }: { conn: number }) {
  const { t, tf } = useI18n();
  const connection = useConnections((s) => connectionOf(s.list, conn));
  const driver = connection?.session.driver;
  const killsQueries = useDriver(conn)?.killsQueries ?? true;
  const [list, setList] = useState<List | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [unsupported, setUnsupported] = useState(false);
  const [loading, setLoading] = useState(false);
  const [auto, setAuto] = useState(true);
  const [hideSleeping, setHideSleeping] = useState(true);
  const [selected, setSelected] = useState<number | null>(null);
  const [kill, setKill] = useState<Kill | null>(null);
  const busy = useRef(false);

  const load = useCallback(async () => {
    if (!driver || busy.current) return;
    busy.current = true;
    setLoading(true);
    try {
      const statements = await toolsApi.processStatements(driver);
      if (!statements) {
        setUnsupported(true);
        return;
      }
      const done = await execute(conn, null, [statements.list], true);
      const rows = done.done[0]?.outcomes.find((o) => o.kind === "rows");
      if (done.error || !rows || rows.kind !== "rows") {
        setError(done.error ?? t("processes.no_list"));
        return;
      }
      const result = rows.result;
      try {
        const read = await resultsApi.rows(result.id, 0, result.rowCount);
        setList({ columns: result.columns.map((c) => c.name), rows: read.map((r) => r.cells) });
        setError(null);
      } finally {
        resultsApi.release(result.id);
      }
    } catch (e) {
      setError(String(e));
    } finally {
      busy.current = false;
      setLoading(false);
    }
  }, [conn, driver, t]);

  useEffect(() => {
    load();
    if (!auto) return;
    const timer = setInterval(load, EVERY * 1000);
    return () => clearInterval(timer);
  }, [load, auto]);

  const column = (name: string) => list?.columns.findIndex((c) => c.toLowerCase() === name) ?? -1;
  const idColumn = column("id");
  const commandColumn = column("command");
  const shown = (list?.rows ?? [])
    .map((cells, index) => ({ cells, index }))
    .filter(({ cells }) => !hideSleeping || commandColumn < 0 || cells[commandColumn] !== "Sleep");
  const selectedId = selected !== null && idColumn >= 0 ? Number(list?.rows[selected]?.[idColumn]) : null;
  const canKill = selectedId !== null && Number.isFinite(selectedId);

  const runKill = async ({ id, queryOnly }: Kill) => {
    if (!driver) return;
    try {
      const statement = await toolsApi.killStatement(driver, id, queryOnly);
      if (!statement) return;
      // The kill waits for nothing else on this connection.
      const done = await execute(conn, null, [statement]);
      if (done.error) setError(done.error);
      setSelected(null);
      load();
    } catch (e) {
      setError(String(e));
    }
  };

  if (unsupported) {
    return <p className="p-6 text-sm text-muted-foreground">{t("processes.unsupported")}</p>;
  }

  return (
    <div className="flex h-full flex-col">
      <div className="flex h-10 shrink-0 items-center gap-2 border-b px-2 text-xs">
        <Button size="sm" variant="ghost" className="h-7 gap-1.5" onClick={load} disabled={loading}>
          {loading ? <Loader2 className="size-3.5 animate-spin" /> : <RefreshCw className="size-3.5" />}
          {t("menu.refresh")}
        </Button>
        <label className="flex items-center gap-1.5">
          <Checkbox checked={auto} onCheckedChange={(v) => setAuto(v === true)} />
          {tf("processes.auto", { seconds: EVERY })}
        </label>
        <label className="flex items-center gap-1.5">
          <Checkbox checked={hideSleeping} onCheckedChange={(v) => setHideSleeping(v === true)} />
          {t("processes.hide_sleeping")}
        </label>
        <div className="mx-1 h-4 w-px bg-border" />
        {killsQueries && (
          <Button
            size="sm"
            variant="ghost"
            className="h-7 gap-1.5"
            disabled={!canKill}
            onClick={() => canKill && setKill({ id: selectedId!, queryOnly: true })}
          >
            <Square className="size-3.5" />
            {t("processes.kill_query")}
          </Button>
        )}
        <Button
          size="sm"
          variant="ghost"
          className="h-7 gap-1.5 text-destructive"
          disabled={!canKill}
          onClick={() => canKill && setKill({ id: selectedId!, queryOnly: false })}
        >
          <OctagonX className="size-3.5" />
          {t("processes.kill_connection")}
        </Button>
        <span className="ml-auto truncate text-muted-foreground">
          {list && tf("processes.count", { shown: shown.length, total: list.rows.length })}
        </span>
      </div>
      {error && (
        <p className="selectable flex shrink-0 items-start gap-1.5 border-b px-3 py-1.5 text-xs text-destructive">
          <CircleX className="mt-px size-3.5 shrink-0" />
          {error}
        </p>
      )}
      <div className="min-h-0 flex-1 overflow-auto">
        {list && (
          <table className="w-full border-collapse font-mono text-xs">
            <thead className="sticky top-0 bg-sidebar">
              <tr>
                {list.columns.map((name) => (
                  <th key={name} className="border-b px-2 py-1 text-left font-medium whitespace-nowrap">
                    {name}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {shown.map(({ cells, index }) => (
                <tr
                  key={`${cells[idColumn] ?? index}`}
                  onMouseDown={() => setSelected(index)}
                  className={cn("cursor-default", selected === index ? "bg-accent" : "hover:bg-accent/50")}
                >
                  {cells.map((cell, k) => (
                    <td
                      key={k}
                      className={cn("max-w-md truncate border-b px-2 py-0.5", cell === null && "text-muted-foreground italic")}
                      title={cell ?? undefined}
                    >
                      {cell ?? "NULL"}
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </div>

      <AlertDialog open={kill !== null} onOpenChange={(open) => !open && setKill(null)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>
              {kill && tf(kill.queryOnly ? "processes.kill_query_title" : "processes.kill_connection_title", { id: kill.id })}
            </AlertDialogTitle>
            <AlertDialogDescription>
              {kill && t(kill.queryOnly ? "processes.kill_query_text" : "processes.kill_connection_text")}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
            <AlertDialogAction variant="destructive" onClick={() => kill && runKill(kill)}>
              {kill && t(kill.queryOnly ? "processes.kill_query" : "processes.kill_connection")}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}
