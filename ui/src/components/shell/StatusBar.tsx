import { openUrl } from "@tauri-apps/plugin-opener";
import { ArrowUpCircle, CircleAlert, CircleCheck, Lock, Plug, PlugZap, X } from "lucide-react";

import type { Release } from "@/lib/api";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { serverLabel } from "@/lib/worker";
import type { Connection } from "@/stores/connections";

import { SessionMark } from "./SessionMark";
import { TransactionStatus } from "./TransactionControls";

interface Props {
  /** The connection of the selected node or tab. */
  connection: Connection | undefined;
  /** Rows and time of the active tab. */
  detail: string | null;
  /** A message to show, already translated. */
  notice: string | null;
  /** The message says something was done; otherwise it is a problem. */
  noticeOk: boolean;
  onDismiss: () => void;
  /** A newer release to offer, or `null`. */
  release: Release | null;
  version: string;
  name: string;
}

/** The bar at the bottom: the connection now, query time and rows with
 *  the later steps. */
export function StatusBar({ connection, detail, notice, noticeOk, onDismiss, release, version, name }: Props) {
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
          <SessionMark session={connection.session} />
          {connection.session.read_only && <span className="shrink-0 text-muted-foreground">{t("status.read_only")}</span>}
          <TransactionStatus conn={connection.id} />
        </span>
      ) : (
        <span className="flex items-center gap-1.5">
          <Plug className="size-3.5" />
          {t("status.not_connected")}
        </span>
      )}
      {detail && <span className="shrink-0 tabular-nums">{detail}</span>}
      {notice && (
        <span
          className={cn(
            "selectable flex min-w-0 items-center gap-1.5",
            noticeOk ? "text-foreground/80" : "text-destructive",
          )}
        >
          {noticeOk ? (
            <CircleCheck className="size-3.5 shrink-0 text-success" />
          ) : (
            <CircleAlert className="size-3.5 shrink-0" />
          )}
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
      {release && (
        <button
          type="button"
          onClick={() => openUrl(release.url).catch(() => {})}
          title={tf("status.update_hint", { latest: release.tag, current: `v${version}` })}
          className="ml-auto flex shrink-0 items-center gap-1 rounded-sm px-1 text-primary hover:bg-accent"
        >
          <ArrowUpCircle className="size-3.5" />
          {tf("status.update", { latest: release.tag })}
        </button>
      )}
      <span className={release ? "shrink-0 tabular-nums" : "ml-auto shrink-0 tabular-nums"}>
        {name} v{version}
      </span>
    </footer>
  );
}
