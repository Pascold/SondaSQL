import { Info, Table2, Workflow } from "lucide-react";
import type { ReactNode } from "react";

import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import type { Node } from "@/stores/connections";
import { useTabs, type ObjectView } from "@/stores/tabs";

import { DataView } from "@/components/data/DataView";
import { StructureView } from "@/components/structure/StructureView";

import { InfoView } from "./InfoView";

interface Props {
  id: string;
  node: Extract<Node, { kind: "object" }>;
  view: ObjectView;
}

/** A table, view or routine: its rows (tables and views), its structure
 *  and details. */
export function ObjectTab({ id, node, view }: Props) {
  const { t } = useI18n();
  const setView = useTabs((s) => s.setView);
  const hasRows = node.object.kind === "table" || node.object.kind === "view";
  const views: { view: ObjectView; label: string; icon: ReactNode; enabled: boolean }[] = [
    { view: "data" as ObjectView, label: t("tree.tab_data"), icon: <Table2 className="size-3.5" />, enabled: hasRows },
    { view: "structure" as ObjectView, label: t("tree.tab_structure"), icon: <Workflow className="size-3.5" />, enabled: true },
    { view: "info" as ObjectView, label: t("tree.tab_info"), icon: <Info className="size-3.5" />, enabled: true },
  ].filter((item) => item.enabled);
  return (
    <div className="flex h-full flex-col">
      <div className="flex h-9 shrink-0 items-center gap-1 border-b px-2">
        {views.map((item) => (
          <button
            key={item.view}
            type="button"
            disabled={!item.enabled}
            onClick={() => setView(id, item.view)}
            className={cn(
              "flex h-6 items-center gap-1.5 rounded-md px-2 text-xs disabled:opacity-40",
              item.view === view ? "bg-accent text-accent-foreground" : "text-muted-foreground hover:text-foreground",
            )}
          >
            {item.icon}
            {item.label}
          </button>
        ))}
        <span className="selectable ml-auto truncate pl-3 text-xs text-muted-foreground">
          {node.database}.{node.object.name}
        </span>
      </div>
      <div className="min-h-0 flex-1">
        {view === "info" && <InfoView node={node} />}
        {view === "data" && hasRows && <DataView tab={id} node={node} />}
        {view === "structure" && <StructureView tab={id} node={node} />}

      </div>

    </div>
  );
}
