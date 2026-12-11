import { Database } from "lucide-react";

import type { Session } from "@/lib/sessions";
import { cn } from "@/lib/utils";
import type { Product } from "@/lib/worker";

/** The letters and color of each database type. */
const MARKS: Record<Product, { letters: string; name: string; className: string }> = {
  mariadb: { letters: "Ma", name: "MariaDB", className: "bg-[#c0765a]" },
  mysql: { letters: "My", name: "MySQL", className: "bg-[#00758f]" },
  postgresql: { letters: "Pg", name: "PostgreSQL", className: "bg-[#336791]" },
  sqlite: { letters: "SL", name: "SQLite", className: "bg-[#0f80cc]" },
};

/** The products a driver connects to. */
const PRODUCTS: Record<string, Product[]> = {
  mysql: ["mariadb", "mysql"],
  postgres: ["postgresql"],
  sqlite: ["sqlite"],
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

/** A small mark of the database type, such as "Pg" for PostgreSQL. */
export function DbIcon({ product, className }: { product: Product | null; className?: string }) {
  if (!product) return <Database className={cn("size-3.5 shrink-0 text-muted-foreground", className)} />;
  const mark = MARKS[product];
  return (
    <span
      title={mark.name}
      aria-label={mark.name}
      className={cn(
        "grid h-3.5 w-4 shrink-0 place-items-center rounded-[3px] text-[8px] leading-none font-bold tracking-tight text-white select-none",
        mark.className,
        className,
      )}
    >
      {mark.letters}
    </span>
  );
}
