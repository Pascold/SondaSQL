// Keyboard shortcuts: the commands that have one, their default keys and
// the keys the user chose instead. Keys are written like "mod+shift+t":
// `mod` is Ctrl on Windows and Linux and Cmd on macOS, then `alt` and
// `shift`, then the key as `KeyboardEvent.key` names it, in lower case
// ("t", "f9", "enter", "pagedown", ",").
import { create } from "zustand";

import { isMac } from "./platform";

/** Where a shortcut works. Shortcuts of the window work everywhere, also
 *  in a grid or the SQL editor; those of a grid only when it has the
 *  focus. */
export type ShortcutScope = "window" | "query" | "grid";

export interface ShortcutCommand {
  /** Also the text key: `shortcuts.<id with "_" for ".">`. */
  id: string;
  scope: ShortcutScope;
  keys: string;
}

export const SHORTCUT_COMMANDS = [
  { id: "sessions.open", scope: "window", keys: "mod+o" },
  { id: "objects.open", scope: "window", keys: "mod+p" },
  { id: "query.new", scope: "window", keys: "mod+t" },
  { id: "tab.close", scope: "window", keys: "mod+w" },
  { id: "tab.next", scope: "window", keys: "mod+tab" },
  { id: "tab.previous", scope: "window", keys: "mod+shift+tab" },
  { id: "sidebar.toggle", scope: "window", keys: "mod+b" },
  { id: "refresh", scope: "window", keys: "f5" },
  { id: "file.open", scope: "window", keys: "mod+shift+o" },
  { id: "file.save", scope: "window", keys: "mod+s" },
  { id: "file.save_as", scope: "window", keys: "mod+shift+s" },
  { id: "history.open", scope: "window", keys: "mod+h" },
  { id: "settings.open", scope: "window", keys: "mod+," },
  { id: "app.quit", scope: "window", keys: "mod+q" },
  { id: "query.run_all", scope: "query", keys: "f9" },
  { id: "query.run_current", scope: "query", keys: "mod+enter" },
  { id: "query.run_selection", scope: "query", keys: "mod+f9" },
  { id: "query.explain", scope: "query", keys: "mod+e" },
  { id: "query.cancel", scope: "query", keys: "escape" },
  { id: "query.format", scope: "query", keys: "mod+shift+f" },
  { id: "transaction.toggle", scope: "window", keys: "" },
  { id: "transaction.commit", scope: "window", keys: "" },
  { id: "transaction.rollback", scope: "window", keys: "" },
  { id: "grid.copy", scope: "grid", keys: "mod+c" },
  { id: "grid.find", scope: "grid", keys: "mod+f" },
  { id: "grid.find_next", scope: "grid", keys: "f3" },
  { id: "grid.find_previous", scope: "grid", keys: "shift+f3" },
  { id: "grid.edit", scope: "grid", keys: "f2" },
  { id: "grid.view_cell", scope: "grid", keys: "shift+enter" },
  { id: "grid.duplicate", scope: "grid", keys: "mod+d" },
  { id: "grid.record_next", scope: "grid", keys: "pagedown" },
  { id: "grid.record_previous", scope: "grid", keys: "pageup" },
] as const satisfies readonly ShortcutCommand[];

export type CommandId = (typeof SHORTCUT_COMMANDS)[number]["id"];

/** The keys of each command. */
export type Keymap = Record<CommandId, string>;

export const DEFAULT_KEYMAP = Object.fromEntries(SHORTCUT_COMMANDS.map((c) => [c.id, c.keys])) as Keymap;

/** The text key of a command's name. */
export const commandLabelKey = (id: CommandId) => `shortcuts.${id.replace(/\./g, "_")}`;

/** The keymap with the changes of the settings; unknown ids are left out.
 *  Keys the user gave to a command are no longer the default of another,
 *  such as one that is new in this version. */
export function keymapOf(changes: Record<string, string> | undefined): Keymap {
  const keymap = { ...DEFAULT_KEYMAP };
  for (const [id, keys] of Object.entries(changes ?? {})) {
    if (id in keymap) keymap[id as CommandId] = keys;
  }
  const chosen = new Set(Object.values(changes ?? {}));
  for (const { id, keys } of SHORTCUT_COMMANDS) {
    if (!(changes && id in changes) && chosen.has(keys)) keymap[id] = "";
  }
  return keymap;
}

/** Only what differs from the defaults goes into the settings. */
export function keymapChanges(keymap: Keymap): Record<string, string> {
  return Object.fromEntries(Object.entries(keymap).filter(([id, keys]) => DEFAULT_KEYMAP[id as CommandId] !== keys));
}

