import { CircleAlert, Lock, Plug, PlugZap, X } from "lucide-react";

import { useI18n } from "@/lib/i18n";
import { serverLabel } from "@/lib/worker";
import type { Connection } from "@/stores/connections";

interface Props {
  /** The connection of the selected node or tab. */
  connection: Connection | undefined;
  /** Rows and time of the active tab. */
  detail: string | null;
  /** An error to show, already translated. */
  notice: string | null;
  onDismiss: () => void;
  version: string;
  name: string;
}

/** The bar at the bottom: the connection now, query time and rows with
 *  the later steps. */
export function StatusBar({ connection, detail, notice, onDismiss, version, name }: Props) {
  const { t, tf } = useI18n();
  return (
    <footer className="flex h-6 shrink-0 items-center gap-3 border-t bg-sidebar px-2.5 text-xs text-muted-foreground">
      {connection ? (
        <span className="flex min-w-0 items-center gap-1.5 text-foreground/80">
          <PlugZap className="size-3.5 shrink-0 text-success" />
          <span className="truncate">
            {tf(connection.info.tls ? "status.connected_tls" : "status.connected", {
              session: connection.session.name,
              server: serverLabel(connection.info),
            })}
          </span>
          {connection.info.tls && <Lock className="size-3 shrink-0" />}
        </span>
      ) : (
        <span className="flex items-center gap-1.5">
          <Plug className="size-3.5" />
          {t("status.not_connected")}
        </span>
      )}
      {detail && <span className="shrink-0 tabular-nums">{detail}</span>}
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
