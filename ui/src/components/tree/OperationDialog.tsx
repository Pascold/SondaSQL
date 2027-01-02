import { CircleX, Loader2 } from "lucide-react";
import { useEffect, useState } from "react";

import { SqlViewer } from "@/components/query/SqlViewer";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { useI18n } from "@/lib/i18n";
import { execute, toolsApi, type Operation, type OperationPlan } from "@/lib/tools";
import { useApp } from "@/stores/app";
import { connectionOf, useConnections } from "@/stores/connections";
import { useDriver } from "@/stores/drivers";
import { useData } from "@/stores/data";
import { useTabs } from "@/stores/tabs";
import { loadStructure } from "@/stores/tools";

/** What the texts are about: a function is not a procedure. */
const wording = (operation: Operation) =>
  operation.kind === "dropRoutine" && operation.function ? "dropFunction" : operation.kind;

/** The object an operation is about, for the title. */
function subject(operation: Operation): string {
  switch (operation.kind) {
    case "createDatabase":
    case "dropDatabase":
      return operation.database;
    case "emptyTable":
    case "dropTable":
    case "renameTable":
    case "copyTable":
      return `${operation.database}.${operation.table}`;
    case "dropView":
    case "refreshView":
      return `${operation.database}.${operation.view}`;
    case "dropRoutine":
    case "dropTrigger":
    case "dropEvent":
    case "dropObject":
      return `${operation.database}.${operation.name}`;
  }
}

/** The object an operation takes away or renames, if any. */
function goneObject(operation: Operation): string | null {
  switch (operation.kind) {
    case "dropTable":
    case "renameTable":
      return operation.table;
    case "dropView":
      return operation.view;
    case "dropRoutine":
    case "dropTrigger":
    case "dropEvent":
    case "dropObject":
      return operation.name;
    default:
      return null;
  }
}

/** Closes the tabs of what an operation removed or renamed, and reloads
 *  the rows of an emptied table. */
function updateTabsOf(conn: number, operation: Operation) {
  const tabs = useTabs.getState();
  const object = goneObject(operation);
  for (const tab of tabs.tabs) {
    if (tab.kind !== "object" && tab.kind !== "info") continue;
    const node = tab.node;
    if (node.conn !== conn || node.kind === "server") continue;
    const gone =
      operation.kind === "dropDatabase"
        ? node.database === operation.database
        : object !== null &&
          node.kind === "object" &&
          node.database === operation.database &&
          node.object.name === object;
    if (gone) tabs.close(tab.id);
  }
  // An emptied table shows no rows any more.
  if (operation.kind === "emptyTable") {
    const data = useData.getState();
    for (const [tab, view] of Object.entries(data.views)) {
      if (view.conn === conn && view.database === operation.database && view.table === operation.table) {
        data.reload(tab);
      }
    }
  }
}

/** Operations that take a name typed in the window. */
const NAMED = new Set<Operation["kind"]>(["createDatabase", "renameTable", "copyTable"]);

/** Shows the statements of an operation from the tree, asks for a name
 *  where it needs one (and for the name of what it loses), and runs it. */
