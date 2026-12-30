import { useEffect, useMemo } from "react";

import { DatabaseSelect } from "@/components/shell/DatabaseSelect";
import { Label } from "@/components/ui/label";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { useI18n } from "@/lib/i18n";
import { useConnections, type Connection } from "@/stores/connections";

/** Chooses a table of a connection. A table with the name of the file
 *  `like` is chosen at once. */
export function TableSelect({
  connection,
  database,
  table,
  like,
  onChange,
}: {
  connection: Connection | undefined;
  database: string;
  table: string;
  like: string;
  onChange: (database: string, table: string) => void;
}) {
  const { t } = useI18n();
  const conn = connection?.id;
  const objects =
    connection?.databases.state === "loaded" ? connection.databases.value.find((d) => d.name === database)?.objects : undefined;
  const tables = useMemo(
    () => (objects?.state === "loaded" ? objects.value.filter((o) => o.kind === "table").map((o) => o.name) : null),
    [objects],
  );
  useEffect(() => {
    if (conn !== undefined && database) useConnections.getState().loadObjects(conn, database);
  }, [conn, database]);
  useEffect(() => {
    if (table || !tables) return;
    const name = like.replace(/\..*$/, "").toLowerCase();
    const found = tables.find((t) => t.toLowerCase() === name);
    if (found) onChange(database, found);
  }, [tables]);

  return (
    <div className="grid grid-cols-2 gap-4">
      <div className="flex flex-col gap-1">
        <Label className="text-xs text-muted-foreground">{t("compare.database")}</Label>
        <DatabaseSelect connection={connection} value={database} onChange={(name) => name !== database && onChange(name, "")} />
      </div>
      <div className="flex flex-col gap-1">
        <Label className="text-xs text-muted-foreground">{t("compare.table")}</Label>
        <Select value={table} onValueChange={(name) => onChange(database, name)} disabled={!tables}>
          <SelectTrigger className="w-full" aria-label={t("compare.table")}>
            <SelectValue placeholder={t("compare.choose")} />
          </SelectTrigger>
          <SelectContent>
            {tables?.map((name) => (
              <SelectItem key={name} value={name}>
                {name}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
      </div>
    </div>
  );
}