const MODIFIER_KEYS = new Set(["control", "shift", "alt", "meta", "altgraph", "os", "capslock", "numlock", "dead", "unidentified", "process"]);

/** The keys of a key press, or `null` for a modifier alone or Ctrl on
 *  macOS (which is not the command key there). */
export function eventKeys(event: KeyboardEvent): string | null {
  let key = event.key.toLowerCase();
  if (MODIFIER_KEYS.has(key)) return null;
  // Shift changes digits into signs; the digit is the key.
  if (/^Digit\d$/.test(event.code)) key = event.code.slice(5);
  else if (key === " ") key = "space";
  const command = isMac ? event.metaKey : event.ctrlKey;
  if (isMac ? event.ctrlKey : event.metaKey) return null;
  // AltGr on Windows is Ctrl+Alt and types a letter: not a shortcut.
  if (event.getModifierState?.("AltGraph")) return null;
  return [command && "mod", event.altKey && "alt", event.shiftKey && "shift", key].filter(Boolean).join("+");
}

const KEY_NAMES: Record<string, string> = {
  enter: "Enter",
  escape: "Esc",
  tab: "Tab",
  space: "Space",
  pageup: "PageUp",
  pagedown: "PageDown",
  home: "Home",
  end: "End",
  insert: "Ins",
  delete: "Del",
  backspace: "Backspace",
  arrowup: "↑",
  arrowdown: "↓",
  arrowleft: "←",
  arrowright: "→",
};

/** "Ctrl+Shift+T" on Windows and Linux, "⌘⇧T" on macOS; "" for none. */
export function keysLabel(keys: string): string {
  if (!keys) return "";
  const parts = keys.split("+");
  // A "+" key splits into two empty parts.
  let key = parts.pop() ?? "";
  if (key === "" && keys.endsWith("+")) {
    parts.pop();
    key = "+";
  }
  const name = KEY_NAMES[key] ?? (key.length === 1 ? key.toUpperCase() : key.replace(/^f(\d+)$/, "F$1"));
  if (isMac) {
    const symbols: Record<string, string> = { mod: "⌘", alt: "⌥", shift: "⇧" };
    return parts.map((p) => symbols[p] ?? p).join("") + name;
  }
  const names: Record<string, string> = { mod: "Ctrl", alt: "Alt", shift: "Shift" };
  return [...parts.map((p) => names[p] ?? p), name].join("+");
}

/** A key that needs no modifier to be a shortcut: function keys and the
 *  like. Letters and digits alone would stop typing. */
export function standsAlone(keys: string): boolean {
  const key = keys.split("+").pop() ?? "";
  return /^f\d+$/.test(key) || ["escape", "pageup", "pagedown", "insert", "delete", "home", "end"].includes(key);
}

/** The command that already has `keys`, other than `except`. */
export function commandWithKeys(keymap: Keymap, keys: string, except?: CommandId): CommandId | null {
  if (!keys) return null;
  for (const [id, assigned] of Object.entries(keymap)) {
    if (id !== except && assigned === keys) return id as CommandId;
  }
  return null;
}

interface KeymapStore {
  keymap: Keymap;
  set: (keymap: Keymap) => void;
}

/** The keymap in use; the settings set it. */
export const useKeymap = create<KeymapStore>((set) => ({
  keymap: DEFAULT_KEYMAP,
  set: (keymap) => set({ keymap }),
}));

/** The command of `keys` among `commands`, as the keymap is now. */
export function commandOf(keys: string | null, scope?: ShortcutScope): CommandId | null {
  if (!keys) return null;
  const { keymap } = useKeymap.getState();
  for (const command of SHORTCUT_COMMANDS) {
    if ((!scope || command.scope === scope) && keymap[command.id] === keys) return command.id;
  }
  return null;
}

/** True if a key press is the shortcut of `id`. */
export function isShortcut(event: KeyboardEvent, id: CommandId): boolean {
  const keys = useKeymap.getState().keymap[id];
  return keys !== "" && eventKeys(event) === keys;
}

/** The label of a command's keys, kept up to date. */
export function useKeysLabel(id: CommandId): string {
  return keysLabel(useKeymap((s) => s.keymap[id]));
}

/** "Name (Ctrl+T)", or the name alone without a shortcut. */
export function withKeys(name: string, label: string): string {
  return label ? `${name} (${label})` : name;
}

/** The labels of the keys of all commands, kept up to date: `keys("tab.close")`. */
export function useKeysLabels(): (id: CommandId) => string {
  const keymap = useKeymap((s) => s.keymap);
  return (id) => keysLabel(keymap[id]);
}
