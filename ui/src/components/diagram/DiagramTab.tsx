import { CircleX, Download, Loader2, Maximize, Minus, Network, Plus, RefreshCw, Search, Table2, TableProperties, Waypoints, X } from "lucide-react";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type PointerEvent } from "react";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";

import { Button } from "@/components/ui/button";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuTrigger,
} from "@/components/ui/context-menu";
import { Input } from "@/components/ui/input";
import {
  boundsOf,
  colorsOf,
  DIAGRAM_DETAILS,
  diagramApi,
  fontFamily,
  plainColors,
  pngOf,
  sceneOf,
  tableOf,
  type Box,
  type Colors,
  type Point,
} from "@/lib/diagram";
import { useI18n } from "@/lib/i18n";
import { isMac } from "@/lib/platform";
import { cn } from "@/lib/utils";
import { showError, useApp } from "@/stores/app";
import { useDiagrams, type Camera } from "@/stores/diagram";
import { useTabs } from "@/stores/tabs";

import { DiagramDrawing } from "./DiagramDrawing";

type Placed = Box & Point;

const MARGIN = 32;
/** Kept free for the counts and the zoom buttons, in pixels. */
const FOOT = 32;
const MIN_SCALE = 0.05;
const MAX_SCALE = 3;
/** How far the pointer goes before a press is a drag, in pixels. */
const DRAG_FROM = 4;

const clampScale = (scale: number) => Math.min(MAX_SCALE, Math.max(MIN_SCALE, scale));

/** The colors of the theme in use, also when it changes. */
function useColors(): Colors {
  const isDark = () => document.documentElement.classList.contains("dark");
  const [dark, setDark] = useState(isDark);
  useEffect(() => {
    const observer = new MutationObserver(() => setDark(isDark()));
    observer.observe(document.documentElement, { attributeFilter: ["class"] });
    return () => observer.disconnect();
  }, []);
  return useMemo(() => colorsOf(dark), [dark]);
}

