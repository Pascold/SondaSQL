// The relation diagram: what is drawn of a database, its size, the lines
// between the tables, and the colors. The core reads the tables and finds
// their places (see `sondasql_core::diagram`).
import { invoke } from "@tauri-apps/api/core";

import type { ForeignKeyInfo } from "./results";

export interface DiagramColumn {
  name: string;
  dataType: string;
  nullable: boolean;
  primary: boolean;
}

export interface DiagramKey extends ForeignKeyInfo {
  /** At most one row refers to a row of the other table. */
  unique: boolean;
  /** A row can refer to none. */
  optional: boolean;
}

export interface DiagramTable {
  name: string;
  columns: DiagramColumn[];
  keys: DiagramKey[];
}

export interface Diagram {
  tables: DiagramTable[];
}

/** Which columns the tables show. */
export type DiagramDetail = "all" | "keys" | "names";
export const DIAGRAM_DETAILS: DiagramDetail[] = ["all", "keys", "names"];

export interface Point {
  x: number;
  y: number;
}

export const diagramApi = {
  /** The top left corner of every box; a link goes from a table to the one
   *  it refers to, by their index. */
  layout: (boxes: { width: number; height: number }[], links: [number, number][]) =>
    invoke<Point[]>("diagram_layout", { boxes, links }),
  /** Asks where to save the picture; `null` when the user cancelled. */
  save: (name: string, picture: { svg: string } | { png: string }) =>
    invoke<string | null>("save_diagram", { name, picture }),
};

export interface Row {
  name: string;
  type: string;
  primary: boolean;
  foreign: boolean;
  nullable: boolean;
}

/** A table as it is drawn. */
export interface Box {
  id: string;
  /** The name, cut to the width. */
  title: string;
  name: string;
  /** Not a table of this database: a key refers to another one, or to a
   *  table that does not exist. */
  external: boolean;
  rows: Row[];
  /** Columns that are not shown. */
  hidden: number;
  width: number;
  height: number;
  /** Tables others refer to have a color of their own, by its index. */
  hue: number | null;
}

export interface Link {
  id: string;
  from: string;
  to: string;
  /** The row of the first column, -1 for the title. */
  fromRow: number;
  toRow: number;
  unique: boolean;
  optional: boolean;
  /** `orders (customer_id) → customers (id)` and its rules. */
  text: string;
}

export interface Scene {
  boxes: Box[];
  links: Link[];
}

export const HEADER = 30;
export const ROW = 20;
const BOTTOM = 6;
const PADDING = 12;
/** Room for the key marks before a column. */
export const MARK = 20;
const MIN_WIDTH = 130;
const MAX_NAME = 210;
const MAX_TYPE = 130;

const boxId = (table: string) => `t:${table}`;
const externalId = (database: string, table: string) => `x:${database}\n${table}`;

let context: CanvasRenderingContext2D | null = null;

/** The width of a text as the diagram writes it. */
function measure(text: string, font: string): number {
  context ??= document.createElement("canvas").getContext("2d");
  if (!context) return text.length * 7;
  context.font = font;
  return context.measureText(text).width;
}

/** `text` cut with "…" to fit into `width`. */
function cut(text: string, font: string, width: number): string {
  if (measure(text, font) <= width) return text;
  const letters = [...text];
  let low = 0;
  let high = letters.length;
  while (low < high) {
    const middle = Math.ceil((low + high) / 2);
    if (measure(`${letters.slice(0, middle).join("")}…`, font) <= width) low = middle;
    else high = middle - 1;
  }
  return `${letters.slice(0, low).join("")}…`;
}

export function fontFamily(): string {
  return getComputedStyle(document.body).fontFamily;
}

const HUES = [195, 300, 60, 150, 20, 250, 100, 340];

/** What to draw of `diagram`; with `focus` only that table and those with a
 *  relation to it. */
