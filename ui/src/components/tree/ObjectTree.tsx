import { Activity, CalendarClock, ChevronRight, Copy, CopyPlus, Database, DatabaseZap, Diff, Download, Eraser, Eye, FileCode2, FileSpreadsheet, FolderTree, FunctionSquare, Gauge, GitCompareArrows, ListOrdered, Loader2, Network, PenLine, Plus, Puzzle, RefreshCw, Search, Shapes, SquareFunction, SquareTerminal, Table2, TableProperties, Trash2, Unplug, Upload, UsersRound, Wrench, Zap } from "lucide-react";
import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { useShallow } from "zustand/react/shallow";

import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuShortcut,
  ContextMenuSub,
  ContextMenuSubContent,
  ContextMenuSubTrigger,
  ContextMenuTrigger,
} from "@/components/ui/context-menu";
import { dropPlace } from "@/lib/dropTarget";
import { useI18n } from "@/lib/i18n";
import type { Operation, QueryKind } from "@/lib/tools";
import { cn } from "@/lib/utils";
import { serverLabel, type DbObject, type ObjectKind } from "@/lib/worker";
import { connectionOf, nodeKey, useConnections, type Connection, type DatabaseNode, type Loadable, type Node } from "@/stores/connections";
import { DbIcon, productOf } from "@/components/shell/DbIcon";
import { SessionMark } from "@/components/shell/SessionMark";
import { disconnect } from "@/components/shell/UnsavedDialogs";
import { useApp } from "@/stores/app";
import { useDriver } from "@/stores/drivers";
import { useTabs } from "@/stores/tabs";
import { openQueryTemplate } from "@/stores/tools";

/** Server → databases → tables, views and routines. */
export function ObjectTree() {
  const list = useConnections((s) => s.list);
  return (
    <div className="flex flex-col py-1" role="tree">
      {list.map((connection) => (
        <ConnectionNode key={connection.id} connection={connection} />
      ))}
    </div>
  );
}

function useNode(node: Node) {
  const key = nodeKey(node);
  const selected = useConnections((s) => s.selected !== null && nodeKey(s.selected) === key);
  const expanded = useConnections((s) => s.expanded.has(key));
  const select = useConnections((s) => s.select);
  const toggle = useConnections((s) => s.toggle);
  const openNode = useTabs((s) => s.openNode);
  return {
    selected,
    expanded,
    toggle: () => toggle(node),
    open: (keep: boolean) => {
      select(node);
      openNode(node, keep);
    },
  };
}

