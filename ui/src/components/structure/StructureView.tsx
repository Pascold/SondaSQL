import { Copy, Loader2 } from "lucide-react";
import { useEffect } from "react";

import { ResultGrid } from "@/components/grid/ResultGrid";
import { SqlViewer } from "@/components/query/SqlViewer";
import { Button } from "@/components/ui/button";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import type { Node } from "@/stores/connections";
import { partsOf, useStructure, type StructurePart } from "@/stores/structure";
import { useDesigner } from "@/stores/designer";
import { useObjectEditor } from "@/stores/objectEditor";
import { useTabs } from "@/stores/tabs";
import type { ObjectKind } from "@/lib/worker";

import { ObjectEditor } from "./ObjectEditor";
import { TableDesigner } from "./TableDesigner";

interface Props {
  tab: string;
  node: Extract<Node, { kind: "object" }>;
}

/** The structure of an object: the table designer for a table, the editor
 *  of a view, routine or trigger (unless the database type has none), else
 *  the lists of the object. */
export function StructureView({ tab, node }: Props) {
  const unsupported = useDesigner((s) => s.views[tab]?.unsupported ?? false);
  const noEditor = useObjectEditor((s) => s.views[tab]?.unsupported ?? false);
  const kind = node.object.kind;
  // Sequences, types, extensions and aggregates only show their statement.
  const aggregate = node.object.detail === "aggregate";
  const shownOnly = kind === "sequence" || kind === "type" || kind === "extension" || aggregate;
  if (kind !== "table" && !noEditor && !shownOnly) {
    return (
      <ObjectEditor
        tab={tab}
        conn={node.conn}
        database={node.database}
        kind={kind}
        name={node.object.name}
        onSaved={(name) => name !== node.object.name && showObject(tab, node.conn, node.database, kind, name)}
        columns={kind === "view" ? <ObjectStructure tab={tab} node={node} /> : undefined}
      />
    );
  }
  if (kind === "table" && !unsupported) {
    return (
      <TableDesigner
        tab={tab}
        conn={node.conn}
        database={node.database}
        table={node.object.name}
        onSaved={(name) => name !== node.object.name && showTable(tab, node.conn, node.database, name)}
      />
    );
  }
  return <ObjectStructure tab={tab} node={node} />;
}

/** A table saved under a new name: its tab shows the new one. */
export function showTable(tab: string, conn: number, database: string, name: string) {
  showObject(tab, conn, database, "table", name);
}

/** An object saved under a new name (or made): its tab shows it. */
export function showObject(tab: string, conn: number, database: string, kind: ObjectKind, name: string) {
  const tabs = useTabs.getState();
  tabs.close(tab);
  tabs.openNode({ kind: "object", conn, database, object: { kind, name } }, true);
  const opened = useTabs.getState().active;
  if (opened) useTabs.getState().setView(opened, "structure");
}

/** Columns, indexes, foreign keys and the CREATE statement of an object,
 *  as far as its kind has them. */
function ObjectStructure({ tab, node }: Props) {
  const { t, tf } = useI18n();
  const view = useStructure((s) => s.views[tab]);
  useEffect(() => {
    useStructure.getState().open(tab, node.conn, node.database, node.object.name, node.object.kind);
  }, [tab, node.conn, node.database, node.object.name, node.object.kind]);
  if (!view) return null;

  const info = view.info;
  const counts: Record<StructurePart, number | null> = {
    columns: info?.structure.columns.length ?? null,
    indexes: info?.structure.indexes.length ?? null,
    foreignKeys: info?.structure.foreignKeys.length ?? null,
    create: null,
  };
  const label = (part: StructurePart) => {
    const count = counts[part] ?? 0;
    switch (part) {
      case "columns":
        return tf("structure.tab_columns", { count });
      case "indexes":
        return tf("structure.tab_indexes", { count });
      case "foreignKeys":
        return tf("structure.tab_foreign_keys", { count });
      case "create":
        return t("structure.tab_create");
    }
  };
  const listIndex: Partial<Record<StructurePart, number>> = { columns: 0, indexes: 1, foreignKeys: 2 };
  const shownList = listIndex[view.part];
  const list = info && shownList !== undefined ? info.lists[shownList] : null;

  return (
    <div className="flex h-full flex-col">
      <div className="flex h-8 shrink-0 items-stretch border-b bg-sidebar text-xs">
        {partsOf(view.kind).map((part) => (
          <button
            key={part}
            type="button"
            onClick={() => useStructure.getState().setPart(tab, part)}
            className={cn(
              "relative border-r px-3 whitespace-nowrap",
              view.part === part ? "bg-background text-foreground" : "text-muted-foreground hover:text-foreground",
            )}
          >
            {view.part === part && <span className="absolute inset-x-0 top-0 h-0.5 bg-primary" />}
            {label(part)}
          </button>
        ))}
        {view.loading !== null && <Loader2 className="my-auto ml-2 size-3.5 animate-spin text-muted-foreground" />}
        {info && view.part === "create" && (
          <Button
            size="sm"
            variant="ghost"
            className="my-0.5 mr-1 ml-auto h-7 gap-1.5"
            onClick={() => navigator.clipboard.writeText(info.structure.createStatement)}
          >
            <Copy className="size-3.5" />
            {t("structure.copy")}
          </Button>
        )}
      </div>
      <div className="relative min-h-0 flex-1">
        {view.error && (
          <p className="selectable m-3 rounded-md border border-destructive/40 bg-destructive/10 p-3 font-mono text-xs break-words whitespace-pre-wrap text-destructive">
            {view.error}
          </p>
        )}
        {!view.error && !info && (
          <div className="grid h-full place-items-center">
            <Loader2 className="size-5 animate-spin text-muted-foreground" />
          </div>
        )}
        {info && list && (list.rowCount === 0 ? (
          <p className="p-4 text-xs text-muted-foreground">{t("structure.none")}</p>
        ) : (
          <ResultGrid key={list.id} result={list} />
        ))}
        {info && view.part === "create" && <SqlViewer text={info.structure.createStatement} />}
      </div>
    </div>
  );
}
