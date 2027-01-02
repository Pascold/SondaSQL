import { Loader2, Search } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";

import { SessionMark } from "@/components/shell/SessionMark";
import { KIND_KEYS, OBJECT_ICONS } from "@/components/tree/ObjectTree";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { useI18n } from "@/lib/i18n";
import { keysLabel } from "@/lib/keymap";
import { findPlaces, type Place } from "@/lib/quickOpen";
import { cn } from "@/lib/utils";
import { useApp } from "@/stores/app";
import { connectionOf, hasSchemas, useConnections, type Connection, type DatabaseNode, type Node } from "@/stores/connections";
import { tabConn, useTabs } from "@/stores/tabs";

/** Objects shown at once; more typing finds the others. */
const SHOWN = 100;

/** Databases of the server itself, read only once they are open in the tree. */
const SYSTEM = new Set(["information_schema", "mysql", "performance_schema", "sys", "master", "model", "msdb", "tempdb"]);

/** What of a connection still has to be read. A database of PostgreSQL
 *  needs a connection of its own, so only the one of the session and those
 *  open in the tree are read. */
function unread(connection: Connection): { objects: DatabaseNode[]; schemas: DatabaseNode[]; left: number; busy: boolean } {
  const result = { objects: [] as DatabaseNode[], schemas: [] as DatabaseNode[], left: 0, busy: connection.databases.state === "loading" };
  if (connection.databases.state !== "loaded") return result;
  const nodes = connection.databases.value;
  const withSchemas = hasSchemas(connection);
  const own = connection.session.database || connection.session.user;
  for (const node of nodes) {
    if (withSchemas && !node.parent) {
      if (node.schemas?.state === "loading") result.busy = true;
      else if (!node.schemas || node.schemas.state === "idle") {
        if (node.name === own || nodes.length === 1) result.schemas.push(node);
        else result.left += 1;
      }
    } else if (node.objects.state === "loading") {
      result.busy = true;
    } else if (node.objects.state === "idle" && !SYSTEM.has(node.name.toLowerCase())) {
      result.objects.push(node);
    }
  }
  return result;
}

function placesOf(connection: Connection): Place[] {
  if (connection.databases.state !== "loaded") return [];
  return connection.databases.value.flatMap((node) =>
    node.objects.state === "loaded"
      ? node.objects.value.map((object) => ({
          conn: connection.id,
          session: connection.session.name,
          database: node.name,
          shown: node.parent ? `${node.parent} / ${node.label ?? node.name}` : node.name,
          object,
        }))
      : [],
  );
}

/** Finds a table, view or other object of the open connections by a part
 *  of its name and opens it (Ctrl+P). */
export function QuickOpen() {
  const open = useApp((s) => s.quickOpen);
  return open ? <QuickOpenWindow /> : null;
}