/** The tables of a database and the foreign keys between them. */
export function DiagramTab({ tab, conn, database }: { tab: string; conn: number; database: string }) {
  const { t, tf } = useI18n();
  const view = useDiagrams((s) => s.views[tab]);
  useEffect(() => useDiagrams.getState().open(tab, conn, database), [tab, conn, database]);
  const patch = useCallback((change: Parameters<ReturnType<typeof useDiagrams.getState>["patch"]>[1]) => useDiagrams.getState().patch(tab, change), [tab]);

  const colors = useColors();
  const diagram = view?.diagram ?? null;
  const detail = view?.detail ?? null;
  const focus = view?.focus ?? null;
  const scene = useMemo(
    () => (diagram && detail ? sceneOf(diagram, database, detail, focus) : null),
    [diagram, detail, database, focus],
  );

  // The places the core finds; the last answer counts.
  const [found, setFound] = useState<{ scene: typeof scene; points: Point[] } | null>(null);
  useEffect(() => {
    if (!scene) return;
    let current = true;
    const index = new Map(scene.boxes.map((box, k) => [box.id, k]));
    diagramApi
      .layout(
        scene.boxes.map(({ width, height }) => ({ width, height })),
        scene.links.map((link) => [index.get(link.from) ?? 0, index.get(link.to) ?? 0]),
      )
      .then((points) => current && setFound({ scene, points }), showError);
    return () => {
      current = false;
    };
  }, [scene]);

  const kept = focus === null && detail ? view?.places[detail] : undefined;
  const placed = useMemo(() => {
    if (!scene || found?.scene !== scene) return null;
    if (!kept) return scene.boxes.map((box, k): Placed => ({ ...box, ...found.points[k] }));
    // Tables that are new since the user moved some go below the others.
    const old = scene.boxes.filter((box) => kept[box.id]).map((box) => ({ ...box, ...kept[box.id] }));
    const fresh = scene.boxes.flatMap((box, k) => (kept[box.id] ? [] : [{ ...box, ...found.points[k] }]));
    const top = old.length > 0 ? boundsOf(old).y + boundsOf(old).height + 64 - boundsOf(fresh).y : 0;
    const places = new Map([...old, ...fresh.map((box) => ({ ...box, y: box.y + top }))].map((box) => [box.id, box]));
    return scene.boxes.map((box) => places.get(box.id)!);
  }, [scene, found, kept]);

  const [drag, setDrag] = useState<{ id: string; x: number; y: number } | null>(null);
  const boxes = useMemo(
    () => (drag && placed ? placed.map((box) => (box.id === drag.id ? { ...box, x: drag.x, y: drag.y } : box)) : placed),
    [placed, drag],
  );

  // The size of the drawing area.
  const area = useRef<SVGSVGElement>(null);
  const [size, setSize] = useState<{ width: number; height: number } | null>(null);
  const ready = boxes !== null && boxes.length > 0;
  useLayoutEffect(() => {
    const svg = area.current;
    if (!svg) return;
    const update = () => setSize({ width: svg.clientWidth, height: svg.clientHeight });
    update();
    const observer = new ResizeObserver(update);
    observer.observe(svg);
    return () => observer.disconnect();
  }, [ready]);

  /** Everything in sight, but not larger than its real size. */
  const whole = useCallback((): Camera | null => {
    if (!placed || !size || size.width === 0) return null;
    const bounds = boundsOf(placed);
    const scale = clampScale(
      Math.min(1, size.width / (bounds.width + MARGIN * 2), (size.height - FOOT) / (bounds.height + MARGIN * 2)),
    );
    return {
      x: bounds.x + bounds.width / 2 - size.width / 2 / scale,
      y: bounds.y + bounds.height / 2 - (size.height - FOOT) / 2 / scale,
      scale,
    };
  }, [placed, size]);
  const camera = view?.camera ?? whole();
  const cameraNow = useRef(camera);
  cameraNow.current = camera;

  /** Zooms with the point `at` of the area (its middle) staying in place. */
  const zoom = useCallback(
    (factor: number, at?: Point) => {
      const now = cameraNow.current;
      if (!now || !size) return;
      const point = at ?? { x: size.width / 2, y: size.height / 2 };
      const scale = clampScale(now.scale * factor);
      const camera = {
        x: now.x + point.x / now.scale - point.x / scale,
        y: now.y + point.y / now.scale - point.y / scale,
        scale,
      };
      cameraNow.current = camera;
      patch({ camera });
    },
    [size, patch],
  );
  const pan = useCallback(
    (dx: number, dy: number) => {
      const now = cameraNow.current;
      if (!now) return;
      const camera = { ...now, x: now.x + dx / now.scale, y: now.y + dy / now.scale };
      cameraNow.current = camera;
      patch({ camera });
    },
    [patch],
  );

  // React listens to the wheel passively, so it could not keep the page
  // from zooming.
  useEffect(() => {
    const svg = area.current;
    if (!svg) return;
    const wheel = (event: WheelEvent) => {
      event.preventDefault();
      const unit = event.deltaMode === 1 ? 30 : event.deltaMode === 2 ? 400 : 1;
      if (event.ctrlKey || event.metaKey) {
        const corner = svg.getBoundingClientRect();
        // One step of a wheel is 100, a pinch sends many small ones.
        const step = Math.max(-100, Math.min(100, event.deltaY * unit));
        zoom(Math.exp(-step / (Math.abs(step) < 50 ? 100 : 500)), { x: event.clientX - corner.left, y: event.clientY - corner.top });
      } else if (event.shiftKey && event.deltaX === 0) {
        pan(event.deltaY * unit, 0);
      } else {
        pan(event.deltaX * unit, event.deltaY * unit);
      }
    };
    svg.addEventListener("wheel", wheel, { passive: false });
    return () => svg.removeEventListener("wheel", wheel);
  }, [zoom, pan, ready]);

  // Pressing on a table moves it, elsewhere the whole diagram.
  const press = useRef<{ x: number; y: number; id: string | null; from: Point; moved: boolean } | null>(null);
  const [panning, setPanning] = useState(false);
  const boxAt = (event: { target: EventTarget }) =>
    (event.target as Element).closest?.("[data-box]")?.getAttribute("data-box") ?? null;

  const pressed = (event: PointerEvent<SVGSVGElement>) => {
    if ((event.button !== 0 && event.button !== 1) || !camera) return;
    const id = event.button === 0 ? boxAt(event) : null;
    const box = id ? placed?.find((b) => b.id === id) : undefined;
    press.current = { x: event.clientX, y: event.clientY, id: box ? id : null, from: box ?? camera, moved: false };
    event.currentTarget.setPointerCapture(event.pointerId);
  };
  const moved = (event: PointerEvent<SVGSVGElement>) => {
    const start = press.current;
    if (!start || !camera) return;
    const dx = event.clientX - start.x;
    const dy = event.clientY - start.y;
    if (!start.moved && Math.hypot(dx, dy) < DRAG_FROM) return;
    start.moved = true;
    if (start.id) {
      setDrag({ id: start.id, x: Math.round(start.from.x + dx / camera.scale), y: Math.round(start.from.y + dy / camera.scale) });
    } else {
      setPanning(true);
      patch({ camera: { ...camera, x: start.from.x - dx / camera.scale, y: start.from.y - dy / camera.scale } });
    }
  };
  const released = (event: PointerEvent<SVGSVGElement>) => {
    const start = press.current;
    press.current = null;
    setPanning(false);
    if (!start) return;
    if (!start.moved) {
      if (event.type === "pointerup") patch({ selected: start.id });
      return;
    }
    if (start.id && boxes) {
      // Everything keeps its place from now on, also what was not moved.
      const places = Object.fromEntries(boxes.map((box) => [box.id, { x: box.x, y: box.y }]));
      // The camera stays too: it no longer follows the whole.
      if (camera) patch({ camera });
      if (focus === null) useDiagrams.getState().setPlaces(tab, places);
      else setFound(scene && { scene, points: boxes.map(({ x, y }) => ({ x, y })) });
    }
    setDrag(null);
  };

  const openTable = (id: string | null, structure = false) => {
    const table = tableOf(id);
    if (table === null) return;
    const tabs = useTabs.getState();
    tabs.openNode({ kind: "object", conn, database, object: { name: table, kind: "table" } }, true);
    const opened = useTabs.getState().active;
    if (opened) tabs.setView(opened, structure ? "structure" : "data");
  };

  // Finding a table: the next one with each Enter.
  const [text, setText] = useState("");
  const find = (forText: string, step: number) => {
    const needle = forText.trim().toLowerCase();
    if (!needle || !boxes || !size) return;
    const hits = boxes.filter((box) => box.name.toLowerCase().includes(needle));
    hits.sort((a, b) => Number(b.name.toLowerCase() === needle) - Number(a.name.toLowerCase() === needle));
    if (hits.length === 0) {
      patch({ selected: null });
      return;
    }
    const at = hits.findIndex((box) => box.id === view?.selected);
    const hit = hits[step === 0 || at < 0 ? 0 : (at + step + hits.length) % hits.length];
    const scale = Math.max(cameraNow.current?.scale ?? 1, 0.8);
    patch({
      selected: hit.id,
      camera: {
        x: hit.x + hit.width / 2 - size.width / 2 / scale,
        y: hit.y + Math.min(hit.height / 2, size.height / 3 / scale) - size.height / 2 / scale,
        scale,
      },
    });
  };

  const keys = (event: KeyboardEvent) => {
    if (event.ctrlKey || event.metaKey || event.altKey) return;
    const steps: Record<string, () => void> = {
      ArrowLeft: () => pan(-60, 0),
      ArrowRight: () => pan(60, 0),
      ArrowUp: () => pan(0, -60),
      ArrowDown: () => pan(0, 60),
      "+": () => zoom(1.25),
      "=": () => zoom(1.25),
      "-": () => zoom(0.8),
      "0": () => patch({ camera: null }),
      Escape: () => patch({ selected: null }),
      Enter: () => openTable(view?.selected ?? null),
    };
    const step = steps[event.key];
    if (!step) return;
    event.preventDefault();
    step();
  };

  const selected = view?.selected && boxes?.some((b) => b.id === view.selected) ? view.selected : null;
  const byId = useMemo(() => new Map((boxes ?? []).map((box) => [box.id, box])), [boxes]);
  const lines = useMemo(
    () =>
      byId.size === 0 || !scene
        ? []
        : scene.links.flatMap((link) => {
            const from = byId.get(link.from);
            const to = byId.get(link.to);
            return from && to ? [{ link, from, to }] : [];
          }),
    [scene, byId],
  );
  const related = useMemo(
    () =>
      selected
        ? new Set([selected, ...lines.flatMap(({ link }) => (link.from === selected || link.to === selected ? [link.from, link.to] : []))])
        : null,
    [selected, lines],
  );

  // Only what is in sight is drawn.
  const inSight = useMemo(() => {
    if (!camera || !size || !boxes) return null;
    const left = camera.x - 80;
    const top = camera.y - 80;
    const right = camera.x + size.width / camera.scale + 80;
    const bottom = camera.y + size.height / camera.scale + 80;
    return {
      boxes: boxes.filter((b) => b.x < right && b.x + b.width > left && b.y < bottom && b.y + b.height > top),
      lines: lines.filter(
        ({ from, to }) =>
          Math.min(from.x, to.x) < right &&
          Math.max(from.x + from.width, to.x + to.width) + 80 > left &&
          Math.min(from.y, to.y) < bottom &&
          Math.max(from.y + from.height, to.y + to.height) > top,
      ),
    };
  }, [boxes, lines, camera, size]);

  const [saving, setSaving] = useState(false);
  const save = async (kind: "png" | "svg") => {
    if (!boxes || saving) return;
    setSaving(true);
    try {
      const bounds = boundsOf(boxes);
      // Lines go around the right side of tables.
      const width = Math.ceil(bounds.width + MARGIN * 2 + 60);
      const height = Math.ceil(bounds.height + MARGIN * 2);
      const plain = plainColors(colors);
      const holder = document.createElement("div");
      const root = createRoot(holder);
      flushSync(() =>
        root.render(
          <svg
            xmlns="http://www.w3.org/2000/svg"
            width={width}
            height={height}
            viewBox={`${bounds.x - MARGIN} ${bounds.y - MARGIN} ${width} ${height}`}
          >
            <rect x={bounds.x - MARGIN} y={bounds.y - MARGIN} width={width} height={height} fill={plain.background} />
            <DiagramDrawing boxes={boxes} links={lines} colors={plain} family={fontFamily()} />
          </svg>,
        ),
      );
      const svg = new XMLSerializer().serializeToString(holder.firstElementChild!);
      root.unmount();
      const name = focus ?? database;
      const path = await diagramApi.save(name, kind === "svg" ? { svg } : { png: await pngOf(svg, width, height) });
      if (path) useApp.getState().setNotice({ key: "diagram.saved", args: { path }, ok: true });
    } catch (error) {
      useApp.getState().setNotice({ key: "diagram.save_failed", args: { error: String(error) } });
    } finally {
      setSaving(false);
    }
  };

  const [menuBox, setMenuBox] = useState<string | null>(null);
  const menuTable = tableOf(menuBox);
  const grid = 24;
  const family = useMemo(fontFamily, []);

  return (
    <div className="flex h-full flex-col">
      <div className="flex min-h-10 shrink-0 flex-wrap items-center gap-2 border-b px-2 py-1 text-xs">
        <div className="flex rounded-md border p-0.5">
          {DIAGRAM_DETAILS.map((value) => (
            <button
              key={value}
              type="button"
              aria-pressed={detail === value}
              onClick={() => useDiagrams.getState().setDetail(tab, value)}
              className={cn(
                "rounded px-3 py-0.5",
                detail === value ? "bg-accent font-medium" : "text-muted-foreground hover:text-foreground",
              )}
            >
              {t(`diagram.detail_${value}`)}
            </button>
          ))}
        </div>
        <div className="relative w-52">
          <Search className="pointer-events-none absolute top-1/2 left-2 size-3.5 -translate-y-1/2 text-muted-foreground" />
          <Input
            className="h-7 pl-7 text-xs"
            placeholder={t("diagram.find")}
            aria-label={t("diagram.find")}
            value={text}
            onChange={(e) => {
              setText(e.target.value);
              find(e.target.value, 0);
            }}
            onKeyDown={(e) => {
              if (e.key === "Enter") find(text, e.shiftKey ? -1 : 1);
            }}
          />
        </div>
        <Button
          size="sm"
          variant="ghost"
          className="h-7 gap-1.5"
          onClick={() => useDiagrams.getState().reload(tab)}
          disabled={!!view?.loading}
        >
          {view?.loading ? <Loader2 className="size-3.5 animate-spin" /> : <RefreshCw className="size-3.5" />}
          {t("menu.refresh")}
        </Button>
        <Button
          size="sm"
          variant="ghost"
          className="h-7 gap-1.5"
          title={t("diagram.arrange_hint")}
          disabled={!kept}
          onClick={() => {
            useDiagrams.getState().setPlaces(tab, null);
            patch({ camera: null });
          }}
        >
          <Waypoints className="size-3.5" />
          {t("diagram.arrange")}
        </Button>
        {(["png", "svg"] as const).map((kind) => (
          <Button
            key={kind}
            size="sm"
            variant="ghost"
            className="h-7 gap-1.5"
            title={t(`diagram.save_${kind}`)}
            disabled={!ready || saving}
            onClick={() => save(kind)}
          >
            <Download className="size-3.5" />
            {kind.toUpperCase()}
          </Button>
        ))}
        {focus !== null && (
          <button
            type="button"
            className="flex items-center gap-1 rounded-md bg-accent px-2 py-1 hover:text-foreground"
            title={t("diagram.show_all")}
            onClick={() => patch({ focus: null, camera: null })}
          >
            {tf("diagram.related_to", { table: focus })}
            <X className="size-3.5" />
          </button>
        )}
      </div>
      {view?.error && (
        <p className="selectable flex shrink-0 items-start gap-1.5 border-b px-3 py-1.5 text-xs text-destructive">
          <CircleX className="mt-px size-3.5 shrink-0" />
          {view.error}
        </p>
      )}
      <div className="relative min-h-0 flex-1" style={{ background: colors.background }}>
        {!ready && !view?.error && (
          <div className="grid h-full place-items-center text-muted-foreground">
            {diagram && diagram.tables.length === 0 ? t("diagram.no_tables") : <Loader2 className="size-5 animate-spin" />}
          </div>
        )}
        {ready && (
          <ContextMenu>
            <ContextMenuTrigger asChild>
              <svg
                ref={area}
                data-diagram
                role="img"
                aria-label={tf("diagram.tab", { database })}
                tabIndex={0}
                className={cn("size-full touch-none outline-none", panning ? "cursor-grabbing" : "cursor-default")}
                onPointerDown={pressed}
                onPointerMove={moved}
                onPointerUp={released}
                onPointerCancel={released}
                onDoubleClick={(event) => openTable(boxAt(event) ?? view?.selected ?? null)}
                onKeyDown={keys}
                onContextMenu={(event) => {
                  const id = boxAt(event);
                  setMenuBox(id);
                  if (id) patch({ selected: id });
                }}
              >
                {camera && (
                  <>
                    <defs>
                      <pattern
                        id={`dots-${tab}`}
                        width={grid * camera.scale}
                        height={grid * camera.scale}
                        x={-camera.x * camera.scale}
                        y={-camera.y * camera.scale}
                        patternUnits="userSpaceOnUse"
                      >
                        <circle cx={1} cy={1} r={1} fill={colors.dots} />
                      </pattern>
                    </defs>
                    {camera.scale > 0.4 && <rect width="100%" height="100%" fill={`url("#dots-${tab}")`} />}
                    <g transform={`scale(${camera.scale}) translate(${-camera.x} ${-camera.y})`}>
                      {inSight && (
                        <DiagramDrawing
                          boxes={inSight.boxes}
                          links={inSight.lines}
                          colors={colors}
                          family={family}
                          scale={camera.scale}
                          selected={selected}
                          related={related}
                        />
                      )}
                    </g>
                  </>
                )}
              </svg>
            </ContextMenuTrigger>
            <ContextMenuContent>
              {menuTable !== null && (
                <>
                  <ContextMenuItem onSelect={() => openTable(menuBox)}>
                    <Table2 />
                    {t("diagram.open_data")}
                  </ContextMenuItem>
                  <ContextMenuItem onSelect={() => openTable(menuBox, true)}>
                    <TableProperties />
                    {t("diagram.open_structure")}
                  </ContextMenuItem>
                  <ContextMenuItem
                    disabled={focus === menuTable}
                    onSelect={() => patch({ focus: menuTable, selected: null, camera: null })}
                  >
                    <Network />
                    {t("diagram.only_related")}
                  </ContextMenuItem>
                  <ContextMenuSeparator />
                </>
              )}
              {focus !== null && (
                <ContextMenuItem onSelect={() => patch({ focus: null, camera: null })}>
                  <Network />
                  {t("diagram.show_all")}
                </ContextMenuItem>
              )}
              <ContextMenuItem onSelect={() => patch({ camera: null })}>
                <Maximize />
                {t("diagram.fit")}
              </ContextMenuItem>
            </ContextMenuContent>
          </ContextMenu>
        )}
        {ready && scene && (
          <p className="pointer-events-none absolute bottom-3 left-3 rounded-md bg-background/80 px-2 py-1 text-xs text-muted-foreground">
            {tf("diagram.tables", { tables: scene.boxes.length })}
            {" · "}
            {scene.links.length > 0 ? tf("diagram.relations", { relations: scene.links.length }) : t("diagram.no_relations")}
          </p>
        )}
        {ready && camera && (
          <div className="absolute right-3 bottom-3 flex items-center rounded-md border bg-popover p-0.5 text-xs shadow-sm">
            <Button size="icon-xs" variant="ghost" title={t("diagram.zoom_out")} aria-label={t("diagram.zoom_out")} onClick={() => zoom(0.8)}>
              <Minus />
            </Button>
            <button
              type="button"
              className="w-12 text-center tabular-nums hover:text-primary"
              title={tf("diagram.zoom_hint", { key: isMac ? "⌘" : "Ctrl" })}
              onClick={() => zoom(1 / camera.scale)}
            >
              {Math.round(camera.scale * 100)}%
            </button>
            <Button size="icon-xs" variant="ghost" title={t("diagram.zoom_in")} aria-label={t("diagram.zoom_in")} onClick={() => zoom(1.25)}>
              <Plus />
            </Button>
            <Button size="icon-xs" variant="ghost" title={t("diagram.fit")} aria-label={t("diagram.fit")} onClick={() => patch({ camera: null })}>
              <Maximize />
            </Button>
          </div>
        )}
      </div>
    </div>
  );
}
