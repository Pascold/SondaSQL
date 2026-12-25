import { useEffect, useRef, useState } from "react";

import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { useI18n } from "@/lib/i18n";
import { tableDatabases, unreadDatabases, useConnections, type Connection } from "@/stores/connections";

/** Chooses a database of `connection` that can hold tables: a schema where
 *  databases have them. The schemas of the session's own database are read
 *  at once, those of another one when it is chosen, as that takes a
 *  connection of its own. */
export function DatabaseSelect({
  connection,
  value,
  onChange,
}: {
  connection: Connection | undefined;
  value: string;
  onChange: (database: string) => void;
}) {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const stay = useRef(false);
  const unread = unreadDatabases(connection);
  const conn = connection?.id;
  const own = connection ? connection.session.database || connection.session.user : "";
  const readOwn = unread.some((d) => d.name === own && d.idle);

  useEffect(() => {
    if (conn !== undefined && readOwn) useConnections.getState().loadSchemas(conn, own);
  }, [conn, own, readOwn]);

  const choose = (name: string) => {
    if (conn !== undefined && unread.some((d) => d.name === name)) {
      stay.current = true;
      useConnections.getState().loadSchemas(conn, name);
    } else {
      onChange(name);
    }
  };

  return (
    <Select
      value={value}
      onValueChange={choose}
      open={open}
      onOpenChange={(next) => {
        // The schemas of the chosen database come into the open list.
        if (!next && stay.current) stay.current = false;
        else setOpen(next);
      }}
    >
      <SelectTrigger className="w-full" aria-label={t("compare.database")} disabled={!connection}>
        <SelectValue placeholder={t("compare.choose")} />
      </SelectTrigger>
      <SelectContent>
        {tableDatabases(connection).map((d) => (
          <SelectItem key={d.name} value={d.name}>
            {d.label}
          </SelectItem>
        ))}
        {unread.map((d) => (
          <SelectItem key={d.name} value={d.name} disabled={d.loading}>
            <span className="text-muted-foreground">{d.name} / …</span>
          </SelectItem>
        ))}
      </SelectContent>
    </Select>
  );
}
