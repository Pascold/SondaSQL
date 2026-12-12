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

export type SqlSyntax = "mySql" | "postgres" | "sqlite";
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
  syntax: SqlSyntax;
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
  connect: (conn: ConnId, id: string, password: string, sshSecret: string) =>
    invoke<ConnectionDescription>("connect_session", { conn, id, password, sshSecret }),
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
