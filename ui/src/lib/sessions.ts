// The session commands of the Rust side.
import { invoke } from "@tauri-apps/api/core";

import type { ConnId, ObjectKind, Product, RequestId, TlsMode } from "./worker";

/** A saved connection; the names follow `config.toml`. */
export interface Session {
  id: string;
  name: string;
  driver: string;
  host: string;
  port: number;
  user: string;
  /** Opened after connecting; empty for none. */
  database: string;
  tls: boolean;
  tls_verify: boolean;
  save_password: boolean;
  /** One of SESSION_COLORS; missing or empty for none. */
  color?: string;
  /** Only statements that read run. */
  read_only?: boolean;
  /** The folder of the session manager; missing or empty for none. */
  folder?: string;
  /** The SSH server the connection goes through; missing when unused. */
  ssh?: SshSession;
  /** The server product seen at the last connection; missing until then. */
  product?: Product;
  comment?: string;
  /** Ask for the user and password on every connection. */
  prompt_login?: boolean;
  /** Compress the protocol (MariaDB and MySQL). */
  compress?: boolean;
  /** Databases the tree shows, separated by semicolons; empty for all. */
  databases?: string;
  /** A regular expression of databases the tree hides. */
  hide_databases?: string;
  startup_script?: string;
  /** Seconds; 0 or missing for no limit. */
  query_timeout?: number;
  /** Seconds between checks of an idle connection; 0 or missing for none. */
  keepalive?: number;
  client_time_zone?: boolean;
  /** Connections start in manual commit mode. */
  manual_commit?: boolean;
  cleartext_auth?: boolean;
  /** Missing means true: the certificate must fit the host name. */
  tls_verify_host?: boolean;
  /** SQL Server: TLS before everything else (TDS 8.0). */
  tls_strict?: boolean;
  tls_ca?: string;
  tls_cert?: string;
  tls_key?: string;
  log_file?: string;
  log_ddl?: boolean;
  log_dml?: boolean;
  log_reads?: boolean;
}

/** How often a session connected; Unix seconds, 0 when not known. */
export interface SessionStats {
  created: number;
  last_connected: number;
  connected: number;
  failed: number;
}

export type SshAuth = "password" | "key" | "agent";

export interface SshSession {
  enabled: boolean;
  host: string;
  port: number;
  user: string;
  auth: SshAuth;
  key_file?: string;
  /** The trusted fingerprint of the server's key; empty until trusted. */
  host_key?: string;
}

export const NO_SSH: SshSession = { enabled: false, host: "", port: 22, user: "", auth: "password", key_file: "", host_key: "" };

/** Where HeidiSQL keeps its sessions. */
export type HeidiSource = { kind: "registry" } | { kind: "file"; path: string };

/** A session of HeidiSQL; without `session` its database type is not one
 *  SondaSQL has (named in `kind`). */
export interface HeidiFound {
  index: number;
  name: string;
  folder: string;
  session: Session | null;
  kind: string;
  hasPassword: boolean;
}

/** The key an SSH server shows. */
export interface HostKey {
  algorithm: string;
  fingerprint: string;
}

export type SqlSyntax = "mySql" | "postgres" | "sqlite" | "tSql";
export type MaintenanceKindName = "analyze" | "check" | "optimize" | "repair";

/** A database type and what it offers. */
export interface DriverInfo {
  id: string;
  name: string;
  defaultPort: number;
  /** A server, or a file whose path is the session's host. */
  kind: "server" | "file";
  /** Databases have schemas, shown between them and their objects. */
  schemas: boolean;
  objectKinds: ObjectKind[];
  createsDatabases: boolean;
  /** An SQL export can have the privileges on its objects. */
  dumpsPrivileges: boolean;
  syntax: SqlSyntax;
  /** What ends a statement in a script: `;`, or `GO` on a line of its own. */
  statementEnd: string;
  /** A search takes regular expressions. */
  searchRegex: boolean;
  /** A statement of another connection can be stopped alone. */
  killsQueries: boolean;
  users: boolean;
  /** Accounts have a host. */
  hosts: boolean;
  processes: boolean;
  variables: boolean;
  maintenance: MaintenanceKindName[];
  /** Engines, character sets and unsigned numbers. */
  tableOptions: boolean;
}

