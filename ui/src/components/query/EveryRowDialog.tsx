import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { useI18n } from "@/lib/i18n";
import { useQueries } from "@/stores/query";

/** Asks before an `UPDATE` or `DELETE` without `WHERE` runs. */
export function EveryRowDialog() {
  const { t, tf } = useI18n();
  const waiting = useQueries((s) => s.everyRow);
  const close = () => useQueries.setState({ everyRow: null });
  return (
    <AlertDialog open={waiting !== null} onOpenChange={(open) => !open && close()}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{t("query.every_row_title")}</AlertDialogTitle>
          <AlertDialogDescription className="break-words">
            {tf("query.every_row_text", { tables: waiting?.tables.join(", ") ?? "" })}
          </AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
          <AlertDialogAction
            variant="destructive"
            onClick={() => {
              const run = waiting?.run;
              close();
              run?.();
            }}
          >
            {t("query.every_row_run")}
          </AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
