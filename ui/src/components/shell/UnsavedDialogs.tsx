import { getCurrentWindow } from "@tauri-apps/api/window";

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
import { useApp } from "@/stores/app";
import { useConnections } from "@/stores/connections";
import { useData } from "@/stores/data";
import { useTabs } from "@/stores/tabs";

/** Tabs whose unsaved changes would be lost by closing `ids`. */
function tablesWithEdits(ids: string[]): string[] {
  const { views } = useData.getState();
  return ids.filter((id) => (views[id]?.edits.changes ?? 0) > 0).map((id) => views[id].table);
}

/** Closes a tab, or asks first when it has unsaved changes. */
export function closeTab(id: string) {
  const tables = tablesWithEdits([id]);
  if (tables.length > 0) useApp.setState({ leaving: { kind: "tab", id, table: tables[0] } });
  else useTabs.getState().close(id);
}

/** Closes a connection with its tabs, or asks first when one of them has
 *  unsaved changes. */
export function disconnect(conn: number) {
  const ids = useTabs
    .getState()
    .tabs.filter((tab) => (tab.kind === "query" ? tab.conn : tab.kind === "welcome" ? null : tab.node.conn) === conn)
    .map((tab) => tab.id);
  const tables = tablesWithEdits(ids);
  if (tables.length > 0) {
    useApp.setState({ leaving: { kind: "disconnect", conn, table: tables[0] } });
  } else {
    doDisconnect(conn);
  }
}

function doDisconnect(conn: number) {
  useTabs.getState().closeConnection(conn);
  useConnections.getState().disconnect(conn);
}

/** Set once the user chose to quit without saving. */
let quitConfirmed = false;

/** Asks before closing the window while a Data tab has unsaved changes. */
export function guardWindowClose() {
  return getCurrentWindow().onCloseRequested((event) => {
    const anyEdits = Object.values(useData.getState().views).some((v) => v.edits.changes > 0);
    if (anyEdits && !quitConfirmed) {
      event.preventDefault();
      useApp.setState({ quitAsked: true });
    }
  });
}

/** The questions about unsaved changes in the Data tab. */
export function UnsavedDialogs() {
  const { t, tf } = useI18n();
  const leaving = useApp((s) => s.leaving);
  const quitAsked = useApp((s) => s.quitAsked);
  const stay = () => useApp.setState({ leaving: null });
  return (
    <>
      <AlertDialog open={leaving !== null} onOpenChange={(open) => !open && stay()}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{tf("edit.unsaved_title", { table: leaving?.table ?? "" })}</AlertDialogTitle>
            <AlertDialogDescription>{t("edit.unsaved_text")}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t("edit.stay")}</AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              onClick={() => {
                if (leaving?.kind === "tab") useTabs.getState().close(leaving.id);
                else if (leaving?.kind === "disconnect") doDisconnect(leaving.conn);
                stay();
              }}
            >
              {t("edit.discard_and_leave")}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>

      <AlertDialog open={quitAsked} onOpenChange={(open) => !open && useApp.setState({ quitAsked: false })}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t("quit.title")}</AlertDialogTitle>
            <AlertDialogDescription>{t("quit.text")}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              onClick={() => {
                quitConfirmed = true;
                getCurrentWindow().close().catch(() => {});
              }}
            >
              {t("quit.discard")}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  );
}