function ConnectionNode({ connection }: { connection: Connection }) {
  const { t } = useI18n();
  const readOnly = connection.session.read_only ?? false;
  const node: Node = { kind: "server", conn: connection.id };
  const state = useNode(node);
  const refresh = useConnections((s) => s.refresh);
  const driver = useDriver(connection.id);
  return (
    <>
      <ContextMenu>
        <ContextMenuTrigger asChild>
          <Row
            depth={0}
            {...state}
            icon={<DbIcon product={productOf(connection.session, connection.info.product)} />}
            label={
              <span className="flex min-w-0 items-center gap-1.5">
                <span className="truncate font-medium">{connection.session.name}</span>
                <SessionMark session={connection.session} />
              </span>
            }
            detail={serverLabel(connection.info)}
            title={`${serverLabel(connection.info)} – ${connection.address}`}
          />
        </ContextMenuTrigger>
        <ContextMenuContent>
          <ContextMenuItem onSelect={() => refresh(node)}>
            <RefreshCw />
            {t("menu.refresh")}
            <ContextMenuShortcut>F5</ContextMenuShortcut>
          </ContextMenuItem>
          <ContextMenuItem disabled={readOnly} onSelect={() => useApp.setState({ importTarget: { conn: connection.id, database: null } })}>
            <Upload />
            {t("import.menu")}
          </ContextMenuItem>
          {(!driver || driver.processes) && (
            <ContextMenuItem onSelect={() => useTabs.getState().openProcesses(connection.id)}>
              <Activity />
              {t("processes.menu")}
            </ContextMenuItem>
          )}
          {(!driver || driver.variables) && (
            <ContextMenuItem onSelect={() => useTabs.getState().openVariables(connection.id)}>
              <Gauge />
              {t("variables.menu")}
            </ContextMenuItem>
          )}
          {(!driver || driver.users) && (
            <ContextMenuItem onSelect={() => useTabs.getState().openUsers(connection.id)}>
              <UsersRound />
              {t("users.menu")}
            </ContextMenuItem>
          )}
          {(!driver || driver.createsDatabases) && (
            <>
              <ContextMenuSeparator />
              <ContextMenuItem
                disabled={readOnly}
                onSelect={() =>
                  useApp.setState({ operation: { conn: connection.id, operation: { kind: "createDatabase", database: "" } } })
                }
              >
                <DatabaseZap />
                {t("operation.menu_createDatabase")}
              </ContextMenuItem>
            </>
          )}
          <ContextMenuSeparator />
          <ContextMenuItem onSelect={() => disconnect(connection.id)}>
            <Unplug />
            {t("menu.disconnect")}
          </ContextMenuItem>
        </ContextMenuContent>
      </ContextMenu>
      {state.expanded && (
        <Children loadable={connection.databases} depth={1}>
          {(databases) =>
            databases
              .filter((database) => !database.parent)
              .map((database) => <DatabaseRow key={database.name} conn={connection.id} database={database} />)
          }
        </Children>
      )}
    </>
  );
}

