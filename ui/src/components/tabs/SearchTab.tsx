import { CircleX, Loader2, Search, Square, Table2 } from "lucide-react";
import { useRef, useState } from "react";

import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { adminApi, readRows, type SearchColumns, type SearchMatch, type TableSearch } from "@/lib/admin";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { sendToWorker, type RequestId } from "@/lib/worker";
import { connectionOf, useConnections } from "@/stores/connections";
import { filterDataTab } from "@/stores/data";
import { useDriver } from "@/stores/drivers";
import { useTabs } from "@/stores/tabs";

const MATCHES: SearchMatch[] = ["contains", "exact", "startsWith", "regex"];
const SCOPES: SearchColumns[] = ["text", "all"];

/** What one table gave. */
interface Found {
  search: TableSearch;
  count: number | null;
  error: string | null;
}

interface Progress {
  done: number;
  total: number;
  table: string;
}

/** Finds text in the tables of a database: one count per table, and a
 *  click opens the matching rows in the Data tab. */
export function SearchTab({ conn, database }: { conn: number; database: string }) {
  const { t, tf } = useI18n();
  const driver = useConnections((s) => connectionOf(s.list, conn)?.session.driver);
  const info = useDriver(conn);
  const matches = info?.searchRegex === false ? MATCHES.filter((m) => m !== "regex") : MATCHES;
  // Names of a database with schemas are found only from inside it.
  const inside = info?.schemas ? database : null;
  const [text, setText] = useState("");
  const [matching, setMatching] = useState<SearchMatch>("contains");
  const [columns, setColumns] = useState<SearchColumns>("text");
  const [found, setFound] = useState<Found[] | null>(null);
  const [progress, setProgress] = useState<Progress | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [seconds, setSeconds] = useState<number | null>(null);
  // How far a search got that was stopped.
  const [stopped, setStopped] = useState<{ done: number; total: number } | null>(null);
  const stop = useRef(false);
  // The count that runs now or waits: cancelling stops only that.
  const request = useRef<RequestId | null>(null);
  const onRequest = (id: RequestId) => {
    request.current = id;
  };

  const running = progress !== null;

  const run = async () => {
    if (!driver || !text || running) return;
    stop.current = false;
    setError(null);
    setFound([]);
    setStopped(null);
    setSeconds(null);
    const started = performance.now();
    setProgress({ done: 0, total: 0, table: "" });
    const at = { done: 0, total: 0 };
    try {
      const listing = await adminApi.searchColumns(driver, database);
      if (!listing) {
        setError(t("search.unsupported"));
        return;
      }
      const read = await readRows(conn, inside, listing, onRequest);
      const list = read.rows.map((row) => ({ table: row[0] ?? "", column: row[1] ?? "", dataType: row[2] ?? "" }));
      const plan = await adminApi.searchPlan(driver, database, list, { text, matching, columns });
      const results: Found[] = [];
      at.total = plan.length;
      for (const [k, search] of plan.entries()) {
        if (stop.current) break;
        setProgress({ done: k, total: plan.length, table: search.table });
        try {
          const counted = await readRows(conn, inside, search.statement, onRequest);
          // A stopped count has no rows: the table was not searched.
          if (stop.current) break;
          results.push({ search, count: Number(counted.rows[0]?.[0] ?? 0), error: null });
        } catch (e) {
          if (stop.current) break;
          results.push({ search, count: null, error: String(e) });
        }
        at.done = k + 1;
        setFound([...results]);
      }
    } catch (e) {
      setError(String(e));
    } finally {
      if (stop.current) setStopped(at);
      setProgress(null);
      setSeconds((performance.now() - started) / 1000);
    }
  };

  const cancel = () => {
    stop.current = true;
    if (request.current !== null) sendToWorker({ type: "cancel", conn, request: request.current }).catch(() => {});
  };

  const open = (search: TableSearch) => {
    const node = { kind: "object" as const, conn, database, object: { kind: "table" as const, name: search.table } };
    const tabs = useTabs.getState();
    tabs.openNode(node, true);
    const id = useTabs.getState().active;
    if (!id) return;
    tabs.setView(id, "data");
    filterDataTab(id, search.condition);
  };

  const hits = (found ?? []).filter((f) => f.count !== 0);
  const rows = hits.reduce((sum, f) => sum + (f.count ?? 0), 0);

  return (
    <div className="flex h-full flex-col">
      <div className="flex shrink-0 flex-wrap items-center gap-2 border-b px-3 py-2 text-xs">
        <div className="relative w-72">
          <Search className="pointer-events-none absolute top-1/2 left-2 size-3.5 -translate-y-1/2 text-muted-foreground" />
          <Input
            autoFocus
            className="h-8 pl-7 text-sm"
            placeholder={tf("search.placeholder", { database })}
            value={text}
            onChange={(e) => setText(e.target.value)}
            onKeyDown={(e) => e.key === "Enter" && run()}
          />
        </div>
        <Choice values={matches} value={matching} onChange={setMatching} label={(v) => t(`search.match_${v}`)} />
        <Choice values={SCOPES} value={columns} onChange={setColumns} label={(v) => t(`search.columns_${v}`)} />
        {running ? (
          <Button size="sm" variant="outline" className="h-8 gap-1.5" onClick={cancel}>
            <Square className="size-3.5" />
            {t("search.stop")}
          </Button>
        ) : (
          <Button size="sm" className="h-8 gap-1.5" onClick={run} disabled={!text}>
            <Search className="size-3.5" />
            {t("search.find")}
          </Button>
        )}
      </div>

      <div className="flex h-8 shrink-0 items-center gap-2 border-b bg-sidebar px-3 text-xs text-muted-foreground">
        {running ? (
          <>
            <Loader2 className="size-3.5 animate-spin" />
            {progress.total > 0
              ? tf("search.progress", { done: progress.done + 1, total: progress.total, table: progress.table })
              : t("search.reading")}
            {progress.total > 0 && (
              <div className="ml-2 h-1.5 w-40 overflow-hidden rounded-full bg-muted">
                <div className="h-full bg-primary transition-all" style={{ width: `${(progress.done / progress.total) * 100}%` }} />
              </div>
            )}
          </>
        ) : stopped ? (
          <>
            {stopped.total > 0 ? tf("search.stopped", stopped) : t("search.stopped_early")}
            {rows > 0 && ` · ${tf("search.found_so_far", { rows })}`}
          </>
        ) : found ? (
          tf("search.summary", {
            rows,
            tables: hits.filter((f) => f.count !== null).length,
            total: found.length,
            seconds: (seconds ?? 0).toFixed(2),
          })
        ) : (
          t("search.hint")
        )}
      </div>

      {error && (
        <p className="selectable flex shrink-0 items-start gap-1.5 border-b px-3 py-1.5 text-xs text-destructive">
          <CircleX className="mt-px size-3.5 shrink-0" />
          {error}
        </p>
      )}

      <div className="selectable min-h-0 flex-1 overflow-auto">
        {found && hits.length === 0 && !running ? (
          <p className="p-4 text-xs text-muted-foreground">{t(stopped ? "search.nothing_yet" : "search.nothing")}</p>
        ) : (
          <table className="w-full border-collapse text-xs">
            <thead className="sticky top-0 bg-background">
              <tr className="text-muted-foreground">
                <th className="border-b px-3 py-1 text-left font-medium">{t("search.table")}</th>
                <th className="w-28 border-b px-3 py-1 text-right font-medium">{t("search.rows")}</th>
                <th className="w-28 border-b px-3 py-1 text-right font-medium">{t("search.columns")}</th>
              </tr>
            </thead>
            <tbody>
              {hits.map((f) => (
                <tr
                  key={f.search.table}
                  className={cn("hover:bg-accent/60", f.count !== null && "cursor-pointer")}
                  title={f.count !== null ? t("search.open_hint") : undefined}
                  onClick={() => f.count !== null && open(f.search)}
                >
                  <td className="border-b px-3 py-1">
                    <span className="flex items-center gap-1.5">
                      <Table2 className="size-3.5 shrink-0 text-muted-foreground" />
                      {f.search.table}
                    </span>
                    {f.error && <span className="mt-0.5 block text-destructive">{f.error}</span>}
                  </td>
                  <td className="border-b px-3 py-1 text-right font-mono tabular-nums">{f.count ?? "–"}</td>
                  <td className="border-b px-3 py-1 text-right font-mono text-muted-foreground tabular-nums">
                    {f.search.columns}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </div>
    </div>
  );
}

function Choice<T extends string>(props: { values: T[]; value: T; onChange: (value: T) => void; label: (value: T) => string }) {
  return (
    <div className="flex rounded-md border p-0.5">
      {props.values.map((value) => (
        <button
          key={value}
          type="button"
          onClick={() => props.onChange(value)}
          className={cn(
            "rounded px-2.5 py-1",
            props.value === value ? "bg-accent font-medium" : "text-muted-foreground hover:text-foreground",
          )}
        >
          {props.label(value)}
        </button>
      ))}
    </div>
  );
}
