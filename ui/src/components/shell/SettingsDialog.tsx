import { Keyboard, SlidersHorizontal } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import type { Language, Settings, Theme } from "@/lib/api";
import { LANGUAGE_NAMES, useI18n } from "@/lib/i18n";
import { keymapChanges, keymapOf } from "@/lib/keymap";
import { cn } from "@/lib/utils";
import type { SettingsPage } from "@/stores/app";

import { ShortcutsPage } from "./ShortcutsPage";

interface Props {
  /** The page shown; `null` when the window is closed. */
  page: SettingsPage | null;
  onPage: (page: SettingsPage | null) => void;
  settings: Settings;
  dataFolder: string | null;
  /** Saves at once, like every other change of a setting. */
  onChange: (settings: Settings) => void;
}

export function SettingsDialog({ page, onPage, settings, dataFolder, onChange }: Props) {
  const { t, tf } = useI18n();
  const open = page !== null;
  // Esc ends the wait for the keys of a shortcut, not the window.
  const recording = useRef(false);
  const [min, max] = settings.pageSizes;
  // The page size is typed freely and stored once it is a valid number.
  const [pageSize, setPageSize] = useState(String(settings.pageSize));
  useEffect(() => setPageSize(String(settings.pageSize)), [settings.pageSize, open]);

  const storePageSize = () => {
    const value = Number.parseInt(pageSize, 10);
    if (Number.isFinite(value)) {
      const clamped = Math.min(max, Math.max(min, value));
      setPageSize(String(clamped));
      if (clamped !== settings.pageSize) onChange({ ...settings, pageSize: clamped });
    } else {
      setPageSize(String(settings.pageSize));
    }
  };

  return (
    <Dialog open={open} onOpenChange={(open) => !open && onPage(null)}>
      <DialogContent
        className={page === "shortcuts" ? "sm:max-w-2xl" : "sm:max-w-md"}
        onEscapeKeyDown={(e) => recording.current && e.preventDefault()}
      >
        <DialogHeader>
          <DialogTitle>{t("settings.title")}</DialogTitle>
          <DialogDescription className="selectable">
            {dataFolder ? tf("settings.saved_in", { path: dataFolder }) : t("settings.no_folder")}
          </DialogDescription>
        </DialogHeader>
        <div className="-mt-1 flex gap-1 border-b" role="tablist">
          {(["general", "shortcuts"] as const).map((id) => (
            <button
              key={id}
              type="button"
              role="tab"
              aria-selected={page === id}
              onClick={() => onPage(id)}
              className={cn(
                "-mb-px flex items-center gap-1.5 border-b-2 px-2.5 pb-2 text-sm whitespace-nowrap",
                page === id ? "border-primary text-foreground" : "border-transparent text-muted-foreground hover:text-foreground",
              )}
            >
              {id === "general" ? <SlidersHorizontal className="size-3.5" /> : <Keyboard className="size-3.5" />}
              {t(id === "general" ? "shortcuts.tab_general" : "shortcuts.tab_shortcuts")}
            </button>
          ))}
        </div>
        {page === "shortcuts" ? (
          <ShortcutsPage
            keymap={keymapOf(settings.shortcuts)}
            onChange={(keymap) => onChange({ ...settings, shortcuts: keymapChanges(keymap) })}
            onRecording={(on) => (recording.current = on)}
          />
        ) : (
          <div className="grid grid-cols-[9rem_1fr] items-center gap-x-4 gap-y-3">
            <Label htmlFor="settings-language">{t("settings.language")}</Label>
            <Select
              value={settings.language ?? "system"}
              onValueChange={(v) => onChange({ ...settings, language: v === "system" ? null : (v as Language) })}
            >
              <SelectTrigger id="settings-language" className="w-full">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="system">{t("language.system")}</SelectItem>
                <SelectItem value="en">{LANGUAGE_NAMES.en}</SelectItem>
                <SelectItem value="pl">{LANGUAGE_NAMES.pl}</SelectItem>
              </SelectContent>
            </Select>

            <Label htmlFor="settings-theme">{t("settings.theme")}</Label>
            <Select value={settings.theme} onValueChange={(v) => onChange({ ...settings, theme: v as Theme })}>
              <SelectTrigger id="settings-theme" className="w-full">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="system">{t("theme.system")}</SelectItem>
                <SelectItem value="dark">{t("theme.dark")}</SelectItem>
                <SelectItem value="light">{t("theme.light")}</SelectItem>
              </SelectContent>
            </Select>

            <Label htmlFor="settings-page-size">{t("settings.page_size")}</Label>
            <Input
              id="settings-page-size"
              type="number"
              min={min}
              max={max}
              value={pageSize}
              onChange={(e) => setPageSize(e.target.value)}
              onBlur={storePageSize}
              onKeyDown={(e) => e.key === "Enter" && storePageSize()}
            />
            <span />
            <p className="-mt-1 text-xs text-muted-foreground">{t("settings.page_size_hint")}</p>

            <Label htmlFor="settings-check-updates">{t("settings.check_updates")}</Label>
            <Switch
              id="settings-check-updates"
              checked={settings.checkUpdates}
              onCheckedChange={(checkUpdates) => onChange({ ...settings, checkUpdates })}
            />
            <span />
            <p className="-mt-1 text-xs text-muted-foreground">{t("settings.check_updates_hint")}</p>

            <Label htmlFor="settings-restore-tabs">{t("settings.restore_tabs")}</Label>
            <Switch
              id="settings-restore-tabs"
              checked={settings.restoreTabs}
              onCheckedChange={(restoreTabs) => onChange({ ...settings, restoreTabs })}
            />
            <span />
            <p className="-mt-1 text-xs text-muted-foreground">{t("settings.restore_tabs_hint")}</p>
          </div>
        )}
      </DialogContent>
    </Dialog>
  );
}
