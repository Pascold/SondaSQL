import { useEffect, useRef } from "react";

import { hasCommandKey } from "@/lib/platform";

/** Keys after the command key (Ctrl or Cmd), for example `","` or `"w"`. */
export type Shortcuts = Partial<Record<string, () => void>>;

/** Handles the window-wide shortcuts. Dialogs and editors that handle a
 *  key themselves stop it before it gets here. */
export function useShortcuts(shortcuts: Shortcuts) {
  const current = useRef(shortcuts);
  current.current = shortcuts;
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || !hasCommandKey(event) || event.altKey) return;
      const action = current.current[event.key.toLowerCase()];
      if (action) {
        event.preventDefault();
        action();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);
}
