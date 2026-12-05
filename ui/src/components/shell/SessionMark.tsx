import { Eye } from "lucide-react";

import { useI18n } from "@/lib/i18n";
import { COLOR_CLASSES, type Session } from "@/lib/sessions";
import { cn } from "@/lib/utils";

/** The color of a session and, if it is read-only, an eye: shown next to
 *  its name in the session list, the tree and the status bar. */
export function SessionMark({ session, className }: { session: Session; className?: string }) {
  const { t } = useI18n();
  const color = session.color ? COLOR_CLASSES[session.color] : undefined;
  if (!color && !session.read_only) return null;
  return (
    <span className={cn("flex shrink-0 items-center gap-1", className)}>
      {color && <span className={cn("size-2 rounded-full", color)} />}
      {session.read_only && (
        <span title={t("sessions.read_only")} className="flex items-center">
          <Eye className="size-3 text-muted-foreground" />
        </span>
      )}
    </span>
  );
}
