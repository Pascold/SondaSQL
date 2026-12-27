// SQL files of the query editors, and the editors of every session kept in
// `editors.toml` so they open again on the next connect; with the setting
// for it, also the other tabs, their order and the active one.
import { filesApi, type OpenedFile, type SavedEditor, type SavedLayout, type SavedTab } from "@/lib/files";
import type { ConnId } from "@/lib/worker";

import { showError, useApp } from "./app";
import { connectionOf, useConnections } from "./connections";
import { isModified, useQueries, type EditorFile } from "./query";
import { tabConn, useTabs, type Tab } from "./tabs";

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

/** The tabs of a session's ready connections, in their order. */
function tabsOf(session: string): Tab[] {
  return useTabs.getState().tabs.filter((t) => {
    const conn = tabConn(t);
    return conn !== null && ready.has(conn) && sessionOf(conn) === session;
  });
}

/** A query editor as kept; `null` for an empty one, which is not kept. */
function savedEditor(id: string): SavedEditor | null {
  const tab = useQueries.getState().tabs[id];
  if (!tab || (!tab.file && tab.text.trim() === "")) return null;
  return { database: tab.database, file: tab.file?.path ?? null, modified: isModified(tab), text: tab.text };
}

/** The editors of a session's ready connections, in tab order. */
function editorsOf(session: string): SavedEditor[] {
  return tabsOf(session).flatMap((t) => (t.kind === "query" ? (savedEditor(t.id) ?? []) : []));
}

/** How a tab is kept; `null` for tabs that are not, such as a new table. */
function savedTab(tab: Tab): SavedTab | null {
  switch (tab.kind) {
    case "query":
      return savedEditor(tab.id) ? { kind: "query" } : null;
    case "info":
      return tab.node.kind === "database"
        ? { kind: "database", database: tab.node.database }
        : tab.node.kind === "server"
          ? { kind: "server" }
          : null;
    case "object":
      return {
        kind: "object",
        database: tab.node.database,
        name: tab.node.object.name,
        objectKind: tab.node.object.kind,
        view: tab.view,
      };
    case "processes":
    case "variables":
    case "users":
      return { kind: tab.kind };
    case "search":
      return { kind: "search", database: tab.database };
    case "diagram":
      return { kind: "diagram", database: tab.database };
    default:
      return null;
  }
}

/** The tabs of a session and the active one; `null` when tabs are not
 *  kept, which forgets them. */
function layoutOf(session: string): SavedLayout | null {
  if (!useApp.getState().restoreTabs) return null;
  const active = useTabs.getState().active;
  const layout: SavedLayout = { tabs: [], active: null };
  for (const tab of tabsOf(session)) {
    const saved = savedTab(tab);
    if (!saved) continue;
    if (tab.id === active) layout.active = layout.tabs.length;
    layout.tabs.push(saved);
  }
  return layout;
}

async function persist(sessions: Iterable<string>) {
  for (const session of new Set(sessions)) {
    try {
      await filesApi.saveEditors(session, editorsOf(session));
      await filesApi.saveLayout(session, layoutOf(session));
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
  const stopTabs = useTabs.subscribe((s, before) => (s.tabs !== before.tabs || s.active !== before.active) && schedule());
  // Switched off: the kept tabs are forgotten.
  const stopSetting = useApp.subscribe((s, before) => s.restoreTabs !== before.restoreTabs && schedule());
  return () => {
    stopQueries();
    stopTabs();
    stopSetting();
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
  let layout: SavedLayout | null = null;
  try {
    saved = await filesApi.editors(session);
    if (useApp.getState().restoreTabs) layout = await filesApi.layout(session);
  } catch (error) {
    showError(error);
  }
  if (layout) {
    await restoreLayout(conn, layout, saved);
    return;
  }
  for (const editor of saved) {
    if (!connectionOf(useConnections.getState().list, conn)) return;
    await openEditor(conn, editor, false);
  }
  if (connectionOf(useConnections.getState().list, conn)) ready.add(conn);
}

/** Opens a kept query editor; returns its tab. */
async function openEditor(conn: ConnId, editor: SavedEditor, activate: boolean): Promise<string> {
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
  return useTabs.getState().openQuery(conn, editor.database ?? null, text, { file, savedText, activate });
}

/** Opens the tabs of a session in their kept order, its editors in place
 *  of its query tabs, and shows the tab that was active. */
async function restoreLayout(conn: ConnId, layout: SavedLayout, editors: SavedEditor[]) {
  const before = useTabs.getState().active;
  let active: string | null = null;
  const queue = [...editors];
  const tabs = [...layout.tabs];
  // Editors the layout does not place go at the end.
  for (let extra = editors.length - tabs.filter((t) => t.kind === "query").length; extra > 0; extra--) {
    tabs.push({ kind: "query" });
  }
  for (const [index, saved] of tabs.entries()) {
    if (!connectionOf(useConnections.getState().list, conn)) return;
    const id = await openSaved(conn, saved, queue);
    if (index === layout.active) active = id;
  }
  if (!connectionOf(useConnections.getState().list, conn)) return;
  const shown = active ?? before;
  if (shown && useTabs.getState().tabs.some((t) => t.id === shown)) useTabs.getState().activate(shown);
  ready.add(conn);
}

/** Opens one kept tab; returns its id, `null` if it opened nothing. */
async function openSaved(conn: ConnId, saved: SavedTab, editors: SavedEditor[]): Promise<string | null> {
  const tabs = useTabs.getState();
  switch (saved.kind) {
    case "query": {
      const editor = editors.shift();
      return editor ? openEditor(conn, editor, false) : null;
    }
    case "server":
      tabs.openNode({ kind: "server", conn }, true);
      break;
    case "database":
      tabs.openNode({ kind: "database", conn, database: saved.database }, true);
      break;
    case "object": {
      tabs.openNode(
        { kind: "object", conn, database: saved.database, object: { name: saved.name, kind: saved.objectKind } },
        true,
      );
      const id = useTabs.getState().active;
      if (id) {
        const tab = useTabs.getState().tabs.find((t) => t.id === id);
        if (tab?.kind === "object" && tab.view !== saved.view) useTabs.getState().setView(id, saved.view);
      }
      break;
    }
    case "processes":
      tabs.openProcesses(conn);
      break;
    case "variables":
      tabs.openVariables(conn);
      break;
    case "users":
      tabs.openUsers(conn);
      break;
    case "search":
      tabs.openSearch(conn, saved.database);
      break;
    case "diagram":
      tabs.openDiagram(conn, saved.database);
      break;
  }
  return useTabs.getState().active;
}