function DatabaseRow({ conn, database, depth = 1 }: { conn: number; database: DatabaseNode; depth?: number }) {
  const { t } = useI18n();
  const readOnly = useConnections((s) => connectionOf(s.list, conn)?.session.read_only ?? false);
  const driver = useDriver(conn);
  const node: Node = { kind: "database", conn, database: database.name };
  const state = useNode(node);
  const refresh = useConnections((s) => s.refresh);
  // A database of PostgreSQL holds schemas, which hold the objects.
  const withSchemas = !!driver?.schemas && !database.parent;
  const children = useConnections(
    useShallow((s) => {
      const c = connectionOf(s.list, conn);
      return withSchemas && c?.databases.state === "loaded"
        ? c.databases.value.filter((d) => d.parent === database.name)
        : [];
    }),
  );
  // An open database whose list was dropped (F5 on the server) loads it again.
  const reload = state.expanded && (withSchemas ? !database.schemas || database.schemas.state === "idle" : database.objects.state === "idle");
  useEffect(() => {
    if (!reload) return;
    if (withSchemas) useConnections.getState().loadSchemas(conn, database.name);
    else useConnections.getState().loadObjects(conn, database.name);
  }, [reload, withSchemas, conn, database.name]);
  // Kinds the object editor makes.
  const kinds = (driver?.objectKinds ?? ["view", "procedure", "function", "trigger", "event"]).filter((k) => EDITED.includes(k));
  const maintenance = driver ? driver.maintenance.length > 0 : true;
  const createsDatabases = driver?.createsDatabases ?? true;
  const label = database.label ?? database.name;
  return (
    <>
      <ContextMenu>
        <ContextMenuTrigger asChild>
          <Row
            depth={depth}
            {...state}
            icon={
              database.parent ? (
                <FolderTree className="size-3.5 text-muted-foreground" />
              ) : (
                <Database className="size-3.5 text-muted-foreground" />
              )
            }
            label={label}
            {...(withSchemas ? {} : dropPlace({ conn, database: database.name, table: "" }))}
          />
        </ContextMenuTrigger>
        <ContextMenuContent>
          <ContextMenuItem onSelect={() => refresh(node)}>
            <RefreshCw />
            {t("menu.refresh")}
            <ContextMenuShortcut>F5</ContextMenuShortcut>
          </ContextMenuItem>
          {!withSchemas && (
            <>
              <ContextMenuSeparator />
              <ContextMenuItem onSelect={() => useApp.setState({ objectExport: { conn, database: database.name } })}>
                <Download />
                {t("dump.menu_database")}
              </ContextMenuItem>
              <ContextMenuItem onSelect={() => useApp.setState({ copyTables: { conn, database: database.name, table: null } })}>
                <CopyPlus />
                {t("copy.menu")}
              </ContextMenuItem>
              <ContextMenuItem disabled={readOnly} onSelect={() => useApp.setState({ importTarget: { conn, database: database.name } })}>
                <Upload />
                {t("import.menu")}
              </ContextMenuItem>
              <ContextMenuItem onSelect={() => useTabs.getState().openSearch(conn, database.name)}>
                <Search />
                {t("search.menu")}
              </ContextMenuItem>
              <ContextMenuItem onSelect={() => useTabs.getState().openDiagram(conn, database.name, null)}>
                <Network />
                {t("diagram.menu")}
              </ContextMenuItem>
              <ContextMenuItem onSelect={() => useApp.setState({ compare: { conn, database: database.name, table: null } })}>
                <GitCompareArrows />
                {t("compare.menu")}
              </ContextMenuItem>
              {maintenance && (
                <ContextMenuItem
                  disabled={readOnly}
                  onSelect={() => useApp.setState({ maintenance: { conn, database: database.name, tables: [] } })}
                >
                  <Wrench />
                  {t("maintenance.menu")}
                </ContextMenuItem>
              )}
              <ContextMenuSeparator />
              <ContextMenuSub>
                <ContextMenuSubTrigger disabled={readOnly}>
                  <Plus />
                  {t("objects.menu_new")}
                </ContextMenuSubTrigger>
                <ContextMenuSubContent>
                  <ContextMenuItem onSelect={() => useTabs.getState().openNewTable(conn, database.name)}>
                    <TableProperties />
                    {t("design.menu_new_table")}
                  </ContextMenuItem>
                  <ContextMenuItem
                    onSelect={() => useApp.setState({ csvImport: { conn, database: database.name, table: "", create: true } })}
                  >
                    <FileSpreadsheet />
                    {t("csv.menu_new_table")}
                  </ContextMenuItem>
                  {kinds.map((kind) => (
                    <ContextMenuItem key={kind} onSelect={() => useTabs.getState().openNewObject(conn, database.name, kind)}>
                      {OBJECT_ICONS[kind]}
                      {t(`objects.menu_new_${kind}`)}
                    </ContextMenuItem>
                  ))}
                </ContextMenuSubContent>
              </ContextMenuSub>
            </>
          )}
          {createsDatabases && !database.parent && (
            <>
              <ContextMenuItem
                disabled={readOnly}
                onSelect={() => useApp.setState({ operation: { conn, operation: { kind: "createDatabase", database: "" } } })}
              >
                <DatabaseZap />
                {t("operation.menu_createDatabase")}
              </ContextMenuItem>
              <ContextMenuItem
                variant="destructive"
                disabled={readOnly}
                onSelect={() =>
                  useApp.setState({ operation: { conn, operation: { kind: "dropDatabase", database: database.name } } })
                }
              >
                <Trash2 />
                {t("operation.menu_dropDatabase")}
              </ContextMenuItem>
            </>
          )}
        </ContextMenuContent>
      </ContextMenu>
      {state.expanded && withSchemas && (
        <Children loadable={database.schemas ?? { state: "idle" }} depth={depth + 1}>
          {() =>
            children.map((schema) => <DatabaseRow key={schema.name} conn={conn} database={schema} depth={depth + 1} />)
          }
        </Children>
      )}
      {state.expanded && !withSchemas && (
        <Children loadable={database.objects} depth={depth + 1}>
          {(objects) =>
            objects.length === 0 ? (
              <p className="py-0.5 italic text-muted-foreground" style={{ paddingLeft: indent(depth + 1) + 18 }}>
                {t("tree.empty")}
              </p>
            ) : (
              <ObjectRows objects={objects} conn={conn} database={database.name} depth={depth + 1} />
            )
          }
        </Children>
      )}
    </>
  );
}

