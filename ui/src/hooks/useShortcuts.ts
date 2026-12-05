import { useEffect, useRef } from "react";

import { hasCommandKey } from "@/lib/platform";

/** `"mod+w"` for Ctrl+W (Cmd+W on macOS), `"mod+shift+s"` for
 *  Ctrl+Shift+S, `"f5"` for a key alone. */
export type Shortcuts = Partial<Record<string, () => void>>;

/** Handles the window-wide shortcuts. Editors that handle a key themselves
 *  stop its propagation, so it does not get here. */
export function useShortcuts(shortcuts: Shortcuts) {
  const current = useRef(shortcuts);
  current.current = shortcuts;
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.altKey) return;
      // The SQL editor handles its keys (F9, Ctrl+Enter, Esc) itself.
      if (event.defaultPrevented && (event.target as HTMLElement | null)?.closest?.(".cm-editor")) return;
      const key = event.key.toLowerCase();
      const shift = event.shiftKey ? "shift+" : "";
      const name = hasCommandKey(event) ? `mod+${shift}${key}` : event.ctrlKey || event.metaKey ? null : key;
      const action = name ? current.current[name] : undefined;
      if (action) {
        event.preventDefault();
        action();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);
}
