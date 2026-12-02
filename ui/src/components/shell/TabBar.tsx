import { X } from "lucide-react";
import type { ReactNode } from "react";

import { cn } from "@/lib/utils";
import { useI18n } from "@/lib/i18n";
import { shortcutLabel } from "@/lib/platform";

export interface TabInfo {
  id: string;
  title: string;
  icon?: ReactNode;
}

interface Props {
  tabs: TabInfo[];
  active: string | null;
  onSelect: (id: string) => void;
  onClose: (id: string) => void;
  /** Shown on the left of the bar, for example the button that opens the
   *  side panel again. */
  leading?: ReactNode;
}

/** Tabs of the main area: query editors, table data and structure. */
export function TabBar({ tabs, active, onSelect, onClose, leading }: Props) {
  const { t } = useI18n();
  return (
    <div className="flex h-9 shrink-0 items-stretch border-b bg-sidebar">
      {leading}
      <div className="flex min-w-0 flex-1 items-stretch overflow-x-auto" role="tablist">
        {tabs.map((tab) => {
          const selected = tab.id === active;
          return (
            <div
              key={tab.id}
              role="tab"
              aria-selected={selected}
              tabIndex={selected ? 0 : -1}
              onMouseDown={(e) => {
                // A middle click closes the tab, like in browsers.
                if (e.button === 1) {
                  e.preventDefault();
                  onClose(tab.id);
                } else if (e.button === 0) {
                  onSelect(tab.id);
                }
              }}
              className={cn(
                "group relative flex max-w-56 min-w-28 cursor-default items-center gap-2 border-r pr-1.5 pl-3",
                selected
                  ? "bg-background text-foreground"
                  : "text-muted-foreground hover:bg-accent/50 hover:text-foreground",
              )}
            >
              {selected && <span className="absolute inset-x-0 top-0 h-0.5 bg-primary" />}
              {tab.icon}
              <span className="truncate">{tab.title}</span>
              <button
                type="button"
                title={`${t("shell.close_tab")} (${shortcutLabel("Ctrl+W")})`}
                onMouseDown={(e) => e.stopPropagation()}
                onClick={() => onClose(tab.id)}
                className={cn(
                  "ml-auto grid size-5 shrink-0 place-items-center rounded-sm hover:bg-accent",
                  selected ? "opacity-70" : "opacity-0 group-hover:opacity-70",
                )}
              >
                <X className="size-3.5" />
              </button>
            </div>
          );
        })}
      </div>
    </div>
  );
}
