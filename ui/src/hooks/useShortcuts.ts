import { useEffect, useRef } from "react";

import { type CommandId, commandOf, eventKeys } from "@/lib/keymap";

/** What the commands of the keymap do; a command left out does nothing. */
export type Shortcuts = Partial<Record<CommandId, () => void>>;

/** Keys that cannot be changed, such as `"mod+1"`. */
export type FixedShortcuts = Partial<Record<string, () => void>>;

/** True while a dialog is open over the window. */
function windowOpen(): boolean {
  return document.querySelector('[role="dialog"][data-state="open"], [role="alertdialog"][data-state="open"]') !== null;
}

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
      if (!action) return;
      // Behind an open window nothing changes; its keys, such as Esc, are its
      // own. The web view must not take the others: F5 would reload the page.
      if (windowOpen() && command !== "app.quit") {
        if (keys !== "escape") event.preventDefault();
        return;
      }
      event.preventDefault();
      action();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);
}
