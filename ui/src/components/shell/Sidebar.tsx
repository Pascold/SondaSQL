import { Database, PanelLeftClose } from "lucide-react";

import { Button } from "@/components/ui/button";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { useI18n } from "@/lib/i18n";
import { shortcutLabel } from "@/lib/platform";

interface Props {
  onCollapse: () => void;
}

/** The left panel. It holds the tree of connections, databases and tables
 *  once connections can be opened. */
export function Sidebar({ onCollapse }: Props) {
  const { t } = useI18n();
  return (
    <aside className="flex h-full flex-col bg-sidebar text-sidebar-foreground">
      <div className="flex h-9 shrink-0 items-center justify-between border-b border-sidebar-border pr-1 pl-3">
        <span className="text-[11px] font-semibold tracking-wider text-muted-foreground uppercase">
          {t("shell.connections")}
        </span>
        <Tooltip>
          <TooltipTrigger asChild>
            <Button variant="ghost" size="icon" className="size-7" onClick={onCollapse}>
              <PanelLeftClose className="size-4" />
              <span className="sr-only">{t("shell.toggle_sidebar")}</span>
            </Button>
          </TooltipTrigger>
          <TooltipContent side="right">
            {t("shell.toggle_sidebar")} ({shortcutLabel("Ctrl+B")})
          </TooltipContent>
        </Tooltip>
      </div>
      <div className="flex flex-1 flex-col items-center justify-center gap-2 p-6 text-center">
        <Database className="size-8 text-muted-foreground/50" strokeWidth={1.5} />
        <p className="text-muted-foreground">{t("shell.no_connections")}</p>
        <p className="text-xs text-muted-foreground/80">{t("shell.no_connections_hint")}</p>
      </div>
    </aside>
  );
}