function QuickOpenWindow() {
  const { t, tf } = useI18n();
  const list = useConnections((s) => s.list);
  const [text, setText] = useState("");
  const [at, setAt] = useState(0);
  const rows = useRef<HTMLDivElement>(null);
  const close = () => useApp.setState({ quickOpen: false });

  // The place of the active tab, or of the selected node: its objects come
  // first.
  const [current] = useState(() => {
    const { tabs, active } = useTabs.getState();
    const tab = tabs.find((other) => other.id === active);
    const { selected } = useConnections.getState();
    const conn = (tab && tabConn(tab)) ?? selected?.conn;
    const node: Node | null = tab && (tab.kind === "object" || tab.kind === "info") ? tab.node : selected;
    const database = node && node.kind !== "server" && node.conn === conn ? node.database : undefined;
    return { conn, database: database ?? connectionOf(useConnections.getState().list, conn)?.session.database };
  });

  // What is not in the tree yet is read while the window is open, one
  // database of a connection at a time, so that its other work goes on.
  const state = useMemo(() => list.map((connection) => ({ connection, ...unread(connection) })), [list]);
  useEffect(() => {
    const store = useConnections.getState();
    for (const { connection, objects, schemas, busy } of state) {
      if (busy) continue;
      if (connection.databases.state === "idle") store.loadDatabases(connection.id);
      else if (schemas.length > 0) store.loadSchemas(connection.id, schemas[0].name);
      else if (objects.length > 0) {
        const next = objects.find((d) => connection.id === current.conn && d.name === current.database) ?? objects[0];
        store.loadObjects(connection.id, next.name);
      }
    }
  }, [state, current]);

  const places = useMemo(() => list.flatMap(placesOf), [list]);
  const found = useMemo(() => findPlaces(places, text, current), [places, text, current]);
  const shown = found.slice(0, SHOWN);
  const chosen = Math.min(at, shown.length - 1);
  const loading = state.some((s) => s.busy || s.objects.length > 0 || s.schemas.length > 0);
  const left = state.reduce((sum, s) => sum + s.left, 0);

  useEffect(() => {
    rows.current?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: "nearest" });
  }, [chosen, text]);

  const go = (place: Place | undefined, structure: boolean) => {
    if (!place) return;
    const node: Node = { kind: "object", conn: place.conn, database: place.database, object: place.object };
    close();
    useConnections.getState().select(node);
    useTabs.getState().openNode(node, true);
    const tab = useTabs.getState().active;
    if (structure && tab) useTabs.getState().setView(tab, "structure");
  };

  const onKeyDown = (event: React.KeyboardEvent) => {
    const move = (to: number) => {
      event.preventDefault();
      if (shown.length > 0) setAt((to + shown.length) % shown.length);
    };
    const clamp = (to: number) => Math.max(0, Math.min(shown.length - 1, to));
    if (event.key === "ArrowDown") move(chosen + 1);
    else if (event.key === "ArrowUp") move(chosen - 1);
    else if (event.key === "PageDown") move(clamp(chosen + 10));
    else if (event.key === "PageUp") move(clamp(chosen - 10));
    else if (event.key === "Enter" && !event.nativeEvent.isComposing) {
      event.preventDefault();
      go(shown[chosen], event.ctrlKey || event.metaKey);
    }
  };

  return (
    <Dialog open onOpenChange={(value) => !value && close()}>
      <DialogContent className="top-[12%] flex max-h-[76vh] translate-y-0 flex-col gap-0 p-0 sm:max-w-2xl" showCloseButton={false}>
        <DialogHeader className="sr-only">
          <DialogTitle>{t("quick.title")}</DialogTitle>
          <DialogDescription>{t("quick.placeholder")}</DialogDescription>
        </DialogHeader>
        <div className="relative shrink-0 border-b p-2">
          <Search className="absolute top-1/2 left-4.5 size-4 -translate-y-1/2 text-muted-foreground" />
          <Input
            autoFocus
            role="combobox"
            aria-expanded
            aria-controls="quick-open-list"
            aria-activedescendant={shown.length > 0 ? `quick-open-${chosen}` : undefined}
            spellCheck={false}
            value={text}
            placeholder={t("quick.placeholder")}
            className="h-9 border-0 pr-8 pl-9 shadow-none focus-visible:ring-0"
            onChange={(e) => {
              setText(e.target.value);
              setAt(0);
            }}
            onKeyDown={onKeyDown}
          />
          {loading && <Loader2 className="absolute top-1/2 right-4 size-4 -translate-y-1/2 animate-spin text-muted-foreground" />}
        </div>
        <div ref={rows} id="quick-open-list" role="listbox" className="min-h-0 flex-1 overflow-y-auto p-1">
          {shown.length === 0 && (
            <p className="px-3 py-4 text-center text-xs text-muted-foreground">
              {list.length === 0 ? t("quick.no_connection") : loading ? t("tree.loading") : t("quick.nothing")}
            </p>
          )}
          {shown.map((place, index) => {
            const connection = connectionOf(list, place.conn);
            return (
              <div
                key={`${place.conn}/${place.database}/${place.object.kind}/${place.object.name}`}
                id={`quick-open-${index}`}
                role="option"
                aria-selected={index === chosen}
                onMouseMove={() => index !== chosen && setAt(index)}
                onClick={(e) => go(place, e.ctrlKey || e.metaKey)}
                className={cn("flex cursor-default items-center gap-2 rounded px-2.5 py-1.5 text-sm", index === chosen && "bg-accent")}
              >
                <span className="shrink-0">{OBJECT_ICONS[place.object.kind]}</span>
                <span className="truncate">{place.object.name}</span>
                {place.object.kind !== "table" && (
                  <span className="shrink-0 text-[11px] text-muted-foreground">{t(KIND_KEYS[place.object.kind])}</span>
                )}
                <span className="ml-auto flex min-w-0 shrink-0 items-center gap-1.5 pl-3 text-xs text-muted-foreground">
                  <span className="max-w-56 truncate">{place.shown}</span>
                  <span>·</span>
                  <span className="max-w-40 truncate">{place.session}</span>
                  {connection && <SessionMark session={connection.session} />}
                </span>
              </div>
            );
          })}
        </div>
        <div className="flex shrink-0 flex-wrap gap-x-4 gap-y-1 border-t px-3 py-2 text-[11px] text-muted-foreground">
          <span>{t("quick.enter")}</span>
          <span>{tf("quick.structure", { keys: keysLabel("mod+enter") })}</span>
          {found.length > SHOWN && <span>{tf("quick.more", { shown: SHOWN, count: found.length })}</span>}
          {left > 0 && <span className="ml-auto">{tf("quick.left", { count: left })}</span>}
        </div>
      </DialogContent>
    </Dialog>
  );
}