export function sceneOf(diagram: Diagram, database: string, detail: DiagramDetail, focus: string | null): Scene {
  const family = fontFamily();
  const titleFont = `600 13px ${family}`;
  const rowFont = `12px ${family}`;
  const typeFont = `11px ${family}`;
  const known = new Set(diagram.tables.map((t) => t.name));
  const targetOf = (key: DiagramKey) =>
    key.referencedDatabase === database && known.has(key.referencedTable)
      ? boxId(key.referencedTable)
      : externalId(key.referencedDatabase, key.referencedTable);

  let relations = diagram.tables.flatMap((table) =>
    table.keys.map((key, k) => ({ id: `${table.name}\n${k}`, table: table.name, from: boxId(table.name), to: targetOf(key), key })),
  );
  let shown = new Set(diagram.tables.map((t) => boxId(t.name)));
  if (focus !== null && known.has(focus)) {
    const center = boxId(focus);
    relations = relations.filter((r) => r.from === center || r.to === center);
    shown = new Set([center, ...relations.flatMap((r) => [r.from, r.to])]);
  }

  // Columns that a line starts or ends at.
  const joined = new Map<string, Set<string>>();
  const foreign = new Map<string, Set<string>>();
  const add = (map: Map<string, Set<string>>, id: string, columns: string[]) => {
    const set = map.get(id) ?? new Set<string>();
    for (const column of columns) set.add(column);
    map.set(id, set);
  };
  const outside = new Map<string, DiagramKey>();
  const popular = new Map<string, number>();
  for (const { from, to, key } of relations) {
    add(joined, from, key.columns);
    add(foreign, from, key.columns);
    add(joined, to, key.referencedColumns);
    if (to.startsWith("x:")) outside.set(to, key);
    if (from !== to) popular.set(to, (popular.get(to) ?? 0) + 1);
  }
  const hues = new Map(
    [...popular].sort((a, b) => b[1] - a[1] || (a[0] < b[0] ? -1 : 1)).map(([id], k) => [id, k % HUES.length] as const),
  );

  const box = (id: string, name: string, columns: DiagramColumn[], external: boolean): Box => {
    const wanted =
      detail === "all"
        ? columns
        : detail === "keys"
          ? columns.filter((c) => c.primary || joined.get(id)?.has(c.name))
          : [];
    const rows = wanted.map((c) => ({
      name: cut(c.name, rowFont, MAX_NAME),
      type: cut(c.dataType, typeFont, MAX_TYPE),
      primary: c.primary,
      foreign: foreign.get(id)?.has(c.name) ?? false,
      nullable: c.nullable,
    }));
    const title = cut(name, titleFont, MAX_NAME + MAX_TYPE);
    const widths = rows.map(
      (r) => PADDING * 2 + MARK + measure(r.name, rowFont) + (r.type ? 16 + measure(r.type, typeFont) : 0),
    );
    const width = Math.ceil(Math.max(MIN_WIDTH, PADDING * 2 + 4 + measure(title, titleFont), ...widths));
    return {
      id,
      title,
      name,
      external,
      rows,
      hidden: columns.length - wanted.length,
      width,
      height: HEADER + (rows.length > 0 ? rows.length * ROW + BOTTOM : 0),
      hue: hues.get(id) ?? null,
    };
  };

  const boxes = diagram.tables.filter((t) => shown.has(boxId(t.name))).map((t) => box(boxId(t.name), t.name, t.columns, false));
  for (const [id, key] of outside) {
    const name = key.referencedDatabase === database ? key.referencedTable : `${key.referencedDatabase}.${key.referencedTable}`;
    const columns = [...(joined.get(id) ?? [])].map((c) => ({ name: c, dataType: "", nullable: false, primary: false }));
    boxes.push(box(id, name, columns, true));
  }

  // The rows of a box come from its columns in order.
  const places = new Map<string, Map<string, number>>();
  const tables = new Map(diagram.tables.map((t) => [boxId(t.name), t]));
  for (const { id } of boxes) {
    const names = tables.get(id)?.columns ?? [...(joined.get(id) ?? [])].map((name) => ({ name, primary: false }));
    const drawn =
      detail === "names" ? [] : names.filter((c) => detail === "all" || c.primary || joined.get(id)?.has(c.name));
    places.set(id, new Map(drawn.map((c, k) => [c.name, k])));
  }
  const links = relations.map(({ id, table, from, to, key }) => ({
    id,
    from,
    to,
    fromRow: places.get(from)?.get(key.columns[0]) ?? -1,
    toRow: places.get(to)?.get(key.referencedColumns[0]) ?? -1,
    unique: key.unique,
    optional: key.optional,
    text:
      `${table} (${key.columns.join(", ")}) → ${key.referencedTable} (${key.referencedColumns.join(", ")})\n` +
      `${key.name}\nON UPDATE ${key.onUpdate}, ON DELETE ${key.onDelete}`,
  }));
  return { boxes, links };
}

/** The table of this database a box shows. */
export function tableOf(id: string | null): string | null {
  return id?.startsWith("t:") ? id.slice(2) : null;
}

/** Where a line runs, and its ends: `side` is 1 where it leaves to the
 *  right. */
export interface Route {
  path: string;
  start: Point & { side: 1 | -1 };
  end: Point & { side: 1 | -1 };
}

/** The straight part at each end, where the marks are. */
const STUB = 18;

export function route(link: Link, from: Box & Point, to: Box & Point): Route {
  const height = (box: Box & Point, row: number) => box.y + (row < 0 ? HEADER / 2 : HEADER + row * ROW + ROW / 2);
  const y1 = height(from, link.fromRow);
  const y2 = height(to, link.toRow);
  const room = STUB * 2;
  let side1: 1 | -1 = 1;
  let side2: 1 | -1 = 1;
  if (to.x + to.width + room <= from.x) side1 = -1;
  else if (from.x + from.width + room <= to.x) side2 = -1;
  const x1 = side1 > 0 ? from.x + from.width : from.x;
  const x2 = side2 > 0 ? to.x + to.width : to.x;
  let a = x1 + side1 * STUB;
  let b = x2 + side2 * STUB;
  let bend = Math.max(24, Math.abs(a - b) / 2);
  if (side1 === side2) {
    // One above the other, or a table that refers to itself: around the
    // right side of both.
    a = Math.max(a, b);
    b = a;
    bend = Math.min(60, 16 + Math.abs(y1 - y2) / 8);
  }
  return {
    path: `M${x1} ${y1}H${a}C${a + side1 * bend} ${y1} ${b + side2 * bend} ${y2} ${b} ${y2}H${x2}`,
    start: { x: x1, y: y1, side: side1 },
    end: { x: x2, y: y2, side: side2 },
  };
}

