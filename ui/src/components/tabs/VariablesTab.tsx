import { CircleX, Loader2, RefreshCw, Search } from "lucide-react";
import { useCallback, useEffect, useState } from "react";

import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { useI18n } from "@/lib/i18n";
import { resultsApi } from "@/lib/results";
import { execute, toolsApi } from "@/lib/tools";
import { cn } from "@/lib/utils";
import { connectionOf, useConnections } from "@/stores/connections";

type Kind = "variables" | "status";

/** The global variables or the status counters of a server, as name and
 *  value, with a filter on both. */
export function VariablesTab({ conn }: { conn: number }) {
  const { t, tf } = useI18n();
  const driver = useConnections((s) => connectionOf(s.list, conn)?.session.driver);
  const [kind, setKind] = useState<Kind>("variables");
  const [rows, setRows] = useState<[string, string | null][] | null>(null);
  const [filter, setFilter] = useState("");
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [unsupported, setUnsupported] = useState(false);

  const load = useCallback(async () => {
    if (!driver) return;
    setLoading(true);
    try {
      const statements = await toolsApi.variableStatements(driver);
      if (!statements) {
        setUnsupported(true);
        return;
      }
      const done = await execute(conn, null, [statements[kind]], true);
      const outcome = done.done[0]?.outcomes.find((o) => o.kind === "rows");
      if (done.error || !outcome || outcome.kind !== "rows") {
        setError(done.error ?? t("variables.none"));
        return;
      }
      try {
        const read = await resultsApi.rows(outcome.result.id, 0, outcome.result.rowCount);
        setRows(read.map((row) => [row.cells[0] ?? "", row.cells[1] ?? null]));
        setError(null);
      } finally {
        resultsApi.release(outcome.result.id);
      }
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  }, [conn, driver, kind, t]);

  useEffect(() => {
    load();
  }, [load]);

  if (unsupported) return <p className="p-6 text-sm text-muted-foreground">{t("variables.unsupported")}</p>;

  const needle = filter.trim().toLowerCase();
  const shown = (rows ?? []).filter(
    ([name, value]) => !needle || name.toLowerCase().includes(needle) || (value ?? "").toLowerCase().includes(needle),
  );

  return (
    <div className="flex h-full flex-col">
      <div className="flex h-10 shrink-0 items-center gap-2 border-b px-2 text-xs">
        <div className="flex rounded-md border p-0.5">
          {(["variables", "status"] as const).map((value) => (
            <button
              key={value}
              type="button"
              onClick={() => setKind(value)}
              className={cn(
                "rounded px-3 py-0.5",
                kind === value ? "bg-accent font-medium" : "text-muted-foreground hover:text-foreground",
              )}
            >
              {t(`variables.${value}`)}
            </button>
          ))}
        </div>
        <div className="relative w-64">
          <Search className="pointer-events-none absolute top-1/2 left-2 size-3.5 -translate-y-1/2 text-muted-foreground" />
          <Input
            className="h-7 pl-7 text-xs"
            placeholder={t("variables.filter")}
            value={filter}
            onChange={(e) => setFilter(e.target.value)}
          />
        </div>
        <Button size="sm" variant="ghost" className="h-7 gap-1.5" onClick={load} disabled={loading}>
          {loading ? <Loader2 className="size-3.5 animate-spin" /> : <RefreshCw className="size-3.5" />}
          {t("menu.refresh")}
        </Button>
        <span className="ml-auto text-muted-foreground">
          {rows && tf("variables.count", { shown: shown.length, total: rows.length })}
        </span>
      </div>
      {error && (
        <p className="selectable flex shrink-0 items-start gap-1.5 border-b px-3 py-1.5 text-xs text-destructive">
          <CircleX className="mt-px size-3.5 shrink-0" />
          {error}
        </p>
      )}
      <div className="selectable min-h-0 flex-1 overflow-auto">
        <table className="w-full border-collapse font-mono text-xs">
          <thead className="sticky top-0 bg-sidebar">
            <tr>
              <th className="w-1/3 border-b px-2 py-1 text-left font-medium">{t("variables.name")}</th>
              <th className="border-b px-2 py-1 text-left font-medium">{t("variables.value")}</th>
            </tr>
          </thead>
          <tbody>
            {shown.map(([name, value]) => (
              <tr key={name} className="hover:bg-accent/50">
                <td className="border-b px-2 py-0.5 whitespace-nowrap">{name}</td>
                <td className={cn("border-b px-2 py-0.5 break-all", value === null && "text-muted-foreground italic")}>
                  {value ?? "NULL"}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </div>
  );
}
