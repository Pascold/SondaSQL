import { Check, Hand, Loader2, Undo2, Zap } from "lucide-react";

import { Button } from "@/components/ui/button";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { useI18n } from "@/lib/i18n";
import { useKeysLabels, withKeys } from "@/lib/keymap";
import { cn } from "@/lib/utils";
import type { ConnId } from "@/lib/worker";
import { transactionOf, useTransactions } from "@/stores/transactions";

function Hint({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <span>{children}</span>
      </TooltipTrigger>
      <TooltipContent className="max-w-80">{label}</TooltipContent>
    </Tooltip>
  );
}

/** Manual commit mode, Commit and Rollback, for the toolbar of a query
 *  tab. The mode is the connection's: every tab of the session shares it. */
export function TransactionButtons({ conn }: { conn: ConnId }) {
  const { t, tf } = useI18n();
  const keys = useKeysLabels();
  const state = useTransactions((s) => transactionOf(s.states, conn));
  const transactions = useTransactions.getState();
  const busy = state.ending !== null;
  return (
    <>
      <Hint label={withKeys(t(state.manual ? "transaction.manual_hint" : "transaction.auto_hint"), keys("transaction.toggle"))}>
        <Button
          size="sm"
          variant="ghost"
          aria-pressed={state.manual}
          aria-label={t("transaction.manual")}
          className={cn("h-7 gap-1.5 px-2", state.manual && "bg-warning/15 text-foreground hover:bg-warning/25")}
          onClick={() => transactions.setManual(conn, !state.manual)}
        >
          {state.manual ? <Hand className="size-3.5 text-warning" /> : <Zap className="size-3.5" />}
          <span className="hidden @min-[1400px]:inline">{t(state.manual ? "transaction.manual" : "transaction.auto")}</span>
        </Button>
      </Hint>
      {(state.manual || state.open || state.autocommitOff) && (
        <>
          <Hint label={withKeys(t("transaction.commit_hint"), keys("transaction.commit"))}>
            <Button
              size="sm"
              variant="ghost"
              className="h-7 gap-1.5 px-2"
              disabled={!state.open || busy}
              onClick={() => transactions.end(conn, true)}
            >
              {busy ? <Loader2 className="size-3.5 animate-spin" /> : <Check className="size-3.5" />}
              <span className="hidden @4xl:inline">
                {state.open && state.changes > 0
                  ? tf("transaction.commit_count", { count: String(state.changes) })
                  : t("transaction.commit")}
              </span>
              {/* Narrow: the number of changes alone. */}
              {state.open && state.changes > 0 && <span className="tabular-nums @4xl:hidden">{state.changes}</span>}
            </Button>
          </Hint>
          <Hint label={withKeys(t("transaction.rollback_hint"), keys("transaction.rollback"))}>
            <Button
              size="sm"
              variant="ghost"
              className="h-7 gap-1.5 px-2"
              disabled={!state.open || busy}
              onClick={() => transactions.end(conn, false)}
            >
              <Undo2 className="size-3.5" />
              <span className="hidden @min-[1400px]:inline">{t("transaction.rollback")}</span>
            </Button>
          </Hint>
        </>
      )}
    </>
  );
}

/** The transaction of the current connection in the status bar: open with
 *  its changes, or manual commit mode waiting for the first change. */
export function TransactionStatus({ conn }: { conn: ConnId }) {
  const { t, tf } = useI18n();
  const state = useTransactions((s) => transactionOf(s.states, conn));
  const transactions = useTransactions.getState();
  if (!state.open && !state.manual) return null;
  if (!state.open) {
    return (
      <span className="flex shrink-0 items-center gap-1" title={t("transaction.manual_hint")}>
        <Hand className="size-3 text-warning" />
        {t("transaction.manual")}
      </span>
    );
  }
  const busy = state.ending !== null;
  return (
    <span className="flex shrink-0 items-center gap-1 rounded-sm bg-warning/15 px-1.5 text-foreground">
      <Hand className="size-3 text-warning" />
      {tf("transaction.open_status", { count: String(state.changes) })}
      <button
        type="button"
        disabled={busy}
        onClick={() => transactions.end(conn, true)}
        title={t("transaction.commit_hint")}
        className="ml-1 flex items-center gap-0.5 rounded-sm px-1 hover:bg-accent disabled:opacity-50"
      >
        <Check className="size-3" />
        {t("transaction.commit")}
      </button>
      <button
        type="button"
        disabled={busy}
        onClick={() => transactions.end(conn, false)}
        title={t("transaction.rollback_hint")}
        className="flex items-center gap-0.5 rounded-sm px-1 hover:bg-accent disabled:opacity-50"
      >
        <Undo2 className="size-3" />
        {t("transaction.rollback")}
      </button>
    </span>
  );
}
