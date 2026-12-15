// Keyboard shortcuts read Ctrl on Windows and Linux, Cmd on macOS.
export const isMac = /mac/i.test(navigator.userAgent);

/** HeidiSQL keeps its sessions in the registry of Windows. */
export function isWindows(): boolean {
  return /windows/i.test(navigator.userAgent);
}
