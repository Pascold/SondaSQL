import { CircleX, Loader2, Wrench } from "lucide-react";
import { useEffect, useMemo, useState } from "react";

import { SqlViewer } from "@/components/query/SqlViewer";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { adminApi, MAINTENANCE_KINDS, readRows, type MaintenanceKind } from "@/lib/admin";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { useApp } from "@/stores/app";
import { connectionOf, useConnections } from "@/stores/connections";
import { useDriver } from "@/stores/drivers";

/** The server's answer: its columns and rows. */
interface Answer {
  columns: string[];
  rows: (string | null)[][];
}

/** Analyze, check, optimize or repair tables of a database, and the
 *  server's answer for each. */
export function MaintenanceDialog() {
  const { t, tf } = useI18n();
  const target = useApp((s) => s.maintenance);
  const connection = useConnections((s) => (target ? connectionOf(s.list, target.conn) : undefined));
  const objects = connection?.databases.state === "loaded"
    ? connection.databases.value.find((d) => d.name === target?.database)?.objects
    : undefined;
  const tables = useMemo(
    () => (objects?.state === "loaded" ? objects.value.filter((o) => o.kind === "table").map((o) => o.name) : []),
    [objects],
  );
  const [chosen, setChosen] = useState<Set<string>>(new Set());
  const [kind, setKind] = useState<MaintenanceKind>("check");
  const [option, setOption] = useState<string | null>(null);
  const [options, setOptions] = useState<Partial<Record<MaintenanceKind, string[]>>>({});
  const [sql, setSql] = useState<string[] | null>(null);
  const [running, setRunning] = useState(false);
  const [answer, setAnswer] = useState<Answer | null>(null);
  const [error, setError] = useState<string | null>(null);

  const driver = connection?.session.driver;
  const driverInfo = useDriver(target?.conn);
  // A database without CHECK starts on the first task it has.
  useEffect(() => {
    if (driverInfo && !driverInfo.maintenance.includes(kind) && driverInfo.maintenance[0]) setKind(driverInfo.maintenance[0]);
  }, [driverInfo, kind]);
  useEffect(() => {
    if (!target) return;
    setChosen(new Set(target.tables));
    setAnswer(null);
    setError(null);
    if (objects?.state === "idle") useConnections.getState().loadObjects(target.conn, target.database);
    // Only when the window opens.
  }, [target]);
  useEffect(() => {
    if (driver) adminApi.maintenanceOptions(driver).then(setOptions, () => {});
  }, [driver]);
  // Everything, when opened on the database.
  useEffect(() => {
    if (target && target.tables.length === 0 && tables.length > 0) setChosen(new Set(tables));
  }, [target, tables]);

  const list = tables.filter((name) => chosen.has(name));
  const key = `${kind}|${option}|${list.join("\u0000")}`;
  useEffect(() => {
    if (!target || !driver || list.length === 0) {
      setSql(null);
      return;
    }
    adminApi
      .maintenance(driver, target.database, list, { kind, option })
      .then((statements) => setSql(statements.length > 0 ? statements : null), (e) => setError(String(e)));
    // `key` stands for the choices.
  }, [key, driver, target]);

  if (!target) return null;
  const close = () => useApp.setState({ maintenance: null });
  const toggle = (name: string, on: boolean) =>
    setChosen((now) => {
      const next = new Set(now);
      if (on) next.add(name);
      else next.delete(name);
      return next;
    });

  const run = async () => {
    if (!sql) return;
    setRunning(true);
    setError(null);
    setAnswer(null);
    try {
      // One statement per table where the database needs it; statements
      // without an answer of their own say OK, or what they printed.
      let merged: Answer | null = null;
      for (const statement of sql) {
        const read = await readRows(target.conn, target.database, statement);
        const part: Answer =
          read.columns.length > 0 ? read : { columns: ["statement", "msg_text"], rows: [[statement, read.messages.join(" ") || "OK"]] };
        if (merged && merged.columns.join() === part.columns.join()) merged.rows.push(...part.rows);
        else merged = merged ? { columns: ["statement", "msg_text"], rows: [...merged.rows, ...part.rows.map((r) => [statement, r.join(" ")])] } : part;
      }
      setAnswer(merged);
    } catch (e) {
      setError(String(e));
    } finally {
      setRunning(false);
    }
  };

  const kindOptions = options[kind] ?? [];
  // Rows whose message type says something went wrong.
  const typeColumn = answer?.columns.indexOf("msg_type") ?? -1;

  return (
    <Dialog open onOpenChange={(open) => !open && !running && close()}>
      <DialogContent className="flex h-[min(640px,90vh)] flex-col gap-3 sm:max-w-4xl" showCloseButton={!running}>
        <DialogHeader>
          <DialogTitle>{tf("maintenance.title", { database: target.database })}</DialogTitle>
          <DialogDescription>{t(`maintenance.hint_${kind}`)}</DialogDescription>
        </DialogHeader>

        <div className="flex min-h-0 flex-1 gap-3">
          <div className="flex w-56 shrink-0 flex-col rounded-md border">
            <div className="flex items-center gap-1 border-b px-2 py-1 text-xs">
              <span className="text-muted-foreground">{tf("maintenance.chosen", { count: list.length, total: tables.length })}</span>
              <button type="button" className="ml-auto text-primary hover:underline" onClick={() => setChosen(new Set(tables))}>
                {t("maintenance.all")}
              </button>
              <button type="button" className="text-primary hover:underline" onClick={() => setChosen(new Set())}>
                {t("maintenance.none")}
              </button>
            </div>
            <div className="min-h-0 flex-1 overflow-auto py-1">
              {objects?.state !== "loaded" ? (
                <Loader2 className="m-3 size-4 animate-spin text-muted-foreground" />
              ) : (
                tables.map((name) => (
                  <label key={name} className="flex cursor-default items-center gap-2 px-2 py-0.5 text-xs hover:bg-accent/50">
                    <Checkbox checked={chosen.has(name)} onCheckedChange={(v) => toggle(name, v === true)} />
                    <span className="truncate">{name}</span>
                  </label>
                ))
              )}
            </div>
          </div>

          <div className="flex min-w-0 flex-1 flex-col gap-3">
            <div className="flex flex-wrap items-center gap-2">
              <div className="flex rounded-md border p-0.5 text-xs">
                {MAINTENANCE_KINDS.filter((value) => !driverInfo || driverInfo.maintenance.includes(value)).map((value) => (
                  <button
                    key={value}
                    type="button"
                    onClick={() => {
                      setKind(value);
                      setOption(null);
                    }}
                    className={cn(
                      "rounded px-3 py-1",
                      kind === value ? "bg-accent font-medium" : "text-muted-foreground hover:text-foreground",
                    )}
                  >
                    {t(`maintenance.${value}`)}
                  </button>
                ))}
              </div>
              {kindOptions.length > 0 && (
                <div className="flex rounded-md border p-0.5 text-xs">
                  {[null, ...kindOptions].map((value) => (
                    <button
                      key={value ?? ""}
                      type="button"
                      onClick={() => setOption(value)}
                      className={cn(
                        "rounded px-2 py-1 font-mono",
                        option === value ? "bg-accent font-medium" : "text-muted-foreground hover:text-foreground",
                      )}
                    >
                      {value ?? t("maintenance.default_option")}
                    </button>
                  ))}
                </div>
              )}
            </div>

            <div className="h-16 shrink-0 overflow-hidden rounded-md border">
              {sql ? <SqlViewer text={sql.map((s) => `${s}${driverInfo?.statementEnd ?? ";"}`).join("\n")} /> : <p className="p-2 text-xs text-muted-foreground">{t("maintenance.pick")}</p>}
            </div>

            {error && (
              <p className="selectable flex items-start gap-1.5 text-xs break-all text-destructive">
                <CircleX className="mt-px size-3.5 shrink-0" />
                {error}
              </p>
            )}

            <div className="selectable min-h-0 flex-1 overflow-auto rounded-md border">
              {answer ? (
                <table className="w-full border-collapse text-xs">
                  <thead className="sticky top-0 bg-sidebar">
                    <tr>
                      {answer.columns.map((column) => (
                        <th key={column} className="border-b px-2 py-1 text-left font-medium">
                          {column}
                        </th>
                      ))}
                    </tr>
                  </thead>
                  <tbody>
                    {answer.rows.map((row, k) => {
                      const type = (typeColumn >= 0 ? row[typeColumn] : "")?.toLowerCase() ?? "";
                      return (
                        <tr key={k} className={cn("hover:bg-accent/50", (type === "error" || type === "warning") && "text-destructive")}>
                          {row.map((cell, c) => (
                            <td key={c} className="border-b px-2 py-0.5 align-top break-words">
                              {cell ?? "NULL"}
                            </td>
                          ))}
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
              ) : (
                <p className="p-3 text-xs text-muted-foreground">{t("maintenance.answer_hint")}</p>
              )}
            </div>
          </div>
        </div>

        <div className="flex justify-end gap-2">
          <Button variant="outline" onClick={close} disabled={running}>
            {t("common.close")}
          </Button>
          <Button onClick={run} disabled={!sql || running}>
            {running ? <Loader2 className="size-4 animate-spin" /> : <Wrench className="size-4" />}
            {t(`maintenance.run_${kind}`)}
          </Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}
