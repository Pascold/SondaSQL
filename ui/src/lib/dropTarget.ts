// The tree as a place to drop files with rows on: the row under the cursor
// is marked, lists scroll at their edges and closed nodes open.

export interface DropPlace {
  conn: number;
  database: string;
  /** Empty for a database or a schema. */
  table: string;
}

/** How long the cursor rests on a closed node before it opens. */
const OPEN_AFTER = 700;
/** Pixels at the edges of the tree where it scrolls, and how far at once. */
const EDGE = 28;
const STEP = 12;

/** What a drag event counts in: pixels of the screen on Windows, those of
 *  the page on macOS and Linux. */
const pixel = () => (navigator.userAgent.includes("Windows") ? window.devicePixelRatio : 1);

/** The attribute of a tree row that takes files. */
export const dropPlace = (place: DropPlace) => ({ "data-drop-place": JSON.stringify(place) });

const scroller = () => document.querySelector<HTMLElement>("[data-tree-scroll]");

/** Where the tree ends to the right, 0 without one. */
export const treeEdge = () => scroller()?.getBoundingClientRect().right ?? 0;

/** Follows a drag over the window; `moved` hears of each new place. */
export class TreeDrag {
  private x = -1;
  private y = -1;
  private row: HTMLElement | null = null;
  private since = 0;
  private timer: number | undefined;
  private place: string | null = null;

  private moved: (place: DropPlace | null) => void;

  constructor(moved: (place: DropPlace | null) => void) {
    this.moved = moved;
    this.timer = window.setInterval(() => this.tick(), 40);
  }

  /** `x` and `y` as the window reports them. */
  at(x: number, y: number) {
    this.x = x / pixel();
    this.y = y / pixel();
    this.look();
  }

  end() {
    window.clearInterval(this.timer);
    this.mark(null);
  }

  private mark(row: HTMLElement | null) {
    if (this.row === row) return;
    this.row?.removeAttribute("data-drop-over");
    this.row = row;
    this.since = Date.now();
    if (row?.dataset.dropPlace) row.setAttribute("data-drop-over", "");
  }

  private look() {
    const found = document.elementFromPoint(this.x, this.y)?.closest<HTMLElement>("[data-tree-scroll] [role=treeitem]") ?? null;
    this.mark(found);
    const place = found?.dataset.dropPlace ?? null;
    if (place === this.place) return;
    this.place = place;
    this.moved(place ? (JSON.parse(place) as DropPlace) : null);
  }

  private tick() {
    const box = scroller();
    const area = box?.getBoundingClientRect();
    if (!box || !area || this.x < area.left || this.x > area.right || this.y < area.top || this.y > area.bottom) return;
    const step = this.y < area.top + EDGE ? -STEP : this.y > area.bottom - EDGE ? STEP : 0;
    if (step) box.scrollTop += step;
    this.look();
    if (this.row?.getAttribute("aria-expanded") === "false" && Date.now() - this.since > OPEN_AFTER) {
      this.since = Number.POSITIVE_INFINITY;
      this.row.querySelector("button")?.click();
    }
  }
}