export interface Colors {
  background: string;
  dots: string;
  box: string;
  border: string;
  header: string;
  text: string;
  muted: string;
  key: string;
  selected: string;
  line: string;
  /** Header, border and lines of the tables others refer to. */
  hues: { header: string; border: string; line: string }[];
}

/** The colors of the light or dark theme. */
export function colorsOf(dark: boolean): Colors {
  const style = getComputedStyle(document.documentElement);
  const color = (name: string) => style.getPropertyValue(name).trim();
  return {
    background: color("--background"),
    dots: dark ? "oklch(0.27 0.005 286)" : "oklch(0.88 0.004 286)",
    box: color("--card"),
    border: dark ? "oklch(0.36 0.008 286)" : "oklch(0.84 0.006 286)",
    header: color("--secondary"),
    text: color("--foreground"),
    muted: color("--muted-foreground"),
    key: color("--warning"),
    selected: color("--primary"),
    line: dark ? "oklch(0.55 0.012 286)" : "oklch(0.65 0.012 286)",
    hues: HUES.map((hue) =>
      dark
        ? { header: `oklch(0.32 0.055 ${hue})`, border: `oklch(0.47 0.075 ${hue})`, line: `oklch(0.7 0.11 ${hue})` }
        : { header: `oklch(0.92 0.045 ${hue})`, border: `oklch(0.76 0.08 ${hue})`, line: `oklch(0.6 0.12 ${hue})` },
    ),
  };
}

/** The same colors as `#rrggbb`, which every program for pictures knows. */
export function plainColors(colors: Colors): Colors {
  const canvas = document.createElement("canvas");
  canvas.width = 1;
  canvas.height = 1;
  const drawing = canvas.getContext("2d", { willReadFrequently: true });
  if (!drawing) return colors;
  const plain = (color: string) => {
    drawing.fillStyle = color;
    drawing.fillRect(0, 0, 1, 1);
    const [r, g, b] = drawing.getImageData(0, 0, 1, 1).data;
    return `#${[r, g, b].map((v) => v.toString(16).padStart(2, "0")).join("")}`;
  };
  const { hues, ...rest } = colors;
  return {
    ...(Object.fromEntries(Object.entries(rest).map(([name, color]) => [name, plain(color)])) as Omit<Colors, "hues">),
    hues: hues.map((h) => ({ header: plain(h.header), border: plain(h.border), line: plain(h.line) })),
  };
}

export interface Bounds {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** The space all boxes and the lines around them take. */
export function boundsOf(boxes: (Box & Point)[]): Bounds {
  if (boxes.length === 0) return { x: 0, y: 0, width: 1, height: 1 };
  const x = Math.min(...boxes.map((b) => b.x));
  const y = Math.min(...boxes.map((b) => b.y));
  return {
    x,
    y,
    width: Math.max(...boxes.map((b) => b.x + b.width)) - x,
    height: Math.max(...boxes.map((b) => b.y + b.height)) - y,
  };
}

/** The most pixels of a picture: more than web views can draw is empty. */
const MAX_SIDE = 16_000;
const MAX_PIXELS = 100_000_000;

/** A PNG of an SVG text as hexadecimal digits, twice its size if it is not
 *  too large. */
export async function pngOf(svg: string, width: number, height: number): Promise<string> {
  const image = new Image();
  image.src = `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
  await image.decode();
  const scale = Math.min(2, MAX_SIDE / Math.max(width, height), Math.sqrt(MAX_PIXELS / (width * height)));
  const canvas = document.createElement("canvas");
  canvas.width = Math.max(1, Math.round(width * scale));
  canvas.height = Math.max(1, Math.round(height * scale));
  const drawing = canvas.getContext("2d");
  if (!drawing) throw new Error("no canvas");
  drawing.drawImage(image, 0, 0, canvas.width, canvas.height);
  const blob = await new Promise<Blob | null>((done) => canvas.toBlob(done, "image/png"));
  if (!blob) throw new Error("the picture is too large");
  const digits = Array.from({ length: 256 }, (_, k) => k.toString(16).padStart(2, "0"));
  const bytes = new Uint8Array(await blob.arrayBuffer());
  const parts: string[] = [];
  for (let at = 0; at < bytes.length; at += 8192) {
    let part = "";
    for (const byte of bytes.subarray(at, at + 8192)) part += digits[byte];
    parts.push(part);
  }
  return parts.join("");
}
