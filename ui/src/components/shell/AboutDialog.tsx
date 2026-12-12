import { openUrl } from "@tauri-apps/plugin-opener";
import { useState } from "react";

import attributions from "../../../../ATTRIBUTIONS.md?raw";
import logo from "../../../../assets/icon/sondasql.svg";
import { Markdown } from "@/components/shell/Markdown";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import type { AppInfo } from "@/lib/api";
import { useI18n } from "@/lib/i18n";

interface Props {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  app: AppInfo;
}

export function AboutDialog({ open, onOpenChange, app }: Props) {
  const { t, tf } = useI18n();
  const [licenses, setLicenses] = useState(false);
  return (
    <>
      <Dialog open={open} onOpenChange={onOpenChange}>
        <DialogContent className="sm:max-w-sm" showCloseButton={false}>
          <div className="flex flex-col items-center gap-1.5 pt-2 text-center">
            <img src={logo} alt="" className="mb-2 size-16" draggable={false} />
            <DialogTitle className="text-xl">{app.name}</DialogTitle>
            <p className="text-muted-foreground tabular-nums">{tf("about.version", { version: app.version })}</p>
            <DialogDescription className="mt-2">{t("welcome.tagline")}</DialogDescription>
            <p>{tf("about.by", { author: app.author })}</p>
            <button
              type="button"
              className="text-primary hover:underline"
              onClick={() => openUrl(app.repositoryUrl).catch(() => {})}
            >
              {app.repositoryUrl}
            </button>
            <p className="text-xs text-muted-foreground">{t("about.license")}</p>
            <p className="text-xs text-muted-foreground">{t("about.logos")}</p>
            <div className="mt-4 flex gap-2">
              <Button variant="outline" onClick={() => setLicenses(true)}>
                {t("about.third_party")}
              </Button>
              <Button variant="secondary" onClick={() => onOpenChange(false)}>
                {t("common.close")}
              </Button>
            </div>
          </div>
        </DialogContent>
      </Dialog>
      {/* The notices of what the app bundles, so a copy of the binary
          carries them too. */}
      <Dialog open={licenses} onOpenChange={setLicenses}>
        <DialogContent className="sm:max-w-2xl">
          <DialogTitle>{t("about.third_party")}</DialogTitle>
          <DialogDescription>{t("about.third_party_hint")}</DialogDescription>
          <div className="max-h-[60vh] overflow-auto rounded-md border p-4">
            <Markdown source={attributions} />
          </div>
          <div className="flex justify-end">
            <Button variant="secondary" onClick={() => setLicenses(false)}>
              {t("common.close")}
            </Button>
          </div>
        </DialogContent>
      </Dialog>
    </>
  );
}
