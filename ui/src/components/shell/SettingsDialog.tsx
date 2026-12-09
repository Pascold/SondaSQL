import { useEffect, useState } from "react";

import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import type { Language, Settings, Theme } from "@/lib/api";
import { LANGUAGE_NAMES, useI18n } from "@/lib/i18n";

interface Props {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  settings: Settings;
  dataFolder: string | null;
  /** Saves at once, like every other change of a setting. */
  onChange: (settings: Settings) => void;
}

export function SettingsDialog({ open, onOpenChange, settings, dataFolder, onChange }: Props) {
  const { t, tf } = useI18n();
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
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>{t("settings.title")}</DialogTitle>
          <DialogDescription className="selectable">
            {dataFolder ? tf("settings.saved_in", { path: dataFolder }) : t("settings.no_folder")}
          </DialogDescription>
        </DialogHeader>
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
      </DialogContent>
    </Dialog>
  );
}
