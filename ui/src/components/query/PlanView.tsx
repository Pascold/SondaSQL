import { TriangleAlert } from "lucide-react";

import { useI18n } from "@/lib/i18n";
import type { PlanNode } from "@/lib/results";
import { cn } from "@/lib/utils";

/** A query plan as a tree: each step with its rows and cost, full table
 *  scans marked. */
export function PlanView({ plan }: { plan: PlanNode }) {
  const { t } = useI18n();
  const scans = countScans(plan);
  return (
    <div className="selectable h-full overflow-auto p-3 font-sans text-xs">
      {scans > 0 && (
        <p className="mb-2 flex items-center gap-1.5 text-warning">
          <TriangleAlert className="size-3.5" />
          {t("plan.full_scans")}
        </p>
      )}
      <Step node={plan} depth={0} />
    </div>
  );
}

function countScans(node: PlanNode): number {
  return (node.fullScan ? 1 : 0) + node.children.reduce((n, child) => n + countScans(child), 0);
}

function Step({ node, depth }: { node: PlanNode; depth: number }) {
  const { t } = useI18n();
  return (
    <div className={cn(depth > 0 && "ml-4 border-l border-border pl-3")}>
      <div
        className={cn(
          "my-1 rounded-md border px-2.5 py-1.5",
          node.fullScan ? "border-warning/60 bg-warning/10" : "border-border bg-sidebar",
        )}
      >
        <div className="flex flex-wrap items-center gap-2">
          <span className="font-medium text-foreground">{node.label}</span>
          {node.fullScan && (
            <span className="rounded bg-warning/20 px-1.5 text-[11px] text-warning">{t("plan.full_scan")}</span>
          )}
          {node.rows !== null && (
            <span className="text-muted-foreground tabular-nums">
              {t("plan.rows")} <span className="text-foreground">{node.rows}</span>
            </span>
          )}
          {node.cost !== null && (
            <span className="text-muted-foreground tabular-nums">
              {t("plan.cost")} <span className="text-foreground">{node.cost}</span>
            </span>
          )}
        </div>
        {node.details.length > 0 && (
          <ul className="mt-0.5 font-mono text-[11px] text-muted-foreground">
            {node.details.map((detail, i) => (
              <li key={i} className="break-all">
                {detail}
              </li>
            ))}
          </ul>
        )}
      </div>
      {node.children.map((child, i) => (
        <Step key={i} node={child} depth={depth + 1} />
      ))}
    </div>
  );
}
