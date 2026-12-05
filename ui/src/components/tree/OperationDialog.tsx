import { CircleX, Loader2 } from "lucide-react";
import { useEffect, useState } from "react";

import { SqlViewer } from "@/components/query/SqlViewer";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { useI18n } from "@/lib/i18n";
import { execute, toolsApi, type Operation, type OperationPlan } from "@/lib/tools";
import { useApp } from "@/stores/app";
import { connectionOf, useConnections } from "@/stores/connections";
import { useTabs } from "@/stores/tabs";

/** The object an operation is about, for the title. */
function subject(operation: Operation): string {
  switch (operation.kind) {
    case "createDatabase":
    case "dropDatabase":
      return operation.database;
    case "emptyTable":
    case "dropTable":
      return `${operation.database}.${operation.table}`;
    case "dropView":
      return `${operation.database}.${operation.view}`;
  }
}

/** Closes the tabs of what an operation removed. */
function closeTabsOf(conn: number, operation: Operation) {
  const tabs = useTabs.getState();
  for (const tab of tabs.tabs) {
    if (tab.kind !== "object" && tab.kind !== "info") continue;
    const node = tab.node;
    if (node.conn !== conn || node.kind === "server") continue;
    const gone =
      operation.kind === "dropDatabase"
        ? node.database === operation.database
        : (operation.kind === "dropTable" || operation.kind === "dropView") &&
          node.kind === "object" &&
          node.database === operation.database &&
          node.object.name === (operation.kind === "dropTable" ? operation.table : operation.view);
    if (gone) tabs.close(tab.id);
  }
}

/** Shows the statement of an operation from the tree, asks for the name
 *  of what it loses, and runs it. */
export function OperationDialog() {
  const { t, tf } = useI18n();
  const pending = useApp((s) => s.operation);
  const connection = useConnections((s) => (pending ? connectionOf(s.list, pending.conn) : undefined));
  const [name, setName] = useState("");
  const [typed, setTyped] = useState("");
  const [plan, setPlan] = useState<OperationPlan | null>(null);
  const [running, setRunning] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const creating = pending?.operation.kind === "createDatabase";
  // A new database takes its name from the field.
  const operation: Operation | null = pending
    ? creating
      ? { kind: "createDatabase", database: name.trim() }
      : pending.operation
    : null;

  useEffect(() => {
    setName("");
    setTyped("");
    setPlan(null);
    setError(null);
    setRunning(false);
  }, [pending]);

  const driver = connection?.session.driver;
  const key = operation ? JSON.stringify(operation) : "";
  useEffect(() => {
    if (!operation || !driver || (operation.kind === "createDatabase" && !operation.database)) {
      setPlan(null);
      return;
    }
    toolsApi.operation(driver, operation).then(setPlan, (e) => setError(String(e)));
    // `key` stands for `operation`.
  }, [key, driver]);

  if (!pending || !operation) return null;
  const close = () => useApp.setState({ operation: null });
  const confirmed = plan !== null && (plan.confirmation === null || typed === plan.confirmation);
  const destructive = operation.kind !== "createDatabase";

  const run = async () => {
    if (!plan || !confirmed) return;
    setRunning(true);
    setError(null);
    try {
      const done = await execute(pending.conn, null, [plan.statement]);
      if (done.error) {
        setError(done.error);
        return;
      }
      closeTabsOf(pending.conn, operation);
      const connections = useConnections.getState();
      if (operation.kind === "createDatabase" || operation.kind === "dropDatabase") {
        connections.refresh({ kind: "server", conn: pending.conn });
      } else {
        connections.refresh({ kind: "database", conn: pending.conn, database: operation.database });
      }
      useApp.getState().setNotice({ key: `operation.done_${operation.kind}`, args: { name: subject(operation) } });
      close();
    } catch (e) {
      setError(String(e));
    } finally {
      setRunning(false);
    }
  };

  return (
    <Dialog open onOpenChange={(open) => !open && !running && close()}>
      <DialogContent className="sm:max-w-lg" showCloseButton={!running}>
        <DialogHeader>
          <DialogTitle>
            {creating ? t("operation.title_createDatabase") : tf(`operation.title_${operation.kind}`, { name: subject(operation) })}
          </DialogTitle>
          <DialogDescription>{t(`operation.hint_${operation.kind}`)}</DialogDescription>
        </DialogHeader>

        {creating && (
          <div className="grid gap-1.5">
            <Label htmlFor="operation-name">{t("operation.database_name")}</Label>
            <Input
              id="operation-name"
              autoFocus
              value={name}
              onChange={(e) => setName(e.target.value)}
              onKeyDown={(e) => e.key === "Enter" && run()}
            />
          </div>
        )}

        {plan && (
          <div className="h-16 overflow-hidden rounded-md border">
            <SqlViewer text={plan.statement} />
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
            {t(`operation.run_${operation.kind}`)}
          </Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}
