import { Ban, FileDown } from "lucide-react";

import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";

/** What dropping files on the window does, or why it does nothing. */
export interface DropPlan {
  key: string;
  args?: Record<string, string>;
  /** `null` when the files cannot be dropped now. */
  run: (() => void) | null;
  /** The tables of the tree take the files too. */
  tree?: boolean;
}

/** Covers the window while files are dragged over it, but for the tree up to
 *  `left` where its tables take them. */
export function DropHint({ plan, paths, left }: { plan: DropPlan; paths: string[]; left: number }) {
  const { tf } = useI18n();
  const Icon = plan.run ? FileDown : Ban;
  const names = paths.map((path) => path.split(/[\\/]/).pop());
  return (
    <div
      data-drop-hint
      role="status"
      style={{ left }}
      className="pointer-events-none fixed inset-0 z-[100] bg-background/80 p-4 backdrop-blur-xs duration-150 animate-in fade-in-0"
    >
      <div
        className={cn(
          "flex h-full flex-col items-center justify-center gap-3 rounded-xl border-2 border-dashed p-8 text-center",
          plan.run ? "border-primary bg-primary/5" : "border-destructive/60 bg-destructive/5",
        )}
      >
        <Icon className={cn("size-12", plan.run ? "text-primary" : "text-destructive")} strokeWidth={1.5} />
        <p className="text-lg font-semibold">{tf(plan.key, plan.args ?? {})}</p>
        <p className="max-w-full truncate font-mono text-xs text-muted-foreground">
          {names.slice(0, 3).join(", ")}
          {names.length > 3 && ` +${names.length - 3}`}
        </p>
      </div>
    </div>
  );
}