/** The height of a row (`h-6`), in pixels. */
const ROW_HEIGHT = 24;
/** A list up to this long is drawn whole. */
const DRAWN_WHOLE = 200;
/** Rows drawn above and below what is seen. */
const OVERSCAN = 20;

/** The objects of a database. Of a long list only the rows in sight are
 *  drawn, with empty space for the others. */
function ObjectRows({ objects, conn, database, depth }: { objects: DbObject[]; conn: number; database: string; depth: number }) {
  const long = objects.length > DRAWN_WHOLE;
  const box = useRef<HTMLDivElement>(null);
  const [range, setRange] = useState({ from: 0, to: DRAWN_WHOLE });
  useLayoutEffect(() => {
    const list = box.current;
    const scroller = list?.closest<HTMLElement>("[data-tree-scroll]");
    if (!long || !list || !scroller) return;
    const update = () => {
      const above = scroller.getBoundingClientRect().top - list.getBoundingClientRect().top;
      const from = Math.min(objects.length, Math.max(0, Math.floor(above / ROW_HEIGHT) - OVERSCAN));
      const to = Math.max(from, Math.ceil((above + scroller.clientHeight) / ROW_HEIGHT) + OVERSCAN);
      setRange((now) => (now.from === from && now.to === to ? now : { from, to }));
    };
    update();
    scroller.addEventListener("scroll", update, { passive: true });
    // The panel, or the nodes above, can change their size.
    const observer = new ResizeObserver(update);
    observer.observe(scroller);
    if (scroller.firstElementChild) observer.observe(scroller.firstElementChild);
    return () => {
      scroller.removeEventListener("scroll", update);
      observer.disconnect();
    };
  }, [long, objects.length]);
  const from = long ? range.from : 0;
  const drawn = long ? objects.slice(from, range.to) : objects;
  return (
    <div
      ref={box}
      role="group"
      style={long ? { paddingTop: from * ROW_HEIGHT, paddingBottom: (objects.length - from - drawn.length) * ROW_HEIGHT } : undefined}
    >
      {drawn.map((object) => (
        <ObjectRow key={`${object.kind}/${object.name}`} node={{ kind: "object", conn, database, object }} depth={depth} />
      ))}
    </div>
  );
}

/** Kinds of objects the object editor makes and changes. */
const EDITED: ObjectKind[] = ["view", "procedure", "function", "trigger", "event"];

/** Kinds of objects that are only shown and dropped. */
const SHOWN: ObjectKind[] = ["sequence", "type", "extension"];

/** The icon of each kind of object. */
export const OBJECT_ICONS: Record<ObjectKind, ReactNode> = {
  table: <Table2 className="size-3.5 text-muted-foreground" />,
  view: <Eye className="size-3.5 text-muted-foreground" />,
  procedure: <SquareFunction className="size-3.5 text-muted-foreground" />,
  function: <FunctionSquare className="size-3.5 text-muted-foreground" />,
  trigger: <Zap className="size-3.5 text-muted-foreground" />,
  event: <CalendarClock className="size-3.5 text-muted-foreground" />,
  sequence: <ListOrdered className="size-3.5 text-muted-foreground" />,
  type: <Shapes className="size-3.5 text-muted-foreground" />,
  extension: <Puzzle className="size-3.5 text-muted-foreground" />,
};

/** Text key of the kind shown next to views and routines. */
export const KIND_KEYS: Record<ObjectKind, string> = {
  table: "tree.table",
  view: "tree.view",
  procedure: "tree.procedure",
  function: "tree.function",
  trigger: "tree.trigger",
  event: "tree.event",
  sequence: "tree.sequence",
  type: "tree.type",
  extension: "tree.extension",
};

