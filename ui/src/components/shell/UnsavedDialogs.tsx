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
import { isDirty, useDesigner } from "@/stores/designer";
import { isObjectDirty, useObjectEditor } from "@/stores/objectEditor";
import { closeQueryTab, flushEditors, releaseEditors, saveFile } from "@/stores/editors";
import { tabConn, useTabs } from "@/stores/tabs";

/** Tables whose unsaved changes would be lost by closing the tabs `ids`:
 *  in their Data tabs or in the results of their query tabs. */
function tablesWithEdits(ids: string[]): { table: string; result: boolean }[] {
  return Object.entries(useData.getState().views)
    .filter(([id, view]) => (ids.includes(id) || (view.owner !== null && ids.includes(view.owner))) && view.edits.changes > 0)
    .map(([, view]) => ({ table: view.table, result: view.owner !== null }));
}

/** Tables, views, routines and triggers with unsaved changes in their
 *  designer or editor in the tabs `ids`. */
function designsWithChanges(ids: string[]): string[] {
  const { views } = useDesigner.getState();
  const objects = useObjectEditor.getState().views;
  return ids.flatMap((id) => {
    if (isDirty(views[id])) return [views[id].draft?.name || views[id].table || ""];
    if (isObjectDirty(objects[id])) return [objects[id].draft?.name || objects[id].name || ""];
    return [];
  });
}

/** Closes a tab, or asks first when it has unsaved changes. */
export function closeTab(id: string) {
  // The changes of its results first; then a query tab asks about its file.
  const edited = tablesWithEdits([id]);
  if (edited.length > 0) {
    useApp.setState({ leaving: { kind: "tab", id, ...edited[0] } });
    return;
  }
  if (closeQueryTab(id)) return;
  const designs = designsWithChanges([id]);
  if (designs.length > 0) {
    useApp.setState({ leaving: { kind: "tab", id, table: designs[0], design: true } });
    return;
  }
  useTabs.getState().close(id);
}

/** Closes a connection with its tabs, or asks first when one of them has
 *  unsaved changes. */
export function disconnect(conn: number) {
  const ids = useTabs
    .getState()
    .tabs.filter((tab) => tabConn(tab) === conn)
    .map((tab) => tab.id);
  const tables = tablesWithEdits(ids);
  const designs = designsWithChanges(ids);
  if (tables.length > 0) {
    useApp.setState({ leaving: { kind: "disconnect", conn, ...tables[0] } });
  } else if (designs.length > 0) {
    useApp.setState({ leaving: { kind: "disconnect", conn, table: designs[0], design: true } });
  } else {
    doDisconnect(conn);
  }
}

/** The editors are kept first, with their unsaved changes, so they open
 *  again on the next connect. */
async function doDisconnect(conn: number) {
  await releaseEditors(conn);
  useTabs.getState().closeConnection(conn);
  useConnections.getState().disconnect(conn);
}

/** Set once the user chose to quit without saving. */
let quitConfirmed = false;

/** Asks before closing the window while a Data tab has unsaved changes,
 *  and keeps the query editors. */
export function guardWindowClose() {
  return getCurrentWindow().onCloseRequested(async (event) => {
    const anyEdits = Object.values(useData.getState().views).some((v) => v.edits.changes > 0);
    if (anyEdits && !quitConfirmed) {
      event.preventDefault();
      useApp.setState({ quitAsked: true });
      return;
    }
    await flushEditors();
  });
}

/** The questions about unsaved changes in the Data tab. */
export function UnsavedDialogs() {
  const { t, tf } = useI18n();
  const leaving = useApp((s) => s.leaving);
  const quitAsked = useApp((s) => s.quitAsked);
  const closingFile = useApp((s) => s.closingFile);
  const keepFile = () => useApp.setState({ closingFile: null });
  const stay = () => useApp.setState({ leaving: null });
  return (
    <>
      <AlertDialog open={leaving !== null} onOpenChange={(open) => !open && stay()}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{tf("edit.unsaved_title", { table: leaving?.table ?? "" })}</AlertDialogTitle>
            <AlertDialogDescription>
              {t(leaving?.design ? "design.unsaved_text" : leaving?.result ? "edit.unsaved_result_text" : "edit.unsaved_text")}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t("edit.stay")}</AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              onClick={() => {
                if (leaving?.kind === "tab" && !closeQueryTab(leaving.id)) useTabs.getState().close(leaving.id);
                else if (leaving?.kind === "disconnect") doDisconnect(leaving.conn);
                stay();
              }}
            >
              {t("edit.discard_and_leave")}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>

      <AlertDialog open={closingFile !== null} onOpenChange={(open) => !open && keepFile()}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{tf("file.unsaved_title", { file: closingFile?.name ?? "" })}</AlertDialogTitle>
            <AlertDialogDescription>{t("file.unsaved_text")}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              onClick={() => {
                if (closingFile) useTabs.getState().close(closingFile.id);
                keepFile();
              }}
            >
              {t("file.discard")}
            </AlertDialogAction>
            <AlertDialogAction
              onClick={() => {
                const id = closingFile?.id;
                keepFile();
                if (id) saveFile(id).then((saved) => saved && useTabs.getState().close(id));
              }}
            >
              {t("file.save")}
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
