import { Search, Trash2 } from "lucide-react";
import { useEffect, useState } from "react";

import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { useI18n } from "@/lib/i18n";
import { queriesApi, type HistoryItem } from "@/lib/queries";
import { showError, useApp } from "@/stores/app";
import { useConnections } from "@/stores/connections";
import { useQueries } from "@/stores/query";
import { useTabs } from "@/stores/tabs";

/** Puts `sql` at the end of the active query editor, or of a new one for
 *  the current connection. */
export function insertIntoEditor(sql: string): boolean {
  const { tabs, active } = useTabs.getState();
  const tab = tabs.find((t) => t.id === active);
  if (tab?.kind === "query") {
    useQueries.getState().append(tab.id, sql);
    return true;
  }
  const conn = tab && tab.kind !== "welcome" ? tab.node.conn : useConnections.getState().selected?.conn;
  const connection = useConnections.getState().list.find((c) => c.id === conn) ?? useConnections.getState().list[0];
  if (!connection) {
    useApp.getState().setNotice({ key: "history.no_connection", args: {} });
    return false;
  }
  const selected = useConnections.getState().selected;
  const database =
    (selected && selected.kind !== "server" && selected.conn === connection.id ? selected.database : null) ??
    (connection.session.database || null);
  const id = useTabs.getState().openQuery(connection.id, database);
  useQueries.getState().append(id, sql);
  return true;
}

/** Statements run before: search them and click one to add it to the
 *  editor. */
export function HistoryDialog() {
  const { t, tf } = useI18n();
  const open = useApp((s) => s.historyOpen);
  const [filter, setFilter] = useState("");
  const [items, setItems] = useState<HistoryItem[]>([]);
  const [total, setTotal] = useState(0);
  const [confirmClear, setConfirmClear] = useState(false);

  useEffect(() => {
    if (!open) return;
    let current = true;
    queriesApi.history(filter).then(([found, count]) => {
      if (!current) return;
      setItems(found);
      setTotal(count);
    }, showError);
    return () => {
      current = false;
    };
  }, [open, filter]);

  useEffect(() => {
    if (!open) setConfirmClear(false);
  }, [open]);

  const close = () => useApp.setState({ historyOpen: false });
  const clear = async () => {
    try {
      await queriesApi.clearHistory();
    } catch (error) {
      showError(error);
    }
    setItems([]);
    setTotal(0);
    setConfirmClear(false);
  };

  return (
    <Dialog open={open} onOpenChange={(value) => !value && close()}>
      <DialogContent className="flex h-[min(620px,88vh)] flex-col gap-3 sm:max-w-3xl">
        <DialogHeader>
          <DialogTitle>{t("history.title")}</DialogTitle>
          <DialogDescription>{t("history.hint")}</DialogDescription>
        </DialogHeader>
        <div className="flex items-center gap-2">
          <div className="relative flex-1">
            <Search className="absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground" />
            <Input
              autoFocus
              value={filter}
              placeholder={t("history.filter")}
              className="h-8 pl-8"
              onChange={(e) => setFilter(e.target.value)}
            />
          </div>
          <span className="text-xs whitespace-nowrap text-muted-foreground tabular-nums">
            {tf("history.count", { count: total })}
          </span>
          <Button
            size="sm"
            variant={confirmClear ? "destructive" : "ghost"}
            className="h-8 gap-1.5"
            disabled={total === 0}
            onClick={() => (confirmClear ? clear() : setConfirmClear(true))}
          >
            <Trash2 className="size-3.5" />
            {confirmClear ? t("history.clear_confirm") : t("history.clear")}
          </Button>
        </div>
        <div className="min-h-0 flex-1 overflow-auto rounded-md border">
          {items.length === 0 ? (
            <p className="p-4 text-xs text-muted-foreground">{t("history.empty")}</p>
          ) : (
            items.map((item, i) => (
              <button
                key={`${item.time}-${i}`}
                type="button"
                onClick={() => {
                  if (insertIntoEditor(item.sql)) close();
                }}
                className="flex w-full flex-col gap-1 border-b px-3 py-2 text-left last:border-b-0 hover:bg-accent/60"
              >
                <code className="line-clamp-3 font-mono text-xs whitespace-pre-wrap">{item.sql}</code>
                <span className="text-[11px] text-muted-foreground">
                  {tf(item.age[0], { n: item.age[1] })} · {item.session}
                  {item.database && ` · ${item.database}`}
                </span>
              </button>
            ))
          )}
        </div>
      </DialogContent>
    </Dialog>
  );
}
