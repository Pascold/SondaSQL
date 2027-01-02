// The SQL of the connection a tab belongs to, for the highlighting of the
// editors and viewers inside it.
import { MSSQL, MySQL, PostgreSQL, SQLite, type SQLDialect } from "@codemirror/lang-sql";
import { createContext, useContext, type ReactNode } from "react";

import type { SqlSyntax } from "@/lib/sessions";
import type { ConnId } from "@/lib/worker";
import { useDriver } from "@/stores/drivers";

const DIALECTS: Record<SqlSyntax, SQLDialect> = { mySql: MySQL, postgres: PostgreSQL, sqlite: SQLite, tSql: MSSQL };

const SyntaxContext = createContext<SqlSyntax>("mySql");

/** Editors and viewers inside color the SQL of `conn`'s database. */
export function SyntaxOf({ conn, children }: { conn: ConnId | null; children: ReactNode }) {
  const syntax = useDriver(conn ?? undefined)?.syntax ?? "mySql";
  return <SyntaxContext.Provider value={syntax}>{children}</SyntaxContext.Provider>;
}

/** The CodeMirror dialect of the SQL around. */
export function useDialect(): SQLDialect {
  const syntax = useContext(SyntaxContext);
  return DIALECTS[syntax];
}