/** Details of types the tree names. */
const TYPE_DETAILS = ["enum", "domain", "composite", "range"];

/** What the tree shows right of an object: its kind, or more. */
function objectDetail(object: DbObject, t: (key: string) => string): string | undefined {
  const detail = object.detail ?? "";
  switch (object.kind) {
    case "table":
      return undefined;
    case "view":
      return detail === "materialized" ? t("tree.materialized_view") : t(KIND_KEYS.view);
    case "function":
      return detail === "aggregate" ? t("tree.aggregate") : t(KIND_KEYS.function);
    case "type":
      return TYPE_DETAILS.includes(detail) ? t(`tree.type_${detail}`) : t(KIND_KEYS.type);
    case "extension":
      return detail ? `${t(KIND_KEYS.extension)} ${detail}` : t(KIND_KEYS.extension);
    default:
      return t(KIND_KEYS[object.kind]);
  }
}

function ObjectRow({ node, depth = 2 }: { node: Extract<Node, { kind: "object" }>; depth?: number }) {
  const { t } = useI18n();
  const readOnly = useConnections((s) => connectionOf(s.list, node.conn)?.session.read_only ?? false);
  const driver = useDriver(node.conn);
  const state = useNode(node);
  const kind = node.object.kind;
  const row = (
    <Row
      depth={depth}
      {...state}
      leaf
      icon={OBJECT_ICONS[kind]}
      label={node.object.name}
      detail={objectDetail(node.object, t)}
      {...(kind === "table" ? dropPlace({ conn: node.conn, database: node.database, table: node.object.name }) : {})}
    />
  );
  const { conn, database } = node;
  const name = node.object.name;
  const operate = (operation: Operation) => useApp.setState({ operation: { conn, operation } });
  const edit = () => {
    state.open(true);
    const opened = useTabs.getState().active;
    if (opened) useTabs.getState().setView(opened, "structure");
  };

  // Sequences, types, extensions and aggregates show their CREATE statement.
  const aggregate = kind === "function" && node.object.detail === "aggregate";
  if (SHOWN.includes(kind) || aggregate) {
    return (
      <ContextMenu>
        <ContextMenuTrigger asChild>{row}</ContextMenuTrigger>
        <ContextMenuContent>
          <ContextMenuItem onSelect={edit}>
            <FileCode2 />
            {t("objects.menu_show_create")}
          </ContextMenuItem>
          <ContextMenuSeparator />
          <ContextMenuItem
            variant="destructive"
            disabled={readOnly}
            onSelect={() =>
              operate(
                aggregate ? { kind: "dropRoutine", database, name, function: true } : { kind: "dropObject", database, name, object: kind },
              )
            }
          >
            <Trash2 />
            {t(`objects.menu_drop_${aggregate ? "aggregate" : kind}`)}
          </ContextMenuItem>
        </ContextMenuContent>
      </ContextMenu>
    );
  }

  // Routines, triggers and events have no rows: they are edited or dropped.
  if (kind !== "table" && kind !== "view") {
    const drop: Operation =
      kind === "trigger"
        ? { kind: "dropTrigger", database, name }
        : kind === "event"
          ? { kind: "dropEvent", database, name }
          : { kind: "dropRoutine", database, name, function: kind === "function" };
    return (
      <ContextMenu>
        <ContextMenuTrigger asChild>{row}</ContextMenuTrigger>
        <ContextMenuContent>
          <ContextMenuItem onSelect={edit}>
            <PenLine />
            {t(`objects.menu_edit_${kind}`)}
          </ContextMenuItem>
          <ContextMenuSeparator />
          <ContextMenuItem variant="destructive" disabled={readOnly} onSelect={() => operate(drop)}>
            <Trash2 />
            {t(`objects.menu_drop_${kind}`)}
          </ContextMenuItem>
        </ContextMenuContent>
      </ContextMenu>
    );
  }

  const open = () => useApp.setState({ objectExport: { conn, database, table: name } });
  // A view can only be read.
  const queries: QueryKind[] = kind === "table" ? ["select", "insert", "update", "delete"] : ["select"];
  return (
    <ContextMenu>
      <ContextMenuTrigger asChild>{row}</ContextMenuTrigger>
      <ContextMenuContent>
        <ContextMenuSub>
          <ContextMenuSubTrigger>
            <SquareTerminal />
            {t("template.menu")}
          </ContextMenuSubTrigger>
          <ContextMenuSubContent>
            {queries.map((query) => (
              <ContextMenuItem key={query} onSelect={() => openQueryTemplate(conn, database, name, kind, query)}>
                {t(`template.${query}`)}
              </ContextMenuItem>
            ))}
          </ContextMenuSubContent>
        </ContextMenuSub>
        <ContextMenuItem onSelect={open}>
          <Download />
          {t("dump.menu_table")}
        </ContextMenuItem>
        <ContextMenuItem onSelect={() => useApp.setState({ copyTables: { conn, database, table: name } })}>
          <CopyPlus />
          {t("copy.menu")}
        </ContextMenuItem>
        <ContextMenuSeparator />
        {kind === "table" ? (
          <>
            <ContextMenuItem disabled={readOnly} onSelect={() => operate({ kind: "renameTable", database, table: name, name })}>
              <PenLine />
              {t("operation.menu_renameTable")}
            </ContextMenuItem>
            <ContextMenuItem
              disabled={readOnly}
              onSelect={() => operate({ kind: "copyTable", database, table: name, name: "", data: true, columns: [] })}
            >
              <Copy />
              {t("operation.menu_copyTable")}
            </ContextMenuItem>
            <ContextMenuItem disabled={readOnly} onSelect={() => useApp.setState({ csvImport: { conn, database, table: name } })}>
              <Upload />
              {t("csv.menu")}
            </ContextMenuItem>
            <ContextMenuItem onSelect={() => useTabs.getState().openDiagram(conn, database, name)}>
              <Network />
              {t("diagram.menu")}
            </ContextMenuItem>
            <ContextMenuItem onSelect={() => useApp.setState({ compare: { conn, database, table: name } })}>
              <GitCompareArrows />
              {t("compare.menu")}
            </ContextMenuItem>
            <ContextMenuItem onSelect={() => useApp.setState({ compareData: { conn, database, table: name } })}>
              <Diff />
              {t("compare_data.menu")}
            </ContextMenuItem>
            {(!driver || driver.maintenance.length > 0) && (
              <ContextMenuItem
                disabled={readOnly}
                onSelect={() => useApp.setState({ maintenance: { conn, database, tables: [name] } })}
              >
                <Wrench />
                {t("maintenance.menu")}
              </ContextMenuItem>
            )}
            {(!driver || driver.objectKinds.includes("trigger")) && (
              <ContextMenuItem disabled={readOnly} onSelect={() => useTabs.getState().openNewObject(conn, database, "trigger", name)}>
                <Zap />
                {t("objects.menu_new_trigger")}
              </ContextMenuItem>
            )}
            <ContextMenuSeparator />
            <ContextMenuItem
              variant="destructive"
              disabled={readOnly}
              onSelect={() => operate({ kind: "emptyTable", database, table: name })}
            >
              <Eraser />
              {t("operation.menu_emptyTable")}
            </ContextMenuItem>
            <ContextMenuItem variant="destructive" disabled={readOnly} onSelect={() => operate({ kind: "dropTable", database, table: name })}>
              <Trash2 />
              {t("operation.menu_dropTable")}
            </ContextMenuItem>
          </>
        ) : (
          <>
            <ContextMenuItem onSelect={edit}>
              <PenLine />
              {t("objects.menu_edit_view")}
            </ContextMenuItem>
            {node.object.detail === "materialized" && (
              <ContextMenuItem disabled={readOnly} onSelect={() => operate({ kind: "refreshView", database, view: name })}>
                <RefreshCw />
                {t("operation.menu_refreshView")}
              </ContextMenuItem>
            )}
            <ContextMenuSeparator />
            <ContextMenuItem variant="destructive" disabled={readOnly} onSelect={() => operate({ kind: "dropView", database, view: name })}>
              <Trash2 />
              {t("operation.menu_dropView")}
            </ContextMenuItem>
          </>
        )}
      </ContextMenuContent>
    </ContextMenu>
  );
}

