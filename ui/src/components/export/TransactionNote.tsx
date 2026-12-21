import { TriangleAlert } from "lucide-react";

import { useI18n } from "@/lib/i18n";
import type { ConnId } from "@/lib/worker";
import { transactionOf, useTransactions } from "@/stores/transactions";

/** Says what an open transaction with changes means for an export or an
 *  import (`text`, a text key): they have a connection of their own. */
export function TransactionNote({ conn, text }: { conn: ConnId; text: string }) {
  const { tf } = useI18n();
  const transaction = useTransactions((s) => transactionOf(s.states, conn));
  if (!transaction.open || transaction.changes === 0) return null;
  return (
    <p className="flex items-start gap-1.5 rounded-md bg-warning/10 px-3 py-2 text-xs">
      <TriangleAlert className="mt-px size-3.5 shrink-0 text-warning" />
      {tf(text, { count: transaction.changes })}
    </p>
  );
}
