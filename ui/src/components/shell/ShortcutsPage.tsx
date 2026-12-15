import { RotateCcw, Search } from "lucide-react";
import { useMemo, useState } from "react";

import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { useI18n } from "@/lib/i18n";
import {
  type CommandId,
  commandLabelKey,
  commandWithKeys,
  DEFAULT_KEYMAP,
  eventKeys,
  type Keymap,
  keysLabel,
  SHORTCUT_COMMANDS,
  type ShortcutScope,
  standsAlone,
} from "@/lib/keymap";
import { cn } from "@/lib/utils";

interface Props {
  keymap: Keymap;
  onChange: (keymap: Keymap) => void;
  /** True while a shortcut waits for its keys: Esc then stops it, not the
   *  window. */
  onRecording: (recording: boolean) => void;
}

const GROUPS: { scope: ShortcutScope; label: string }[] = [
  { scope: "window", label: "shortcuts.group_window" },
  { scope: "query", label: "shortcuts.group_query" },
  { scope: "grid", label: "shortcuts.group_grid" },
];

/** Keys that text fields and the tabs keep. */
const RESERVED = new Set([
  ...[1, 2, 3, 4, 5, 6, 7, 8, 9].map((n) => `mod+${n}`),
  "mod+a",
  "mod+x",
  "mod+v",
  "mod+z",
  "mod+y",
  "mod+shift+z",
  "mod+space",
  "tab",
  "shift+tab",
  "enter",
  "backspace",
  "delete",
]);

/** What a message under the list says, with its placeholders. */
type Message = { key: string; args: Record<string, string>; error: boolean } | null;

/** The keyboard shortcuts of the settings window: every command, its keys
 *  and a way to change them. */
