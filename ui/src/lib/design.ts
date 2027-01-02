// The table designer: a table as `design.rs` describes it, and the
// commands that read it and write its statements.
import { invoke } from "@tauri-apps/api/core";

export type DefaultValue =
  | { kind: "none" }
  | { kind: "null" }
  | { kind: "text"; value: string }
  | { kind: "expression"; value: string };

export interface ColumnDesign {
  /** Only in the web view: keeps rows apart while names change. */
  uid?: string;
  /** Name as loaded; `null` for a new column. */
  original: string | null;
  name: string;
  dataType: string;
  length: string;
  unsigned: boolean;
  zerofill: boolean;
  charset: string;
  collation: string;
  nullable: boolean;
  default: DefaultValue;
  autoIncrement: boolean;
  onUpdate: string;
  comment: string;
  extra: string;
}

export type IndexKind = "primary" | "unique" | "index" | "fulltext" | "spatial";

export interface IndexColumn {
  name: string;
  length: string;
  descending: boolean;
}

export interface IndexDesign {
  uid?: string;
  original: string | null;
  kind: IndexKind;
  name: string;
  columns: IndexColumn[];
  extra: string;
}

export interface ForeignKeyDesign {
  uid?: string;
  original: string | null;
  name: string;
  columns: string[];
  refDatabase: string;
  refTable: string;
  refColumns: string[];
  onDelete: string;
  onUpdate: string;
}

export interface TableOptions {
  engine: string;
  charset: string;
  collation: string;
  comment: string;
  other: string;
}

export interface TableDesign {
  name: string;
  columns: ColumnDesign[];
  indexes: IndexDesign[];
  foreignKeys: ForeignKeyDesign[];
  options: TableOptions;
  otherDefinitions: string[];
  /** The triggers of the table, which a rebuild makes again (SQLite). */
  triggers?: string[];
}

export interface DesignProblem {
  key: string;
  args: Record<string, string>;
}

export interface DesignPlan {
  statements: string[];
  problems: DesignProblem[];
}

export interface DesignChoices {
  types: string[];
  engines: string | null;
  collations: string | null;
  /** Engines, character sets and unsigned numbers. */
  tableOptions: boolean;
  /** Columns and tables keep a comment. */
  comments: boolean;
  /** What a column that counts by itself is called. */
  counter: string;
  indexKinds: IndexKind[];
  foreignKeyActions: string[];
  /** The columns of a table that is there can change places. */
  movesColumns: boolean;
}

export const designApi = {
  parse: (driver: string, create: string) => invoke<TableDesign | null>("table_design", { driver, create }),
  statements: (driver: string, database: string, original: TableDesign | null, design: TableDesign) =>
    invoke<DesignPlan>("design_statements", { driver, database, original, design }),
  choices: (driver: string) => invoke<DesignChoices>("design_choices", { driver }),
};

let nextUid = 0;
export const uid = () => `u${++nextUid}`;

export function newColumn(): ColumnDesign {
  return {
    uid: uid(),
    original: null,
    name: "",
    dataType: "int",
    length: "",
    unsigned: false,
    zerofill: false,
    charset: "",
    collation: "",
    nullable: true,
    default: { kind: "none" },
    autoIncrement: false,
    onUpdate: "",
    comment: "",
    extra: "",
  };
}

export function newTable(): TableDesign {
  const id = { ...newColumn(), name: "id", nullable: false, autoIncrement: true };
  return {
    name: "",
    columns: [id],
    indexes: [{ uid: uid(), original: null, kind: "primary", name: "", columns: [{ name: "id", length: "", descending: false }], extra: "" }],
    foreignKeys: [],
    options: { engine: "InnoDB", charset: "", collation: "", comment: "", other: "" },
    otherDefinitions: [],
  };
}

/** A design with web-view ids on its rows. */
export function withUids(design: TableDesign): TableDesign {
  return {
    ...design,
    columns: design.columns.map((c) => ({ ...c, uid: uid() })),
    indexes: design.indexes.map((i) => ({ ...i, uid: uid() })),
    foreignKeys: design.foreignKeys.map((k) => ({ ...k, uid: uid() })),
  };
}

/** The design as it goes to Rust, and as it is compared. */
export function plain(design: TableDesign): TableDesign {
  return {
    ...design,
    columns: design.columns.map(({ uid: _, ...c }) => c),
    indexes: design.indexes.map(({ uid: _, ...i }) => i),
    foreignKeys: design.foreignKeys.map(({ uid: _, ...k }) => k),
  };
}

export function sameDesign(a: TableDesign | null, b: TableDesign | null): boolean {
  if (!a || !b) return a === b;
  return JSON.stringify(plain(a)) === JSON.stringify(plain(b));
}
