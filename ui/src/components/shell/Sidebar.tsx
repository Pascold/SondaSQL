import { Database, PanelLeftClose, Plus, Search } from "lucide-react";

import { ObjectTree } from "@/components/tree/ObjectTree";
import { Button } from "@/components/ui/button";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { useI18n } from "@/lib/i18n";
import { useKeysLabels, withKeys } from "@/lib/keymap";
import { useApp } from "@/stores/app";
import { useConnections } from "@/stores/connections";

interface Props {
  onCollapse: () => void;
}

/** The left panel with the tree of open connections. */
export function Sidebar({ onCollapse }: Props) {
  const { t } = useI18n();
  const keys = useKeysLabels();
  const empty = useConnections((s) => s.list.length === 0);
  const openSessions = () => useApp.getState().setSessionManagerOpen(true);
  return (
    <aside className="flex h-full flex-col bg-sidebar text-sidebar-foreground">
      <div className="flex h-9 shrink-0 items-center justify-between border-b border-sidebar-border pr-1 pl-3">
        <span className="text-[11px] font-semibold tracking-wider text-muted-foreground uppercase">
          {t("shell.connections")}
        </span>
        <div className="flex items-center">
          {!empty && (
            <IconButton
              label={withKeys(t("quick.title"), keys("objects.open"))}
              onClick={() => useApp.setState({ quickOpen: true })}
            >
              <Search className="size-4" />
            </IconButton>
          )}
          <IconButton label={withKeys(t("menu.sessions"), keys("sessions.open"))} onClick={openSessions}>
            <Plus className="size-4" />
          </IconButton>
          <IconButton label={withKeys(t("shell.toggle_sidebar"), keys("sidebar.toggle"))} onClick={onCollapse}>
            <PanelLeftClose className="size-4" />
          </IconButton>
        </div>
      </div>
      {empty ? (
        <div className="flex flex-1 flex-col items-center justify-center gap-2 p-6 text-center">
          <Database className="size-8 text-muted-foreground/50" strokeWidth={1.5} />
          <p className="text-muted-foreground">{t("shell.no_connections")}</p>
          <p className="text-xs text-muted-foreground/80">{t("shell.no_connections_hint")}</p>
          <Button size="sm" variant="outline" className="mt-2" onClick={openSessions}>
            {t("menu.sessions")}
          </Button>
        </div>
      ) : (
        <div className="min-h-0 flex-1 overflow-auto" data-tree-scroll>
          <ObjectTree />
        </div>
      )}
    </aside>
  );
}

function IconButton({ label, onClick, children }: { label: string; onClick: () => void; children: React.ReactNode }) {
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <Button variant="ghost" size="icon" className="size-7" onClick={onClick}>
          {children}
          <span className="sr-only">{label}</span>
        </Button>
      </TooltipTrigger>
      <TooltipContent side="bottom">{label}</TooltipContent>
    </Tooltip>
  );
}
