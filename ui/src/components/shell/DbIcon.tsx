import { Database } from "lucide-react";

import mariadb from "@/assets/devicon/mariadb-original.svg";
import sqlserver from "@/assets/devicon/microsoftsqlserver-plain.svg";
import mysql from "@/assets/devicon/mysql-original.svg";
import postgresql from "@/assets/devicon/postgresql-plain.svg";
import sqlite from "@/assets/devicon/sqlite-plain.svg";
import type { Session } from "@/lib/sessions";
import { cn } from "@/lib/utils";
import type { Product } from "@/lib/worker";

/** The logo and name of each database type. The logos come from Devicon
 *  (MIT, see ATTRIBUTIONS.md) and only tell which database a session is
 *  for; the marks belong to their owners. */
const MARKS: Record<Product, { logo: string; name: string }> = {
  mariadb: { logo: mariadb, name: "MariaDB" },
  mysql: { logo: mysql, name: "MySQL" },
  postgresql: { logo: postgresql, name: "PostgreSQL" },
  sqlite: { logo: sqlite, name: "SQLite" },
  sqlserver: { logo: sqlserver, name: "SQL Server" },
};

/** The products a driver connects to. */
const PRODUCTS: Record<string, Product[]> = {
  mysql: ["mariadb", "mysql"],
  postgres: ["postgresql"],
  sqlite: ["sqlite"],
  mssql: ["sqlserver"],
};

/** The database type of a session: the server it connected to, or what
 *  its driver connects to when that is one type. MariaDB and MySQL share a
 *  driver, so a session that never connected is neither yet. */
export function productOf(session: Pick<Session, "driver" | "product">, connected?: Product): Product | null {
  const products = PRODUCTS[session.driver] ?? [];
  if (connected && products.includes(connected)) return connected;
  if (session.product && products.includes(session.product)) return session.product;
  return products.length === 1 ? products[0] : null;
}

/** The logos of the database types a driver connects to: both MariaDB
 *  and MySQL for their shared driver. The room for two logos is kept, so
 *  the names after them line up. */
export function DriverIcons({ driver }: { driver: string }) {
  return (
    <span className="flex w-9 shrink-0 items-center gap-1">
      {(PRODUCTS[driver] ?? []).map((product) => (
        <DbIcon key={product} product={product} />
      ))}
    </span>
  );
}

/** The logo of the database type, drawn in the color of the text: the
 *  file is a mask over that color, so every logo has one color and follows
 *  the theme. */
export function DbIcon({ product, className }: { product: Product | null; className?: string }) {
  if (!product) return <Database className={cn("size-3.5 shrink-0 text-muted-foreground", className)} />;
  const mark = MARKS[product];
  const mask = `url("${mark.logo}")`;
  return (
    <span
      role="img"
      title={mark.name}
      aria-label={mark.name}
      className={cn("inline-block size-4 shrink-0 bg-current text-foreground/80", className)}
      style={{
        maskImage: mask,
        WebkitMaskImage: mask,
        maskSize: "contain",
        WebkitMaskSize: "contain",
        maskRepeat: "no-repeat",
        WebkitMaskRepeat: "no-repeat",
        maskPosition: "center",
        WebkitMaskPosition: "center",
      }}
    />
  );
}
