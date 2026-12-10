// Keyboard shortcuts read Ctrl on Windows and Linux, Cmd on macOS.
export const isMac = /mac/i.test(navigator.userAgent);

/** "Ctrl+," on Windows and Linux, "⌘," on macOS. */
export function shortcutLabel(shortcut: string): string {
  return isMac ? shortcut.replace(/^Ctrl\+/, "⌘") : shortcut;
}

/** True if the event has the platform's command key (Ctrl or Cmd). */
export function hasCommandKey(event: KeyboardEvent): boolean {
  return isMac ? event.metaKey : event.ctrlKey;
}

/** HeidiSQL keeps its sessions in the registry of Windows. */
export function isWindows(): boolean {
  return /windows/i.test(navigator.userAgent);
}
