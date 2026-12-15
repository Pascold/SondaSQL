import { ChevronDown, ChevronUp, Search, X } from "lucide-react";
import { useEffect, useRef } from "react";

import { useI18n } from "@/lib/i18n";
import { commandOf, eventKeys, useKeysLabel, withKeys } from "@/lib/keymap";
import type { FindResult } from "@/lib/results";
import { cn } from "@/lib/utils";

interface Props {
  text: string;
  found: FindResult | null;
  /** Bumped to put the focus into the field again (Ctrl+F once more). */
  focusKey: number;
  onText: (text: string) => void;
  onNext: (backwards: boolean) => void;
  onClose: () => void;
}

/** The search in a grid (Ctrl+F): the field, how many cells match and
 *  which of them is shown. */
export function FindBar({ text, found, focusKey, onText, onNext, onClose }: Props) {
  const { t, tf } = useI18n();
  const input = useRef<HTMLInputElement>(null);
  const nextKeys = useKeysLabel("grid.find_next");
  const previousKeys = useKeysLabel("grid.find_previous");
  useEffect(() => {
    input.current?.focus();
    input.current?.select();
  }, [focusKey]);
  const none = text !== "" && found !== null && found.count === 0;
  return (
    <div
      role="search"
      className="absolute top-8 right-3 z-30 flex h-8 items-center gap-1 rounded-md border bg-popover px-1.5 font-sans text-xs shadow-md"
      onKeyDown={(e) => e.stopPropagation()}
    >
      <Search className="size-3.5 shrink-0 text-muted-foreground" />
      <input
        ref={input}
        value={text}
        spellCheck={false}
        placeholder={t("grid.find_hint")}
        aria-label={t("grid.find_hint")}
        onChange={(e) => onText(e.target.value)}
        onKeyDown={(e) => {
          // Enter and Shift+Enter always; the keys of the settings too.
          const command = commandOf(eventKeys(e.nativeEvent), "grid");
          if (e.key === "Enter" || command === "grid.find_next" || command === "grid.find_previous") {
            e.preventDefault();
            onNext(e.key === "Enter" ? e.shiftKey : command === "grid.find_previous");
          } else if (e.key === "Escape") {
            e.preventDefault();
            onClose();
          }
        }}
        className={cn(
          "h-6 w-44 rounded-sm bg-transparent px-1 font-mono text-xs outline-none",
          none && "text-destructive",
        )}
      />
      <span className="min-w-16 text-right whitespace-nowrap text-muted-foreground tabular-nums">
        {text === "" || found === null
          ? ""
          : found.count === 0
            ? t("grid.find_none")
            : tf("grid.find_count", { number: found.number, count: found.count })}
      </span>
      <button
        type="button"
        title={withKeys(t("grid.find_previous"), ["Shift+Enter", previousKeys].filter(Boolean).join(", "))}
        disabled={!found || found.count === 0}
        onClick={() => onNext(true)}
        className="grid size-6 place-items-center rounded-sm text-muted-foreground hover:bg-accent hover:text-foreground disabled:opacity-40"
      >
        <ChevronUp className="size-3.5" />
      </button>
      <button
        type="button"
        title={withKeys(t("grid.find_next"), ["Enter", nextKeys].filter(Boolean).join(", "))}
        disabled={!found || found.count === 0}
        onClick={() => onNext(false)}
        className="grid size-6 place-items-center rounded-sm text-muted-foreground hover:bg-accent hover:text-foreground disabled:opacity-40"
      >
        <ChevronDown className="size-3.5" />
      </button>
      <button
        type="button"
        title={`${t("grid.find_close")} (Esc)`}
        onClick={onClose}
        className="grid size-6 place-items-center rounded-sm text-muted-foreground hover:bg-accent hover:text-foreground"
      >
        <X className="size-3.5" />
      </button>
    </div>
  );
}
