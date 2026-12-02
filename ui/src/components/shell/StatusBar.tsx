import { CircleAlert, Plug, X } from "lucide-react";

import { useI18n } from "@/lib/i18n";

interface Props {
  /** An error to show, already translated. */
  notice: string | null;
  onDismiss: () => void;
  version: string;
  name: string;
}

/** The bar at the bottom: connection, query time and rows come here with
 *  the later steps. */
export function StatusBar({ notice, onDismiss, version, name }: Props) {
  const { t } = useI18n();
  return (
    <footer className="flex h-6 shrink-0 items-center gap-3 border-t bg-sidebar px-2.5 text-xs text-muted-foreground">
      <span className="flex items-center gap-1.5">
        <Plug className="size-3.5" />
        {t("status.not_connected")}
      </span>
      {notice && (
        <span className="selectable flex min-w-0 items-center gap-1.5 text-destructive">
          <CircleAlert className="size-3.5 shrink-0" />
          <span className="truncate" title={notice}>
            {notice}
          </span>
          <button
            type="button"
            onClick={onDismiss}
            title={t("shell.dismiss")}
            className="grid size-4 shrink-0 place-items-center rounded-sm hover:bg-accent"
          >
            <X className="size-3" />
          </button>
        </span>
      )}
      <span className="ml-auto shrink-0 tabular-nums">
        {name} v{version}
      </span>
    </footer>
  );
}