export function OperationDialog() {
  const { t, tf } = useI18n();
  const pending = useApp((s) => s.operation);
  const connection = useConnections((s) => (pending ? connectionOf(s.list, pending.conn) : undefined));
  const [name, setName] = useState("");
  const [withData, setWithData] = useState(true);
  const [copyColumns, setCopyColumns] = useState<string[]>([]);
  // SQLite copies a table by its CREATE statement.
  const [copyCreate, setCopyCreate] = useState("");
  const [typed, setTyped] = useState("");
  // The statements, and the operation they are for: while a name is typed
  // they can still be those of the name before.
  const [plan, setPlan] = useState<(OperationPlan & { key: string }) | null>(null);
  const [running, setRunning] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const kind = pending?.operation.kind;
  const named = kind !== undefined && NAMED.has(kind);
  // The name comes from the field.
  let operation: Operation | null = pending?.operation ?? null;
  if (operation?.kind === "createDatabase") operation = { ...operation, database: name.trim() };
  if (operation?.kind === "renameTable") operation = { ...operation, name: name.trim() };
  if (operation?.kind === "copyTable") {
    operation = { ...operation, name: name.trim(), data: withData, columns: copyColumns, create: copyCreate };
  }

  useEffect(() => {
    const start = pending?.operation;
    setName(start?.kind === "renameTable" ? start.table : start?.kind === "copyTable" ? `${start.table}_copy` : "");
    setWithData(true);
    setCopyColumns([]);
    setCopyCreate("");
    setTyped("");
    setPlan(null);
    setError(null);
    setRunning(false);
    // The values of generated columns cannot be copied.
    if (pending && start?.kind === "copyTable") {
      loadStructure(pending.conn, start.database, start.table, "table").then(
        (info) => {
          setCopyColumns(info.structure.columns.filter((c) => !/generated|rowversion/i.test(c.extra)).map((c) => c.name));
          setCopyCreate(info.structure.createStatement);
        },
        () => {},
      );
    }
  }, [pending]);

  const driver = connection?.session.driver;
  const driverInfo = useDriver(pending?.conn);
  const key = operation ? JSON.stringify(operation) : "";
  const unnamed =
    (operation?.kind === "createDatabase" && !operation.database) ||
    ((operation?.kind === "renameTable" || operation?.kind === "copyTable") && !operation.name);
  useEffect(() => {
    if (!operation || !driver || unnamed) {
      setPlan(null);
      return;
    }
    let current = true;
    toolsApi.operation(driver, operation).then(
      (made) => current && setPlan({ ...made, key }),
      (e) => current && setError(String(e)),
    );
    return () => {
      current = false;
    };
    // `key` stands for `operation`.
  }, [key, driver, unnamed]);

  if (!pending || !operation) return null;
  const close = () => useApp.setState({ operation: null });
  const unchanged = operation.kind === "renameTable" && operation.name === operation.table;
  const confirmed = plan !== null && plan.key === key && !unchanged && (plan.confirmation === null || typed === plan.confirmation);
  const destructive = operation.kind.startsWith("drop") || operation.kind === "emptyTable";

  const run = async () => {
    if (!plan || !confirmed) return;
    setRunning(true);
    setError(null);
    try {
      // In its own database: PostgreSQL reaches one database per
      // connection. A database itself is made or dropped from outside.
      const server = operation.kind === "createDatabase" || operation.kind === "dropDatabase";
      const done = await execute(pending.conn, server ? null : operation.database, plan.statements);
      if (done.error) {
        setError(done.error);
        // A copy whose rows failed is there without them.
        if (done.done.length > 0 && operation.kind === "copyTable") {
          useConnections.getState().refresh({ kind: "database", conn: pending.conn, database: operation.database });
        }
        return;
      }
      updateTabsOf(pending.conn, operation);
      const connections = useConnections.getState();
      if (operation.kind === "createDatabase" || operation.kind === "dropDatabase") {
        connections.refresh({ kind: "server", conn: pending.conn });
      } else {
        connections.refresh({ kind: "database", conn: pending.conn, database: operation.database });
      }
      useApp.getState().setNotice({
        key: `operation.done_${wording(operation)}`,
        args: { name: subject(operation) },
        ok: true,
      });
      close();
    } catch (e) {
      setError(String(e));
    } finally {
      setRunning(false);
    }
  };

  const title =
    operation.kind === "createDatabase"
      ? t("operation.title_createDatabase")
      : tf(`operation.title_${wording(operation)}`, { name: subject(operation) });
  const end = driverInfo?.statementEnd ?? ";";
  const sql = plan ? plan.statements.map((s) => (plan.statements.length > 1 ? `${s}${end}` : s)).join("\n") : "";

  return (
    <Dialog open onOpenChange={(open) => !open && !running && close()}>
      <DialogContent className="sm:max-w-lg" showCloseButton={!running}>
        <DialogHeader>
          <DialogTitle className="break-all">{title}</DialogTitle>
          <DialogDescription>{t(`operation.hint_${wording(operation)}`)}</DialogDescription>
        </DialogHeader>

        {named && (
          <div className="grid gap-1.5">
            <Label htmlFor="operation-name">
              {operation.kind === "createDatabase" ? t("operation.database_name") : t("operation.new_name")}
            </Label>
            <Input
              id="operation-name"
              autoFocus
              spellCheck={false}
              value={name}
              onFocus={(e) => e.target.select()}
              onChange={(e) => setName(e.target.value)}
              onKeyDown={(e) => e.key === "Enter" && run()}
            />
          </div>
        )}
        {operation.kind === "copyTable" && (
          <label className="flex items-center gap-2 text-sm">
            <Checkbox checked={withData} onCheckedChange={(value) => setWithData(value === true)} />
            {t("operation.copy_data")}
          </label>
        )}

        {plan && (
          <div className="overflow-hidden rounded-md border" style={{ height: Math.min(9, 1 + sql.split("\n").length) * 18 + 12 }}>
            <SqlViewer text={sql} />
          </div>
        )}

        {plan?.confirmation && (
          <div className="grid gap-1.5">
            <Label htmlFor="operation-confirm">{tf("operation.type_name", { name: plan.confirmation })}</Label>
            <Input
              id="operation-confirm"
              autoFocus
              autoComplete="off"
              spellCheck={false}
              value={typed}
              onChange={(e) => setTyped(e.target.value)}
              onKeyDown={(e) => e.key === "Enter" && run()}
            />
          </div>
        )}

        {error && (
          <p className="selectable flex items-start gap-1.5 text-xs break-all text-destructive">
            <CircleX className="mt-px size-3.5 shrink-0" />
            {error}
          </p>
        )}

        <div className="flex justify-end gap-2">
          <Button variant="outline" onClick={close} disabled={running}>
            {t("common.cancel")}
          </Button>
          <Button variant={destructive ? "destructive" : "default"} onClick={run} disabled={!confirmed || running}>
            {running && <Loader2 className="size-4 animate-spin" />}
            {t(`operation.run_${wording(operation)}`)}
          </Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}