export function ShortcutsPage({ keymap, onChange, onRecording }: Props) {
  const { t, tf } = useI18n();
  const [recording, setRecording] = useState<CommandId | null>(null);
  const [search, setSearch] = useState("");
  const [message, setMessage] = useState<Message>(null);

  const record = (id: CommandId | null) => {
    setRecording(id);
    onRecording(id !== null);
  };

  const assign = (id: CommandId, keys: string) => {
    const next = { ...keymap, [id]: keys };
    const other = commandWithKeys(keymap, keys, id);
    if (other) {
      next[other] = "";
      setMessage({ key: "shortcuts.taken", args: { keys: keysLabel(keys), command: t(commandLabelKey(other)) }, error: false });
    } else {
      setMessage(null);
    }
    onChange(next);
  };

  const onKey = (id: CommandId, event: React.KeyboardEvent) => {
    if (recording !== id) return;
    event.preventDefault();
    event.stopPropagation();
    const keys = eventKeys(event.nativeEvent);
    if (!keys) return;
    if (keys === "escape") {
      record(null);
      return;
    }
    if (keys === "backspace" || keys === "delete") {
      record(null);
      setMessage(null);
      onChange({ ...keymap, [id]: "" });
      return;
    }
    const label = keysLabel(keys);
    if (RESERVED.has(keys) || (keys === "mod+c" && id !== "grid.copy")) {
      setMessage({ key: "shortcuts.reserved", args: { keys: label }, error: true });
      return;
    }
    const plain = !keys.startsWith("mod+") && !keys.startsWith("alt+") && !keys.includes("+alt+");
    if (plain && !standsAlone(keys) && keys !== DEFAULT_KEYMAP[id]) {
      setMessage({ key: "shortcuts.needs_modifier", args: { keys: label }, error: true });
      return;
    }
    record(null);
    assign(id, keys);
  };

  const needle = search.trim().toLowerCase();
  const shown = useMemo(
    () =>
      SHORTCUT_COMMANDS.filter(
        (command) =>
          !needle ||
          t(commandLabelKey(command.id)).toLowerCase().includes(needle) ||
          keysLabel(keymap[command.id]).toLowerCase().includes(needle),
      ),
    [needle, keymap, t],
  );
  const changed = SHORTCUT_COMMANDS.some((command) => keymap[command.id] !== command.keys);

  return (
    <div className="flex min-h-0 flex-col gap-3">
      <p className="text-xs text-muted-foreground">{t("shortcuts.text")}</p>
      <div className="flex items-center gap-2">
        <div className="relative flex-1">
          <Search className="pointer-events-none absolute top-1/2 left-2 size-3.5 -translate-y-1/2 text-muted-foreground" />
          <Input
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            placeholder={t("shortcuts.search")}
            aria-label={t("shortcuts.search")}
            className="h-8 pl-7"
          />
        </div>
        <Button
          size="sm"
          variant="outline"
          className="h-8 gap-1.5"
          disabled={!changed}
          onClick={() => {
            setMessage(null);
            onChange({ ...DEFAULT_KEYMAP });
          }}
        >
          <RotateCcw className="size-3.5" />
          {t("shortcuts.reset_all")}
        </Button>
      </div>
      {message && (
        <p role="status" className={cn("text-xs", message.error ? "text-destructive" : "text-muted-foreground")}>
          {tf(message.key, message.args)}
        </p>
      )}
      <div className="max-h-[52vh] min-h-0 overflow-y-auto pr-1">
        {GROUPS.map(({ scope, label }) => {
          const commands = shown.filter((command) => command.scope === scope);
          if (commands.length === 0) return null;
          return (
            <section key={scope} className="mb-3">
              <h3 className="mb-1 text-xs font-medium text-muted-foreground">{t(label)}</h3>
              {commands.map((command) => {
                const keys = keymap[command.id];
                const isChanged = keys !== command.keys;
                const waiting = recording === command.id;
                return (
                  <div key={command.id} className="flex h-8 items-center gap-2 rounded-sm px-1 text-sm hover:bg-accent/40">
                    <span className="min-w-0 flex-1 truncate">{t(commandLabelKey(command.id))}</span>
                    {isChanged && <span className="text-[11px] text-primary">{t("shortcuts.changed")}</span>}
                    <button
                      type="button"
                      data-command={command.id}
                      aria-label={`${t(commandLabelKey(command.id))}: ${keys ? keysLabel(keys) : t("shortcuts.none")}`}
                      onClick={() => {
                        setMessage(null);
                        record(waiting ? null : command.id);
                      }}
                      onKeyDown={(e) => onKey(command.id, e)}
                      onBlur={() => waiting && record(null)}
                      className={cn(
                        "h-6 min-w-28 rounded border px-2 font-mono text-[11px]",
                        waiting
                          ? "border-primary bg-primary/10 text-foreground"
                          : keys
                            ? "bg-muted text-foreground/80 hover:border-foreground/40"
                            : "border-dashed text-muted-foreground hover:border-foreground/40",
                      )}
                    >
                      {waiting ? t("shortcuts.press") : keys ? keysLabel(keys) : t("shortcuts.none")}
                    </button>
                    <button
                      type="button"
                      title={`${t("shortcuts.reset")}: ${keysLabel(command.keys)}`}
                      aria-label={`${t("shortcuts.reset")}: ${keysLabel(command.keys)}`}
                      disabled={!isChanged}
                      onClick={() => {
                        setMessage(null);
                        assign(command.id, command.keys);
                      }}
                      className="grid size-6 place-items-center rounded-sm text-muted-foreground hover:bg-accent hover:text-foreground disabled:invisible"
                    >
                      <RotateCcw className="size-3.5" />
                    </button>
                  </div>
                );
              })}
            </section>
          );
        })}
        {!needle && (
          <section>
            <h3 className="mb-1 text-xs font-medium text-muted-foreground">{t("shortcuts.fixed")}</h3>
            {[
              [t("shortcuts.fixed_tabs"), `${keysLabel("mod+1")} … ${keysLabel("mod+8")}, ${keysLabel("mod+9")}`],
              [t("shortcuts.fixed_completion"), "Ctrl+Space, Tab"],
              [t("shortcuts.fixed_editor_find"), `${keysLabel("mod+f")}, F3`],
              [t("shortcuts.fixed_text"), ["mod+c", "mod+x", "mod+v", "mod+z"].map(keysLabel).join(", ")],
            ].map(([name, keys]) => (
              <div key={name} className="flex h-8 items-center gap-2 px-1 text-sm text-muted-foreground">
                <span className="min-w-0 flex-1 truncate">{name}</span>
                <span className="font-mono text-[11px]">{keys}</span>
                <span className="size-6" />
              </div>
            ))}
          </section>
        )}
      </div>
    </div>
  );
}