/** The session form: the port as typed. */
export interface SessionForm {
  session: Session;
  port: string;
  password: string;
  passwordChanged: boolean;
  sshSecret: string;
  sshSecretChanged: boolean;
}

export type FormError =
  | { kind: "invalid"; problems: string[] }
  | { kind: "failed"; message: string };

export interface ConnectionDescription {
  session: Session;
  address: string;
  tls: TlsMode;
}

export const sessionsApi = {
  drivers: () => invoke<DriverInfo[]>("drivers"),
  list: () => invoke<Session[]>("sessions"),
  create: (name: string) => invoke<Session>("new_session", { name }),
  newId: () => invoke<string>("new_session_id"),
  check: (session: Session, port: string) => invoke<Session>("check_session", { session, port }),
  save: (form: SessionForm) => invoke<Session>("save_session", { form }),
  remove: (id: string) => invoke<void>("delete_session", { id }),
  /** Puts the sessions in the order of `ids`; returns them as saved. */
  order: (ids: string[]) => invoke<Session[]>("order_sessions", { ids }),
  /** The sessions when keeping `product` changed them, else `null`. */
  rememberProduct: (id: string, product: Product) => invoke<Session[] | null>("remember_product", { id, product }),
  /** The answer comes as `passwordLoaded` for `id`, or `id-ssh` with `ssh`. */
  loadPassword: (id: string, ssh = false) => invoke<void>("load_password", { id, ssh }),
  sshHostKey: (request: RequestId, host: string, port: number) => invoke<void>("ssh_host_key", { request, host, port }),
  trustSshKey: (id: string, hostKey: string) => invoke<void>("trust_ssh_key", { id, hostKey }),
  pickSshKey: () => invoke<string | null>("pick_ssh_key"),
  heidisqlSessions: (source: HeidiSource) => invoke<HeidiFound[]>("heidisql_sessions", { source }),
  pickHeidisqlFile: () => invoke<string | null>("pick_heidisql_file"),
  importHeidisql: (source: HeidiSource, picks: number[], passwords: boolean) =>
    invoke<Session[]>("import_heidisql", { source, picks, passwords }),
  /** An existing database file, or with `create` a new one. */
  pickDatabaseFile: (create: boolean) => invoke<string | null>("pick_database_file", { create }),
  test: (request: RequestId, form: SessionForm) => invoke<void>("test_session", { request, form }),
  /** `user` replaces the session's, for one that asks for the login. */
  connect: (conn: ConnId, id: string, password: string, sshSecret: string, user: string | null = null) =>
    invoke<ConnectionDescription>("connect_session", { conn, id, password, sshSecret, user }),
  recordConnection: (id: string, ok: boolean) => invoke<void>("record_connection", { id, ok }),
  stats: (id: string) => invoke<SessionStats>("session_stats", { id }),
  defaultLogPath: () => invoke<string>("default_log_path"),
  /** An SQL script or a PEM file to open, or (`log`) a file to write to. */
  pickFile: (kind: "sql" | "pem" | "log") => invoke<string | null>("pick_session_file", { kind }),
};

/** Colors of sessions, as `config.rs` knows them. */
export const SESSION_COLORS = ["red", "orange", "yellow", "green", "blue", "purple"] as const;

/** The background class of a session color. */
export const COLOR_CLASSES: Record<string, string> = {
  red: "bg-red-500",
  orange: "bg-orange-500",
  yellow: "bg-yellow-400",
  green: "bg-green-500",
  blue: "bg-blue-500",
  purple: "bg-purple-500",
};
