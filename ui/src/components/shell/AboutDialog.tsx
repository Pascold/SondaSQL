import { openUrl } from "@tauri-apps/plugin-opener";

import logo from "../../../../assets/icon/sondasql.svg";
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
  return (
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
          <Button className="mt-4" variant="secondary" onClick={() => onOpenChange(false)}>
            {t("common.close")}
          </Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}
