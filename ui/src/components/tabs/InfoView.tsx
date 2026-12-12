import { Database, Loader2, Server, Table2 } from "lucide-react";
import { useEffect, type ReactNode } from "react";

import { KIND_KEYS } from "@/components/tree/ObjectTree";
import { useI18n } from "@/lib/i18n";
import { serverLabel, type DbObject, type ObjectKind, type TlsMode } from "@/lib/worker";
import { connectionOf, useConnections, type Connection, type Node } from "@/stores/connections";
import { useDriver } from "@/stores/drivers";

const TLS_KEYS: Record<TlsMode, string> = {
  disabled: "tree.tls_off",
  unverified: "tree.tls_unverified",
  verified: "tree.tls_verified",
  verifiedCa: "tree.tls_verified_ca",
};

/** Details of a server, a database or an object. */
export function InfoView({ node }: { node: Node }) {
  const connection = useConnections((s) => connectionOf(s.list, node.conn));
  if (!connection) return null;
  switch (node.kind) {
    case "server":
      return <ServerInfo connection={connection} />;
    case "database":
      return <DatabaseInfo connection={connection} name={node.database} />;
    case "object":
      return <ObjectInfo connection={connection} database={node.database} object={node.object} />;
  }
}

function ServerInfo({ connection }: { connection: Connection }) {
  const { t } = useI18n();
  const { session, info, databases } = connection;
  // A file (SQLite) has no address, user or encryption.
  const file = useDriver(connection.id)?.kind === "file";
  const count =
    databases.state === "loaded"
      ? String(databases.value.filter((d) => !d.parent).length)
      : databases.state === "failed"
        ? "–"
        : "…";
  return (
    <Page icon={<Server className="size-5 text-primary" />} title={session.name}>
      <Detail label={t("tree.server")}>{serverLabel(info)}</Detail>
      <Detail label={t("tree.version_string")}>{info.versionString}</Detail>
      {file ? (
        <Detail label={t("tree.file")}>{session.host}</Detail>
      ) : (
        <>
          <Detail label={t("tree.address")}>{connection.address}</Detail>
          <Detail label={t("tree.user")}>{session.user}</Detail>
          <Detail label={t("tree.tls")}>{t(TLS_KEYS[connection.tls])}</Detail>
        </>
      )}
      <Detail label={t("tree.databases")}>{count}</Detail>
    </Page>
  );
}

function DatabaseInfo({ connection, name }: { connection: Connection; name: string }) {
  const { t } = useI18n();
  const node = connection.databases.state === "loaded" ? connection.databases.value.find((d) => d.name === name) : undefined;
  const objects = node?.objects;
  // The counts need the objects, which the tree loads only when the node
  // is opened.
  const idle = objects?.state === "idle";
  useEffect(() => {
    if (idle) useConnections.getState().loadObjects(connection.id, name);
  }, [idle, connection.id, name]);
  let body: ReactNode;
  if (objects?.state === "loaded") {
    const count = (kind: ObjectKind) => String(objects.value.filter((o) => o.kind === kind).length);
    body = (
      <>
        <Detail label={t("tree.tables")}>{count("table")}</Detail>
        <Detail label={t("tree.views")}>{count("view")}</Detail>
        <Detail label={t("tree.procedures")}>{count("procedure")}</Detail>
        <Detail label={t("tree.functions")}>{count("function")}</Detail>
        <Detail label={t("tree.triggers")}>{count("trigger")}</Detail>
        <Detail label={t("tree.events")}>{count("event")}</Detail>
      </>
    );
  } else if (objects?.state === "failed") {
    body = <p className="col-span-2 text-destructive">{objects.error}</p>;
  } else {
    body = (
      <p className="col-span-2 flex items-center gap-1.5 text-muted-foreground">
        <Loader2 className="size-3.5 animate-spin" />
        {t("tree.loading")}
      </p>
    );
  }
  return (
    <Page icon={<Database className="size-5 text-muted-foreground" />} title={name}>
      <Detail label={t("tree.server")}>{connection.session.name}</Detail>
      {body}
    </Page>
  );
}

function ObjectInfo(props: { connection: Connection; database: string; object: DbObject }) {
  const { t } = useI18n();
  return (
    <Page icon={<Table2 className="size-5 text-muted-foreground" />} title={props.object.name}>
      <Detail label={t("tree.kind")}>{t(KIND_KEYS[props.object.kind])}</Detail>
      <Detail label={t("tree.database")}>{props.database}</Detail>
      <Detail label={t("tree.server")}>{props.connection.session.name}</Detail>
    </Page>
  );
}

function Page({ icon, title, children }: { icon: ReactNode; title: string; children: ReactNode }) {
  return (
    <div className="h-full overflow-auto p-8">
      <div className="mb-5 flex items-center gap-2.5">
        {icon}
        <h2 className="selectable text-lg font-semibold tracking-tight">{title}</h2>
      </div>
      <dl className="grid max-w-2xl grid-cols-[minmax(9rem,auto)_1fr] gap-x-6 gap-y-2">{children}</dl>
    </div>
  );
}

function Detail({ label, children }: { label: string; children: ReactNode }) {
  return (
    <>
      <dt className="text-muted-foreground">{label}</dt>
      <dd className="selectable min-w-0 break-words">{children}</dd>
    </>
  );
}