function Children<T>(props: { loadable: Loadable<T>; depth: number; children: (value: T) => ReactNode }) {
  const { t } = useI18n();
  const pad = { paddingLeft: indent(props.depth) + 18 };
  switch (props.loadable.state) {
    case "idle":
    case "loading":
      return (
        <p className="flex items-center gap-1.5 py-0.5 text-muted-foreground" style={pad}>
          <Loader2 className="size-3 animate-spin" />
          {t("tree.loading")}
        </p>
      );
    case "failed":
      return (
        <p className="selectable py-0.5 pr-2 text-xs break-words text-destructive" style={pad}>
          {props.loadable.error}
        </p>
      );
    case "loaded":
      return <>{props.children(props.loadable.value)}</>;
  }
}

function indent(depth: number): number {
  return 6 + depth * 14;
}

interface RowProps extends React.HTMLAttributes<HTMLDivElement> {
  depth: number;
  selected: boolean;
  expanded: boolean;
  leaf?: boolean;
  toggle: () => void;
  open: (keep: boolean) => void;
  icon: ReactNode;
  label: ReactNode;
  detail?: string;
}

/** One line of the tree. A click selects and previews, a double click
 *  keeps the tab (and opens or closes a node with children). */
function Row({
  depth,
  selected,
  expanded,
  leaf,
  toggle,
  open,
  icon,
  label,
  detail,
  className,
  onContextMenu,
  style,
  ...rest
}: RowProps) {
  return (
    <div
      role="treeitem"
      aria-selected={selected}
      aria-expanded={leaf ? undefined : expanded}
      tabIndex={-1}
      onClick={() => open(false)}
      onDoubleClick={() => {
        open(true);
        if (!leaf) toggle();
      }}
      onContextMenu={(e) => {
        open(false);
        onContextMenu?.(e);
      }}
      className={cn(
        "group flex h-6 cursor-default items-center gap-1.5 pr-2 whitespace-nowrap",
        selected ? "bg-sidebar-accent text-sidebar-accent-foreground" : "hover:bg-sidebar-accent/50",
        "data-drop-over:bg-primary/15 data-drop-over:outline-2 data-drop-over:-outline-offset-2 data-drop-over:outline-primary",
        className,
      )}
      // A context menu trigger passes its own style; the indent stays.
      style={{ ...style, paddingLeft: indent(depth) }}
      {...rest}
    >
      {leaf ? (
        <span className="w-3.5 shrink-0" />
      ) : (
        <button
          type="button"
          tabIndex={-1}
          onClick={(e) => {
            e.stopPropagation();
            toggle();
          }}
          onDoubleClick={(e) => e.stopPropagation()}
          className="grid size-3.5 shrink-0 place-items-center rounded-sm text-muted-foreground hover:text-foreground"
        >
          <ChevronRight className={cn("size-3.5 transition-transform", expanded && "rotate-90")} />
        </button>
      )}
      <span className="shrink-0">{icon}</span>
      <span className="min-w-0 truncate">{label}</span>
      {detail && <span className="ml-auto shrink-0 pl-2 text-[11px] text-muted-foreground">{detail}</span>}
    </div>
  );
}
