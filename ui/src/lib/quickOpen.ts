// Finding an object by a part of its name, for the quick open window.
import type { DbObject, ObjectKind } from "@/lib/worker";

/** An object of an open connection. */
export interface Place {
  conn: number;
  session: string;
  /** The database, or the namespace of a schema. */
  database: string;
  /** The database as it is shown: `shop`, or `shop / public`. */
  shown: string;
  object: DbObject;
}

const KIND_ORDER: ObjectKind[] = ["table", "view", "procedure", "function", "trigger", "event", "sequence", "type", "extension"];

/** Letters and digits start a word after anything else, or as a capital
 *  after a small letter: `order_items`, `orderItems`. */
function startsWord(name: string, at: number): boolean {
  if (at === 0) return true;
  const before = name[at - 1];
  return !/[\p{L}\p{N}]/u.test(before) || (/\p{Ll}/u.test(before) && /\p{Lu}/u.test(name[at]));
}

/** How well `name` fits one typed word, from 0; `null` if it does not. */
function fit(name: string, word: string): number | null {
  const lower = name.toLowerCase();
  if (lower === word) return 0;
  if (lower.startsWith(word)) return 1;
  let found = -1;
  for (let at = lower.indexOf(word); at >= 0; at = lower.indexOf(word, at + 1)) {
    // Lower case can change the length of a name; then only the text counts.
    if (lower.length === name.length && startsWord(name, at)) return 2;
    found = at;
  }
  if (found >= 0) return 3;
  // `oi` finds `order_items` by the first letters of its words.
  if (word.length > 1 && lower.length === name.length) {
    const initials = [...lower].filter((c, at) => /[\p{L}\p{N}]/u.test(c) && startsWord(name, at)).join("");
    if (initials.startsWith(word)) return 4;
  }
  return null;
}

/** The places whose name fits every word of `text`, the best first. A word
 *  may also be of the database or the session: `shop orders`, and
 *  `shop.orders` is the same. At least one word is of the name. */
export function findPlaces(places: Place[], text: string, current: { conn?: number; database?: string }): Place[] {
  const words = text.toLowerCase().split(/[\s.]+/).filter(Boolean);
  const found: { place: Place; rank: number[] }[] = [];
  for (const place of places) {
    const around = `${place.shown} ${place.session}`.toLowerCase();
    let score = 0;
    let named = words.length === 0;
    let fits = true;
    for (const word of words) {
      const own = fit(place.object.name, word);
      if (own !== null) {
        named = true;
        score += own;
      } else if (around.includes(word)) {
        score += 1;
      } else {
        fits = false;
        break;
      }
    }
    if (!fits || !named) continue;
    const near = place.conn !== current.conn ? 2 : place.database !== current.database ? 1 : 0;
    found.push({ place, rank: [score, near, KIND_ORDER.indexOf(place.object.kind), words.length ? place.object.name.length : 0] });
  }
  found.sort((a, b) => {
    for (let k = 0; k < a.rank.length; k++) {
      if (a.rank[k] !== b.rank[k]) return a.rank[k] - b.rank[k];
    }
    return a.place.object.name.localeCompare(b.place.object.name);
  });
  return found.map((f) => f.place);
}
