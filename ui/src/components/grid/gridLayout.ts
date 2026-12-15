// The order and the hidden columns of a grid, kept for each table by the
// names of its columns.

const PREFIX = "sondasql.columns.";

interface StoredLayout {
  order: string[];
  hidden: string[];
}

/** Columns by their index (as text, the ids of the grid's columns). */
export interface ColumnLayout {
  order: string[];
  hidden: Set<string>;
}

/** The natural order with every column shown. */
export function defaultLayout(count: number): ColumnLayout {
  return { order: Array.from({ length: count }, (_, i) => String(i)), hidden: new Set() };
}

/** The layout kept under `key` for the columns `names`: columns it does not
 *  know come last, names it knows that are gone are left out. */
export function loadLayout(key: string | undefined, names: string[]): ColumnLayout {
  const layout = defaultLayout(names.length);
  if (!key) return layout;
  let stored: StoredLayout | null = null;
  try {
    stored = JSON.parse(localStorage.getItem(PREFIX + key) ?? "null");
  } catch {
    stored = null;
  }
  if (!stored || !Array.isArray(stored.order) || !Array.isArray(stored.hidden)) return layout;
  const id = (name: string) => {
    const index = names.indexOf(name);
    return index < 0 ? null : String(index);
  };
  const known = stored.order.map(id).filter((x): x is string => x !== null);
  const order = [...new Set([...known, ...layout.order])];
  const hidden = new Set(stored.hidden.map(id).filter((x): x is string => x !== null));
  // At least one column stays shown.
  if (hidden.size >= names.length) hidden.clear();
  return { order, hidden };
}

/** Keeps `layout` under `key`; the default layout is not kept. */
export function saveLayout(key: string | undefined, names: string[], layout: ColumnLayout) {
  if (!key) return;
  const natural = layout.order.every((id, i) => id === String(i));
  if (natural && layout.hidden.size === 0) {
    localStorage.removeItem(PREFIX + key);
    return;
  }
  const stored: StoredLayout = {
    order: layout.order.map((id) => names[Number(id)]),
    hidden: [...layout.hidden].map((id) => names[Number(id)]),
  };
  localStorage.setItem(PREFIX + key, JSON.stringify(stored));
}

/** `order` with the column `id` moved before the column `before` (or to
 *  the end with `null`). */
export function moveColumn(order: string[], id: string, before: string | null): string[] {
  const rest = order.filter((x) => x !== id);
  const at = before === null ? rest.length : rest.indexOf(before);
  rest.splice(at < 0 ? rest.length : at, 0, id);
  return rest;
}
