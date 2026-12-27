// The relation diagram of every open diagram tab. The places of tables the
// user moved are kept for each session and database.
import { create } from "zustand";

import { DIAGRAM_DETAILS, type Diagram, type DiagramDetail, type Point } from "@/lib/diagram";
import { requestId, sendToWorker, type ConnId, type RequestId, type WorkerEvent } from "@/lib/worker";

import { connectionOf, useConnections } from "./connections";

const PREFIX = "sondasql.diagram.";
/** With more columns a diagram opens with those of the keys only. */
const MANY_COLUMNS = 400;

export type Places = Record<string, Point>;

/** What is seen: the point in the top left corner, and the zoom. */
export interface Camera extends Point {
  scale: number;
}

export interface DiagramState {
  conn: ConnId;
  database: string;
  loading: RequestId | null;
  diagram: Diagram | null;
  error: string | null;
  /** `null` until the tables are there. */
  detail: DiagramDetail | null;
  /** The places of the tables, once the user moved one: every detail has
   *  its own, as the tables have other sizes. */
  places: Partial<Record<DiagramDetail, Places>>;
  /** Only this table and those with a relation to it. */
  focus: string | null;
  selected: string | null;
  /** `null` shows everything. */
  camera: Camera | null;
}

interface DiagramStore {
  views: Record<string, DiagramState>;
  /** Creates the view of tab `tab` and reads the tables; shows only the
   *  relations of `focus` if given. */
  open: (tab: string, conn: ConnId, database: string, focus?: string | null) => void;
  reload: (tab: string) => void;
  patch: (tab: string, change: Partial<DiagramState>) => void;
  setDetail: (tab: string, detail: DiagramDetail) => void;
  /** Keeps where the tables are; `null` arranges them again. */
  setPlaces: (tab: string, places: Places | null) => void;
  close: (tab: string) => void;
  handle: (event: WorkerEvent) => void;
}

function keyOf(conn: ConnId, database: string): string | null {
  const session = connectionOf(useConnections.getState().list, conn)?.session.id;
  return session ? `${PREFIX}${session}.${database}` : null;
}

function stored(conn: ConnId, database: string): Pick<DiagramState, "detail" | "places"> {
  const nothing = { detail: null, places: {} };
  const key = keyOf(conn, database);
  if (!key) return nothing;
  try {
    const kept = JSON.parse(localStorage.getItem(key) ?? "null");
    if (!kept || typeof kept !== "object") return nothing;
    const places: DiagramState["places"] = {};
    for (const detail of DIAGRAM_DETAILS) {
      const list = Object.entries((kept.places?.[detail] ?? {}) as Places).filter(
        ([, p]) => Number.isFinite(p?.x) && Number.isFinite(p?.y),
      );
      if (list.length > 0) places[detail] = Object.fromEntries(list);
    }
    return { detail: DIAGRAM_DETAILS.includes(kept.detail) ? kept.detail : null, places };
  } catch {
    return nothing;
  }
}

function keep(view: DiagramState) {
  const key = keyOf(view.conn, view.database);
  if (!key) return;
  try {
    localStorage.setItem(key, JSON.stringify({ detail: view.detail, places: view.places }));
  } catch {
    // Not keeping the places is fine.
  }
}

export const useDiagrams = create<DiagramStore>((set, get) => {
  const patch = (tab: string, change: Partial<DiagramState>) =>
    set((s) => (s.views[tab] ? { views: { ...s.views, [tab]: { ...s.views[tab], ...change } } } : s));

  const load = (tab: string) => {
    const view = get().views[tab];
    if (!view) return;
    const request = requestId();
    patch(tab, { loading: request });
    sendToWorker({ type: "loadDiagram", conn: view.conn, request, database: view.database }).catch((error) =>
      patch(tab, { loading: null, error: String(error) }),
    );
  };

  return {
    views: {},
    patch,

    open(tab, conn, database, focus) {
      if (get().views[tab]) {
        if (focus !== undefined) {
          patch(tab, { focus, selected: null, camera: null });
        }
        return;
      }
      const view: DiagramState = {
        conn,
        database,
        loading: null,
        diagram: null,
        error: null,
        ...stored(conn, database),
        focus: focus ?? null,
        selected: null,
        camera: null,
      };
      set((s) => ({ views: { ...s.views, [tab]: view } }));
      load(tab);
    },

    reload: load,

    setDetail(tab, detail) {
      patch(tab, { detail, camera: null });
      const view = get().views[tab];
      if (view) keep(view);
    },

    setPlaces(tab, places) {
      const view = get().views[tab];
      if (!view?.detail) return;
      const all = { ...view.places };
      if (places) all[view.detail] = places;
      else delete all[view.detail];
      patch(tab, { places: all });
      keep({ ...view, places: all });
    },

    close(tab) {
      if (!get().views[tab]) return;
      set((s) => {
        const views = { ...s.views };
        delete views[tab];
        return { views };
      });
    },

    handle(event) {
      if (event.type !== "diagram") return;
      const entry = Object.entries(get().views).find(([, v]) => v.loading === event.request);
      if (!entry) return;
      const [tab, view] = entry;
      if ("Err" in event.result) {
        patch(tab, { loading: null, error: event.result.Err });
        return;
      }
      const diagram = event.result.Ok;
      const columns = diagram.tables.reduce((sum, t) => sum + t.columns.length, 0);
      const known = (name: string | null) => name !== null && diagram.tables.some((t) => t.name === name);
      patch(tab, {
        loading: null,
        error: null,
        diagram,
        detail: view.detail ?? (columns > MANY_COLUMNS ? "keys" : "all"),
        focus: known(view.focus) ? view.focus : null,
      });
    },
  };
});
