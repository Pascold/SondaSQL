import { Copy, GitCompareArrows, Loader2, SquareTerminal } from "lucide-react";
import { useEffect, useMemo, useState } from "react";

import { SqlViewer } from "@/components/query/SqlViewer";
import { SyntaxOf } from "@/components/query/syntax";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Label } from "@/components/ui/label";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { useI18n } from "@/lib/i18n";
import { releaseLists, resultsApi } from "@/lib/results";
import { compareApi, type Comparison } from "@/lib/tools";
import { onWorkerEvent, requestId, type ConnId, type DbObject } from "@/lib/worker";
import { showError, useApp } from "@/stores/app";
import { connectionOf, useConnections, type Connection } from "@/stores/connections";
import { useTabs } from "@/stores/tabs";

/** The `CREATE` statement of a table, or `null` when it cannot be read. */
function createOf(conn: ConnId, database: string, table: string): Promise<string | null> {
  const request = requestId();
  return new Promise((resolve) => {
    const stop = onWorkerEvent((event) => {
      if (event.type !== "structure" || event.request !== request) return;
      stop();
      if ("Ok" in event.result) {
        releaseLists(event.result.Ok);
        resolve(event.result.Ok.structure.createStatement);
      } else {
        resolve(null);
      }
    });
    resultsApi.loadStructure(conn, request, database, table, "table").catch(() => {
      stop();
      resolve(null);
    });
  });
}

/** The tables of a database, loaded into the tree if they are not yet. */
function tablesOf(conn: ConnId, database: string): Promise<string[]> {
  const read = (): DbObject[] | null | undefined => {
    const connection = connectionOf(useConnections.getState().list, conn);
    if (connection?.databases.state !== "loaded") return undefined;
    const node = connection.databases.value.find((d) => d.name === database);
    if (!node) return undefined;
    if (node.objects.state === "loaded") return node.objects.value;
    if (node.objects.state === "failed") return null;
    return undefined;
  };
  const names = (objects: DbObject[]) => objects.filter((o) => o.kind === "table").map((o) => o.name);
  const now = read();
  if (now) return Promise.resolve(names(now));
  useConnections.getState().loadObjects(conn, database);
  return new Promise((resolve, reject) => {
    const stop = useConnections.subscribe(() => {
      const objects = read();
      if (objects === undefined) return;
      stop();
      if (objects === null) reject(new Error(database));
      else resolve(names(objects));
    });
  });
}

/** The databases (or schemas) of a connection that can hold tables. */
function databasesOf(connection: Connection | undefined): { name: string; label: string }[] {
  if (connection?.databases.state !== "loaded") return [];
  const nodes = connection.databases.value;
  // A database with schemas holds its tables in them.
  const parents = new Set(nodes.map((d) => d.parent).filter(Boolean));
  return nodes
    .filter((d) => !parents.has(d.name))
    .map((d) => ({ name: d.name, label: d.parent ? `${d.parent} / ${d.label ?? d.name}` : d.name }));
}

/** Compares the structure of a table or a database with another one and
 *  writes what makes the other one the same. */
