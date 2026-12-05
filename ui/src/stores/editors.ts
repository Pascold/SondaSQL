// SQL files of the query editors, and the editors of every session kept in
// `editors.toml` so they open again on the next connect.
import { filesApi, type OpenedFile, type SavedEditor } from "@/lib/files";
import type { ConnId } from "@/lib/worker";

import { showError, useApp } from "./app";
import { connectionOf, useConnections } from "./connections";
import { isModified, useQueries, type EditorFile } from "./query";
import { useTabs } from "./tabs";

const fileOf = (opened: OpenedFile): EditorFile => ({ path: opened.path, name: opened.name, format: opened.format });

/** The name of a file without its folder. */
const baseName = (path: string) => path.split(/[\\/]/).pop() || path;

/** Reads File > Recent SQL files again. */
export function loadRecentFiles() {
  filesApi.recent().then((recentFiles) => useApp.setState({ recentFiles }), () => {});
}

/** Opens an SQL file, `path` or one chosen in a dialog: in the active
 *  query editor while it is empty, else in a new editor for `conn` running
 *  in `database`. A file already open for the connection is only shown. */
export async function openFile(conn: ConnId, database: string | null, path?: string) {
  let opened: OpenedFile | null;
  try {
    opened = path ? await filesApi.read(path, true) : await filesApi.open();
  } catch (error) {
    showError(error);
    return;
  } finally {
    loadRecentFiles();
  }
  if (!opened) return;
  const tabs = useTabs.getState();
  const queries = useQueries.getState().tabs;
  const same = tabs.tabs.find((t) => t.kind === "query" && t.conn === conn && queries[t.id]?.file?.path === opened.path);
  if (same) {
    tabs.activate(same.id);
    return;
  }
  const active = tabs.tabs.find((t) => t.id === tabs.active);
  const current = active?.kind === "query" && active.conn === conn ? queries[active.id] : undefined;
  if (active && current && !current.file && current.text.trim() === "") {
    useQueries.getState().setFile(active.id, fileOf(opened), opened.text);
  } else {
    tabs.openQuery(conn, database, opened.text, { file: fileOf(opened), savedText: opened.text });
  }
}

/** Saves an editor to its file, or asks where (always with `as`). Returns
 *  false when it was not saved. */
export async function saveFile(id: string, as = false): Promise<boolean> {
  const tab = useQueries.getState().tabs[id];
  if (!tab) return false;
  const number = useTabs.getState().tabs.find((t) => t.id === id && t.kind === "query");
  const name = tab.file?.name ?? `query${number?.kind === "query" && number.number > 1 ? number.number : ""}.sql`;
  const text = tab.text;
  try {
    const saved = await filesApi.save(as ? null : (tab.file?.path ?? null), name, text, tab.file?.format ?? null);
    if (!saved) return false;
    loadRecentFiles();
    // Text typed while saving stays, marked as changed.
    useQueries.getState().setFile(id, { path: saved.path, name: saved.name, format: saved.format }, text, true);
    return true;
  } catch (error) {
    showError(error);
    return false;
  }
}

/** Closes a query tab, or asks first when its file has unsaved changes. */
export function closeQueryTab(id: string): boolean {
  const tab = useQueries.getState().tabs[id];
  if (!isModified(tab)) return false;
  useApp.setState({ closingFile: { id, name: tab.file?.name ?? "" } });
  return true;
}

// ---- Editors kept between runs ----

/** Connections whose editors are kept: restored ones, not being closed. */
const ready = new Set<ConnId>();
let timer: ReturnType<typeof setTimeout> | null = null;

const sessionOf = (conn: ConnId) => connectionOf(useConnections.getState().list, conn)?.session.id;

/** The editors of a session's ready connections, in tab order. */
function editorsOf(session: string): SavedEditor[] {
  const queries = useQueries.getState().tabs;
  return useTabs
    .getState()
    .tabs.filter((t) => t.kind === "query" && ready.has(t.conn) && sessionOf(t.conn) === session)
    .flatMap((t) => {
      const tab = queries[t.id];
      if (!tab) return [];
      return [{ database: tab.database, file: tab.file?.path ?? null, modified: isModified(tab), text: tab.text }];
    });
}

async function persist(sessions: Iterable<string>) {
  for (const session of new Set(sessions)) {
    try {
      await filesApi.saveEditors(session, editorsOf(session));
    } catch (error) {
      showError(error);
    }
  }
}

function readySessions(): string[] {
  return [...ready].flatMap((conn) => sessionOf(conn) ?? []);
}

/** Saves the editors of every connection now. */
export function flushEditors(): Promise<void> {
  if (timer) clearTimeout(timer);
  timer = null;
  return persist(readySessions());
}

/** Saves the editors of a connection about to close; its closing tabs are
 *  then not saved as closed. */
export async function releaseEditors(conn: ConnId) {
  const session = sessionOf(conn);
  if (!ready.has(conn) || !session) return;
  await persist([session]);
  ready.delete(conn);
}

/** Keeps the editors of all ready connections, a moment after a change. */
export function watchEditors(): () => void {
  const schedule = () => {
    if (timer) clearTimeout(timer);
    timer = setTimeout(() => {
      timer = null;
      persist(readySessions());
    }, 800);
  };
  const stopQueries = useQueries.subscribe((s, before) => s.tabs !== before.tabs && schedule());
  const stopTabs = useTabs.subscribe((s, before) => s.tabs !== before.tabs && schedule());
  return () => {
    stopQueries();
    stopTabs();
  };
}

/** Opens the editors a session had the last time, unless another
 *  connection of it shows them already. */
export async function restoreEditors(conn: ConnId) {
  const session = sessionOf(conn);
  if (!session) return;
  if ([...ready].some((other) => sessionOf(other) === session)) {
    ready.add(conn);
    return;
  }
  let saved: SavedEditor[] = [];
  try {
    saved = await filesApi.editors(session);
  } catch (error) {
    showError(error);
  }
  for (const editor of saved) {
    if (!connectionOf(useConnections.getState().list, conn)) return;
    let text = editor.text;
    let file: EditorFile | null = null;
    let savedText: string | null = null;
    if (editor.file) {
      try {
        const opened = await filesApi.read(editor.file, false);
        file = fileOf(opened);
        savedText = opened.text;
        if (!editor.modified) text = opened.text;
      } catch {
        // Moved or deleted: the kept text stays, as not saved.
        file = { path: editor.file, name: baseName(editor.file), format: null };
      }
    }
    useTabs.getState().openQuery(conn, editor.database ?? null, text, { file, savedText, activate: false });
  }
  if (connectionOf(useConnections.getState().list, conn)) ready.add(conn);
}
