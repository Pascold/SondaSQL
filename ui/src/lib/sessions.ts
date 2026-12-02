// The session commands of the Rust side.
import { invoke } from "@tauri-apps/api/core";

import type { ConnId, RequestId, TlsMode } from "./worker";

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
}

export interface DriverInfo {
  id: string;
  name: string;
  defaultPort: number;
}

/** The session form: the port as typed. */
export interface SessionForm {
  session: Session;
  port: string;
  password: string;
  passwordChanged: boolean;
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
  loadPassword: (id: string) => invoke<void>("load_password", { id }),
  test: (request: RequestId, form: SessionForm) => invoke<void>("test_session", { request, form }),
  connect: (conn: ConnId, id: string, password: string) =>
    invoke<ConnectionDescription>("connect_session", { conn, id, password }),
};