export function CompareDialog() {
  const { t, tf } = useI18n();
  const source = useApp((s) => s.compare);
  const list = useConnections((s) => s.list);
  const sourceConnection = source ? connectionOf(list, source.conn) : undefined;
  const driver = sourceConnection?.session.driver ?? "";
  // Only a database of the same type reads the same statements.
  const targets = list.filter((c) => c.session.driver === driver);

  const [conn, setConn] = useState<ConnId | null>(null);
  const [database, setDatabase] = useState("");
  const [table, setTable] = useState("");
  const [tables, setTables] = useState<string[]>([]);
  const [dropExtra, setDropExtra] = useState(false);
  const [working, setWorking] = useState(false);
  const [result, setResult] = useState<Comparison | null>(null);

  useEffect(() => {
    if (!source) return;
    setConn(source.conn);
    setDatabase("");
    setTable(source.table ?? "");
    setResult(null);
    setDropExtra(false);
  }, [source]);

  const targetConnection = conn !== null ? connectionOf(list, conn) : undefined;
  const databases = useMemo(() => databasesOf(targetConnection), [targetConnection]);

  // The tables of the target database, to choose the one to compare with.
  useEffect(() => {
    setTables([]);
    if (conn === null || !database || !source?.table) return;
    tablesOf(conn, database).then(setTables, () => setTables([]));
  }, [conn, database, source?.table]);

  if (!source) return null;
  const close = () => useApp.setState({ compare: null });
  const sameAsSource = conn === source.conn && database === source.database && (!source.table || table === source.table);
  const ready = conn !== null && database !== "" && (!source.table || table !== "") && !sameAsSource;

  const compare = async () => {
    if (conn === null) return;
    setWorking(true);
    setResult(null);
    try {
      let pairs: { name: string; source: string | null; target: string | null }[];
      if (source.table) {
        const [from, to] = await Promise.all([
          createOf(source.conn, source.database, source.table),
          createOf(conn, database, table),
        ]);
        pairs = [{ name: table, source: from, target: to }];
      } else {
        const [ours, theirs] = await Promise.all([tablesOf(source.conn, source.database), tablesOf(conn, database)]);
        const all = [...new Set([...ours, ...theirs])].sort((a, b) => a.localeCompare(b));
        pairs = [];
        for (const name of all) {
          const [from, to] = await Promise.all([
            ours.includes(name) ? createOf(source.conn, source.database, name) : Promise.resolve(null),
            theirs.includes(name) ? createOf(conn, database, name) : Promise.resolve(null),
          ]);
          pairs.push({ name, source: from, target: to });
        }
      }
      setResult(await compareApi.compare(driver, database, pairs, dropExtra && !source.table));
    } catch (error) {
      showError(error);
    } finally {
      setWorking(false);
    }
  };

  const script = result ? result.statements.map((s) => (s.startsWith("-- ") ? `\n${s}` : `${s};`)).join("\n").trim() : "";
  const openInQuery = () => {
    if (conn === null) return;
    useTabs.getState().openQuery(conn, database, `${script}\n`);
    close();
  };
  const what = source.table ? `${source.database}.${source.table}` : source.database;

  return (
    <Dialog open onOpenChange={(open) => !open && close()}>
      <DialogContent className="sm:max-w-3xl">
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2">
            <GitCompareArrows className="size-4" />
            {t("compare.title")}
          </DialogTitle>
          <DialogDescription>
            {tf(source.table ? "compare.text_table" : "compare.text_database", {
              source: `${sourceConnection?.session.name ?? ""}: ${what}`,
            })}
          </DialogDescription>
        </DialogHeader>
        <div className="grid grid-cols-[8rem_1fr] items-center gap-x-3 gap-y-2 text-sm">
          <Label>{t("compare.connection")}</Label>
          <Select value={conn !== null ? String(conn) : ""} onValueChange={(v) => { setConn(Number(v)); setDatabase(""); setResult(null); }}>
            <SelectTrigger className="h-8 w-full">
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
          <Select value={database} onValueChange={(v) => { setDatabase(v); setResult(null); }}>
            <SelectTrigger className="h-8 w-full">
              <SelectValue placeholder={t("compare.choose")} />
            </SelectTrigger>
            <SelectContent>
              {databases.map((d) => (
                <SelectItem key={d.name} value={d.name}>
                  {d.label}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
          {source.table ? (
            <>
              <Label>{t("compare.table")}</Label>
              <Select value={table} onValueChange={(v) => { setTable(v); setResult(null); }}>
                <SelectTrigger className="h-8 w-full">
                  <SelectValue placeholder={t("compare.choose")} />
                </SelectTrigger>
                <SelectContent>
                  {[...new Set([source.table, ...tables])].map((name) => (
                    <SelectItem key={name} value={name}>
                      {tables.includes(name) ? name : tf("compare.new_table", { name })}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </>
          ) : (
            <>
              <span />
              <label className="flex items-center gap-2 text-xs">
                <Checkbox checked={dropExtra} onCheckedChange={(v) => { setDropExtra(v === true); setResult(null); }} />
                {t("compare.drop_extra")}
              </label>
            </>
          )}
        </div>
        {sameAsSource && database && <p className="text-xs text-muted-foreground">{t("compare.same_place")}</p>}
        {result && (
          <div className="flex min-h-0 flex-col gap-2">
            {result.statements.length === 0 ? (
              <p className="text-sm text-success">{t("compare.no_changes")}</p>
            ) : (
              <SyntaxOf conn={conn}>
                <div className="h-72 overflow-hidden rounded-md border">
                  <SqlViewer key={script} text={script} />
                </div>
              </SyntaxOf>
            )}
            {result.same.length > 0 && (
              <p className="text-xs text-muted-foreground">{tf("compare.same", { tables: result.same.join(", ") })}</p>
            )}
            {result.skipped.map(([name, why]) => (
              <p key={name} className="text-xs text-warning">
                {tf("compare.skipped", { table: name, reason: why })}
              </p>
            ))}
            {result.statements.length > 0 && <p className="text-xs text-muted-foreground">{t("compare.review")}</p>}
          </div>
        )}
        <DialogFooter>
          {result && result.statements.length > 0 && (
            <>
              <Button variant="outline" onClick={() => navigator.clipboard.writeText(script).catch(showError)}>
                <Copy className="size-3.5" />
                {t("compare.copy")}
              </Button>
              <Button variant="outline" onClick={openInQuery}>
                <SquareTerminal className="size-3.5" />
                {t("compare.open_query")}
              </Button>
            </>
          )}
          <Button disabled={!ready || working} onClick={compare}>
            {working && <Loader2 className="size-3.5 animate-spin" />}
            {t("compare.run")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
