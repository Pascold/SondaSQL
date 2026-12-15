import { useEffect, useRef } from "react";

import { type CommandId, commandOf, eventKeys } from "@/lib/keymap";

/** What the commands of the keymap do; a command left out does nothing. */
export type Shortcuts = Partial<Record<CommandId, () => void>>;

/** Keys that cannot be changed, such as `"mod+1"`. */
export type FixedShortcuts = Partial<Record<string, () => void>>;

/** Handles the window-wide shortcuts, by the keymap of the settings.
 *  Editors that handle a key themselves stop its propagation, so it does
 *  not get here. */
export function useShortcuts(shortcuts: Shortcuts, fixed: FixedShortcuts = {}) {
  const current = useRef({ shortcuts, fixed });
  current.current = { shortcuts, fixed };
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      // The SQL editor handles its keys (F9, Ctrl+Enter, Esc) itself.
      if (event.defaultPrevented && (event.target as HTMLElement | null)?.closest?.(".cm-editor")) return;
      const keys = eventKeys(event);
      if (!keys) return;
      const command = commandOf(keys);
      const action = command
        ? current.current.shortcuts[command]
        : current.current.fixed[keys];
      if (action) {
        event.preventDefault();
        action();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);
}
