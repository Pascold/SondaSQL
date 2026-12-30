// Where the lines of the relation diagram run: from table to table, in the
// gaps between the others. No line goes through a table as long as there is
// a way around it.

export interface Rect {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** The side a line leaves a table at: 1 is the right one. */
export type Side = 1 | -1;

export interface Route {
  path: string;
  start: { x: number; y: number; side: Side };
  end: { x: number; y: number; side: Side };
  /** The space the line takes. */
  bounds: { left: number; top: number; right: number; bottom: number };
}

/** A table that a line starts or ends at, and the height it does so. */
export interface LineEnd {
  box: Rect;
  y: number;
}

/** The straight part at each end, where the marks are. */
const STUB = 18;
/** How near a line may come to a table. */
const NEAR = 3;
/** The room a curve needs to get to another height. */
const CURVE = 16;
/** What passing a table costs, in pixels up or down. */
const PASS = 12;
/** Rather goes on with a line that is near its end, to be quick. */
const AHEAD = 0.3;
/** Limits for diagrams without a good way. */
const MAX_POINTS = 300;
const MAX_TRIES = 24;
/** Stands for a table where the room is too small for a curve. */
const NOWHERE = { left: 0, right: -Infinity, top: 0, bottom: 0 };

interface Point {
  x: number;
  y: number;
}

/** A table on the way, as seen from the start: the end is at the right. */
interface Obstacle {
  left: number;
  right: number;
  top: number;
  bottom: number;
}

/** The height at `x` of the curve from `p` to `q`, which is level at both
 *  ends. */
function heightAt(p: Point, q: Point, x: number): number {
  if (x <= p.x) return p.y;
  if (x >= q.x) return q.y;
  const share = (x - p.x) / (q.x - p.x);
  let t = share;
  for (let k = 0; k < 4; k++) t -= (1.5 * t - 1.5 * t * t + t * t * t - share) / (1.5 - 3 * t + 3 * t * t);
  return p.y + (q.y - p.y) * t * t * (3 - 2 * t);
}

/** The first table that the curve from `p` to `q` goes through. */
function blocker(p: Point, q: Point, obstacles: Obstacle[]): Obstacle | null {
  const top = Math.min(p.y, q.y) - NEAR;
  const bottom = Math.max(p.y, q.y) + NEAR;
  // They are in the order of their left sides.
  for (const box of obstacles) {
    if (box.left - NEAR >= q.x) return null;
    if (box.right + NEAR <= p.x || box.bottom <= top || box.top >= bottom) continue;
    const a = heightAt(p, q, box.left - NEAR);
    const b = heightAt(p, q, box.right + NEAR);
    if (Math.max(a, b) + NEAR > box.top && Math.min(a, b) - NEAR < box.bottom) return box;
  }
  return null;
}

/** From `p` to the height of `q`, and level from there to `q`: where the
 *  level part starts, or the table in the way. */
function reach(p: Point, q: Point, obstacles: Obstacle[], gap: number): { entry: Point } | { blocked: Obstacle } {
  if (p.y === q.y) {
    const blocked = blocker(p, q, obstacles);
    return blocked ? { blocked } : { entry: p };
  }
  let entry = q;
  for (;;) {
    const hit = blocker(p, entry, obstacles);
    if (!hit && entry.x - p.x >= CURVE) break;
    // Earlier, before the table in the way.
    const x = hit ? hit.left - gap : p.x;
    if (!hit || x - p.x < CURVE || x >= entry.x) return { blocked: hit ?? NOWHERE };
    entry = { x, y: q.y };
  }
  const blocked = blocker(entry, q, obstacles);
  return blocked ? { blocked } : { entry };
}

/** The points of a line from `start` to `end`, above or below the tables on
 *  the way; `null` if none was found. `lane` is how far from them. */
function way(start: Point, end: Point, obstacles: Obstacle[], lane: number): Point[] | null {
  interface Step {
    at: Point;
    cost: number;
    total: number;
    /** The start of the level part that ends here. */
    entry: Point | null;
    from: Step | null;
  }
  const open: Step[] = [{ at: start, cost: 0, total: 0, entry: null, from: null }];
  const done = new Set<string>();
  for (let count = 0; open.length > 0 && count < MAX_POINTS; count++) {
    let best = 0;
    for (let k = 1; k < open.length; k++) if (open[k].total < open[best].total) best = k;
    const [step] = open.splice(best, 1);
    if (step.at === end) {
      const points: Point[] = [];
      for (let s: Step | null = step; s; s = s.from) {
        points.unshift(s.at);
        if (s.entry) points.unshift(s.entry);
      }
      return points;
    }
    const key = `${step.at.x} ${step.at.y}`;
    if (done.has(key)) continue;
    done.add(key);

    // Straight to the end, else past what is in the way of it, and past
    // what is in the way of that.
    const passed: Obstacle[] = [];
    const add = (exit: Point, extra: number, gap: number) => {
      const found = reach(step.at, exit, obstacles, gap);
      if ("blocked" in found) {
        if (!passed.includes(found.blocked)) passed.push(found.blocked);
        return false;
      }
      const cost = step.cost + Math.abs(exit.y - step.at.y) + extra;
      open.push({ at: exit, cost, total: cost + Math.abs(end.y - exit.y) + (end.x - exit.x) * AHEAD, entry: found.entry, from: step });
      return true;
    };
    if (add(end, 0, lane)) continue;
    for (let k = 0; k < passed.length && k < MAX_TRIES; k++) {
      const box = passed[k];
      // Level past a wider table next to this one.
      const beside = { x: Math.min(box.right + lane, end.x), y: step.at.y };
      if (beside.x > step.at.x) add(beside, 1, lane);
      for (const above of [true, false]) {
        for (const gap of [lane, NEAR + 1]) {
          const exit = { x: Math.min(box.right + gap, end.x), y: above ? box.top - gap : box.bottom + gap };
          if (exit.x <= step.at.x || add(exit, PASS, gap)) break;
        }
      }
    }
  }
  return null;
}

/** Around one side of both tables, for those one above the other and a
 *  table that refers to itself: how far out, or `null` if tables are in the
 *  way. */
function around(from: LineEnd, to: LineEnd, side: Side, boxes: Rect[]): { x: number; bend: number } | null {
  const bend = Math.min(60, 16 + Math.abs(from.y - to.y) / 8);
  const out = (box: Rect) => (side > 0 ? box.x + box.width : -box.x);
  const inner = (box: Rect) => (side > 0 ? box.x : -box.x - box.width);
  const top = Math.min(from.y, to.y) - NEAR;
  const bottom = Math.max(from.y, to.y) + NEAR;
  const between = boxes.filter((b) => b.y < bottom && b.y + b.height > top);
  let x = Math.max(out(from.box), out(to.box)) + STUB;
  // Further out than every table that the curve would touch.
  for (let k = 0; k <= between.length; k++) {
    const hit = between.find((b) => out(b) + NEAR > x && inner(b) - NEAR < x + bend * 0.75);
    if (!hit) {
      const free = ({ box, y }: LineEnd) =>
        !between.some((b) => b !== box && b.y - NEAR < y && b.y + b.height + NEAR > y && out(b) > out(box) && inner(b) < x);
      return free(from) && free(to) ? { x, bend } : null;
    }
    x = out(hit) + STUB;
  }
  return null;
}

/** The line from one table to another past all `boxes`. Lines with the same
 *  `lane`, a small number, run together. */
export function route(from: LineEnd, to: LineEnd, boxes: Rect[], lane = 0): Route {
  const room = STUB * 2;
  const right = (box: Rect) => box.x + box.width;
  const ends = (side1: Side, side2: Side) => ({
    start: { x: side1 > 0 ? right(from.box) : from.box.x, y: from.y, side: side1 },
    end: { x: side2 > 0 ? right(to.box) : to.box.x, y: to.y, side: side2 },
  });
  const leftwards = right(to.box) + room <= from.box.x;
  if (!leftwards && right(from.box) + room > to.box.x) {
    const sides = ([1, -1] as const).flatMap((side) => {
      const found = around(from, to, side, boxes);
      const far = found && found.x - Math.max(side * ends(side, side).start.x, side * ends(side, side).end.x);
      return found && far !== null ? [{ side, far, ...found }] : [];
    });
    // The right side, unless the way there is much longer.
    const best = sides.length > 1 && sides[1].far + STUB < sides[0].far ? sides[1] : sides[0];
    const bend = best?.bend ?? Math.min(60, 16 + Math.abs(from.y - to.y) / 8);
    const side = best?.side ?? 1;
    const x = side * (best?.x ?? Math.max(right(from.box), right(to.box)) + STUB);
    const { start, end } = ends(side, side);
    const outer = x + side * bend;
    return {
      path: `M${start.x} ${start.y}H${x}C${outer} ${start.y} ${outer} ${end.y} ${x} ${end.y}H${end.x}`,
      start,
      end,
      bounds: {
        left: Math.min(start.x, end.x, outer),
        right: Math.max(start.x, end.x, outer),
        top: Math.min(start.y, end.y),
        bottom: Math.max(start.y, end.y),
      },
    };
  }

  const side: Side = leftwards ? -1 : 1;
  const { start, end } = ends(side, -side as Side);
  const a = { x: side * start.x + STUB, y: start.y };
  const b = { x: side * end.x - STUB, y: end.y };
  const obstacles = boxes
    .map((box) => ({
      left: side > 0 ? box.x : -right(box),
      right: side > 0 ? right(box) : -box.x,
      top: box.y,
      bottom: box.y + box.height,
    }))
    .filter((box) => box.left - NEAR < b.x && box.right + NEAR > a.x)
    .sort((p, q) => p.left - q.left);
  const points = way(a, b, obstacles, 8 + (lane % 3) * 5) ?? [a, b];
  let path = `M${start.x} ${start.y}H${side * points[0].x}`;
  for (let k = 1; k < points.length; k++) {
    const [p, q] = [points[k - 1], points[k]];
    if (p.y === q.y) {
      path += `H${side * q.x}`;
    } else {
      const middle = (side * (p.x + q.x)) / 2;
      path += `C${middle} ${p.y} ${middle} ${q.y} ${side * q.x} ${q.y}`;
    }
  }
  return {
    path: `${path}H${end.x}`,
    start,
    end,
    bounds: {
      left: Math.min(start.x, end.x),
      right: Math.max(start.x, end.x),
      top: Math.min(...points.map((p) => p.y)),
      bottom: Math.max(...points.map((p) => p.y)),
    },
  };
}
