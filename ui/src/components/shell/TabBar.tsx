import { Plus, X } from "lucide-react";
import type { ReactNode } from "react";

import { cn } from "@/lib/utils";
import { useI18n } from "@/lib/i18n";
import { useKeysLabels, withKeys } from "@/lib/keymap";

export interface TabInfo {
  id: string;
  title: string;
  icon?: ReactNode;
  /** A preview tab: the next click in the tree replaces it. */
  preview?: boolean;
  /** Tooltip, for example the full name. */
  hint?: string;
  /** Has changes not saved to its file. */
  modified?: boolean;
}

interface Props {
  tabs: TabInfo[];
  active: string | null;
  onSelect: (id: string) => void;
  onClose: (id: string) => void;
  /** Keeps a preview tab (double click). */
  onKeep: (id: string) => void;
  /** Opens a new query tab (the plus after the tabs). */
  onNew: () => void;
  /** Shown on the left of the bar, for example the button that opens the
   *  side panel again. */
  leading?: ReactNode;
}

/** Tabs of the main area: query editors, table data and structure. */
export function TabBar({ tabs, active, onSelect, onClose, onKeep, onNew, leading }: Props) {
  const { t } = useI18n();
  const keys = useKeysLabels();
  return (
    <div className="flex h-9 shrink-0 items-stretch border-b bg-sidebar">
      {leading}
      {/* The plus follows the last tab and stays in view when the tabs scroll. */}
      <div className="flex min-w-0 items-stretch overflow-x-auto" role="tablist">
        {tabs.map((tab) => {
          const selected = tab.id === active;
          return (
            <div
              key={tab.id}
              role="tab"
              aria-selected={selected}
              tabIndex={selected ? 0 : -1}
              title={tab.hint}
              onDoubleClick={() => onKeep(tab.id)}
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
              <span className={cn("truncate", tab.preview && "italic")}>{tab.title}</span>
              {tab.modified && <span className="size-1.5 shrink-0 rounded-full bg-primary" aria-label={t("file.modified")} />}
              <button
                type="button"
                title={withKeys(t("shell.close_tab"), keys("tab.close"))}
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
      <button
        type="button"
        title={withKeys(t("shell.new_query"), keys("query.new"))}
        aria-label={t("shell.new_query")}
        onClick={onNew}
        className="m-1 grid size-7 shrink-0 place-items-center rounded-sm text-muted-foreground hover:bg-accent hover:text-foreground"
      >
        <Plus className="size-4" />
      </button>
      <div className="flex-1" />
    </div>
  );
}
