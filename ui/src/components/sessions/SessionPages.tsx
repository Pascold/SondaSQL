// The pages of the session form besides General and SSH tunnel: TLS,
// Advanced and Statistics, and the fields they share with the others.
import { FolderOpen, Loader2 } from "lucide-react";
import { useEffect, useState } from "react";

import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { useI18n } from "@/lib/i18n";
import { sessionsApi, type DriverInfo, type Session, type SessionStats } from "@/lib/sessions";
import { cn } from "@/lib/utils";
import { showError } from "@/stores/app";

export function Field({ id, label, children }: { id: string; label: string; children: React.ReactNode }) {
  return (
    <>
      <Label htmlFor={id}>{label}</Label>
      {children}
    </>
  );
}

export function Hint({ children, error }: { children: React.ReactNode; error?: boolean }) {
  return (
    <>
      <span />
      <p className={cn("-mt-1 text-xs", error ? "text-destructive" : "text-muted-foreground")}>{children}</p>
    </>
  );
}

export function CheckField(props: {
  id: string;
  checked: boolean;
  disabled?: boolean;
  onChange: (checked: boolean) => void;
  label: string;
  hint?: string;
}) {
  return (
    <div className={cn("flex items-start gap-2", props.disabled && "opacity-50")}>
      <Checkbox
        id={props.id}
        className="mt-0.5"
        checked={props.checked}
        disabled={props.disabled}
        onCheckedChange={(value) => props.onChange(value === true)}
      />
      <div className="grid gap-0.5">
        <Label htmlFor={props.id} className="font-normal">
          {props.label}
        </Label>
        {props.hint && <p className="text-xs text-muted-foreground">{props.hint}</p>}
      </div>
    </div>
  );
}

/** A path typed or chosen with the file dialog. */
function FileField(props: {
  id: string;
  label: string;
  value: string;
  kind: "sql" | "pem" | "log";
  disabled?: boolean;
  placeholder?: string;
  /** Shown when the pointer rests on the field, such as a whole path. */
  title?: string;
  onChange: (path: string) => void;
}) {
  const { t } = useI18n();
  return (
    <Field id={props.id} label={props.label}>
      <div className="flex gap-2">
        <Input
          id={props.id}
          className="flex-1 font-mono text-xs"
          disabled={props.disabled}
          placeholder={props.placeholder}
          title={props.value || props.title}
          value={props.value}
          onChange={(e) => props.onChange(e.target.value)}
        />
        <Button
          type="button"
          variant="outline"
          size="sm"
          disabled={props.disabled}
          title={t("sessions.browse")}
          onClick={() => sessionsApi.pickFile(props.kind).then((path) => path && props.onChange(path), showError)}
        >
          <FolderOpen className="size-3.5" />
        </Button>
      </div>
    </Field>
  );
}

/** Whole seconds typed as text; anything else is 0. */
function SecondsField(props: { id: string; label: string; value: number; onChange: (value: number) => void }) {
  const { t } = useI18n();
  return (
    <Field id={props.id} label={props.label}>
      <div className="flex items-center gap-2">
        <Input
          id={props.id}
          className="w-24"
          inputMode="numeric"
          value={props.value ? String(props.value) : ""}
          placeholder="0"
          onChange={(e) => {
            const value = Number(e.target.value.trim());
            props.onChange(Number.isInteger(value) && value > 0 ? Math.min(value, 86400) : 0);
          }}
        />
        <span className="text-xs text-muted-foreground">{t("sessions.seconds")}</span>
      </div>
    </Field>
  );
}

interface PageProps {
  session: Session;
  edit: (change: Partial<Session>) => void;
  driver: DriverInfo | undefined;
}

/** Whether a regular expression typed in the form can be used. */
function validPattern(pattern: string): boolean {
  try {
    new RegExp(pattern);
    return true;
  } catch {
    return false;
  }
}

/** The last three parts of a path, such as `logs/%session/%y-%m-%d.sql`. */
function shortPath(path: string): string {
  const parts = path.split(/[\\/]/);
  const sep = path.includes("\\") ? "\\" : "/";
  return parts.length > 3 ? `…${sep}${parts.slice(-3).join(sep)}` : path;
}

/** Startup script, limits, time zone, hidden databases and the query log. */
export function AdvancedPage({ session, edit, driver }: PageProps) {
  const { t } = useI18n();
  const server = driver?.kind !== "file";
  const mysql = driver?.id === "mysql";
  const [defaultLog, setDefaultLog] = useState("");
  useEffect(() => {
    sessionsApi.defaultLogPath().then(setDefaultLog, () => {});
  }, []);
  const hide = session.hide_databases ?? "";
  // Choosing what to write down fills in the usual file.
  const logKind = (change: Partial<Session>) =>
    edit({ ...change, ...(!session.log_file?.trim() && Object.values(change).some(Boolean) ? { log_file: defaultLog } : {}) });
  return (
    <>
      <FileField
        id="s-startup"
        label={t("sessions.startup_script")}
        kind="sql"
        value={session.startup_script ?? ""}
        placeholder={t("sessions.startup_script_hint")}
        onChange={(startup_script) => edit({ startup_script })}
      />
      <Hint>{t("sessions.startup_script_note")}</Hint>
      <SecondsField
        id="s-timeout"
        label={t("sessions.query_timeout")}
        value={session.query_timeout ?? 0}
        onChange={(query_timeout) => edit({ query_timeout })}
      />
      <Hint>{t("sessions.query_timeout_hint")}</Hint>
      {server && (
        <>
          <SecondsField
            id="s-keepalive"
            label={t("sessions.keepalive")}
            value={session.keepalive ?? 0}
            onChange={(keepalive) => edit({ keepalive })}
          />
          <Hint>{t("sessions.keepalive_hint")}</Hint>
          {driver?.id !== "mssql" && (
            <>
              <span />
              <CheckField
                id="s-time-zone"
                checked={session.client_time_zone ?? false}
                onChange={(client_time_zone) => edit({ client_time_zone })}
                label={t("sessions.client_time_zone")}
                hint={t("sessions.client_time_zone_hint")}
              />
            </>
          )}
          {mysql && (
            <>
              <span />
              <CheckField
                id="s-cleartext"
                checked={session.cleartext_auth ?? false}
                onChange={(cleartext_auth) => edit({ cleartext_auth })}
                label={t("sessions.cleartext_auth")}
                hint={t("sessions.cleartext_auth_hint")}
              />
            </>
          )}
        </>
      )}
      <Field id="s-hide" label={t("sessions.hide_databases")}>
        <Input
          id="s-hide"
          className="font-mono text-xs"
          placeholder={t("sessions.hide_databases_hint")}
          value={hide}
          onChange={(e) => edit({ hide_databases: e.target.value })}
        />
      </Field>
      {hide.trim() && !validPattern(hide.trim()) ? (
        <Hint error>{t("sessions.hide_databases_invalid")}</Hint>
      ) : (
        <Hint>{t("sessions.hide_databases_note")}</Hint>
      )}
      <FileField
        id="s-log"
        label={t("sessions.log_file")}
        kind="log"
        value={session.log_file ?? ""}
        // The usual file is long: its end is shown, the whole of it on hover.
        placeholder={shortPath(defaultLog)}
        title={defaultLog}
        onChange={(log_file) => edit({ log_file })}
      />
      <Hint>{t("sessions.log_file_hint")}</Hint>
      <span />
      <div className="flex flex-wrap gap-x-5 gap-y-2">
        <CheckField id="s-log-ddl" checked={session.log_ddl ?? false} onChange={(log_ddl) => logKind({ log_ddl })} label={t("sessions.log_ddl")} />
        <CheckField id="s-log-dml" checked={session.log_dml ?? false} onChange={(log_dml) => logKind({ log_dml })} label={t("sessions.log_dml")} />
        <CheckField
          id="s-log-reads"
          checked={session.log_reads ?? false}
          onChange={(log_reads) => logKind({ log_reads })}
          label={t("sessions.log_reads")}
        />
      </div>
    </>
  );
}

type Verification = "none" | "ca" | "full";

/** Encryption: whether, how the server's certificate is checked, and
 *  certificates of the session's own. */
export function TlsPage({ session, edit, driver }: PageProps) {
  const { t } = useI18n();
  const tls = session.tls;
  if (driver?.id === "mssql") return <SqlServerTls session={session} edit={edit} />;
  const verification: Verification = !session.tls_verify ? "none" : session.tls_verify_host === false ? "ca" : "full";
  return (
    <>
      <span />
      <CheckField id="s-tls" checked={tls} onChange={(value) => edit({ tls: value })} label={t("sessions.tls_use")} />
      <Field id="s-tls-verify" label={t("sessions.tls_verification")}>
        <Select
          value={verification}
          disabled={!tls}
          onValueChange={(value) =>
            edit({ tls_verify: value !== "none", tls_verify_host: value !== "ca" })
          }
        >
          <SelectTrigger id="s-tls-verify" className="w-full">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {(["full", "ca", "none"] as const).map((value) => (
              <SelectItem key={value} value={value}>
                {t(`sessions.tls_verification_${value}`)}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
      </Field>
      <Hint>{t(`sessions.tls_verification_${verification}_hint`)}</Hint>
      <FileField
        id="s-tls-ca"
        label={t("sessions.tls_ca")}
        kind="pem"
        disabled={!tls}
        value={session.tls_ca ?? ""}
        placeholder={t("sessions.tls_ca_hint")}
        onChange={(tls_ca) => edit({ tls_ca })}
      />
      <FileField
        id="s-tls-cert"
        label={t("sessions.tls_cert")}
        kind="pem"
        disabled={!tls}
        value={session.tls_cert ?? ""}
        placeholder={t("sessions.tls_optional")}
        onChange={(tls_cert) => edit({ tls_cert })}
      />
      <FileField
        id="s-tls-key"
        label={t("sessions.tls_key")}
        kind="pem"
        disabled={!tls}
        value={session.tls_key ?? ""}
        placeholder={t("sessions.tls_optional")}
        onChange={(tls_key) => edit({ tls_key })}
      />
      <Hint>{t("sessions.tls_files_hint")}</Hint>
    </>
  );
}

/** Encryption as SQL Server's own tools name it. */
function SqlServerTls({ session, edit }: Omit<PageProps, "driver">) {
  const { t } = useI18n();
  const mode = !session.tls ? "off" : session.tls_strict ? "strict" : "required";
  return (
    <>
      <Field id="s-encryption" label={t("sessions.encryption")}>
        <Select value={mode} onValueChange={(value) => edit({ tls: value !== "off", tls_strict: value === "strict" })}>
          <SelectTrigger id="s-encryption" className="w-full">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {(["off", "required", "strict"] as const).map((value) => (
              <SelectItem key={value} value={value}>
                {t(`sessions.encryption_${value}`)}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
      </Field>
      <Hint>{t(`sessions.encryption_${mode}_hint`)}</Hint>
      {mode === "required" && (
        <>
          <span />
          <CheckField
            id="s-trust"
            checked={!session.tls_verify}
            onChange={(trust) => edit({ tls_verify: !trust, tls_verify_host: true })}
            label={t("sessions.trust_certificate")}
            hint={t("sessions.trust_certificate_hint")}
          />
        </>
      )}
      {mode !== "off" && (
        <FileField
          id="s-tls-ca"
          label={t("sessions.tls_ca")}
          kind="pem"
          disabled={mode === "required" && !session.tls_verify}
          value={session.tls_ca ?? ""}
          placeholder={t("sessions.tls_ca_hint")}
          onChange={(tls_ca) => edit({ tls_ca })}
        />
      )}
    </>
  );
}

/** When the session was made and how often it connected. */
export function StatsPage({ session, saved }: { session: Session; saved: boolean }) {
  const { t, language } = useI18n();
  const [stats, setStats] = useState<SessionStats | null>(null);
  useEffect(() => {
    setStats(null);
    if (!saved) return;
    let live = true;
    sessionsApi.stats(session.id).then((s) => live && setStats(s), showError);
    return () => {
      live = false;
    };
  }, [session.id, saved]);
  if (!saved) return <Hint>{t("sessions.stats_unsaved")}</Hint>;
  if (!stats) return <Loader2 className="col-span-2 size-4 animate-spin text-muted-foreground" />;
  const when = (seconds: number) => {
    if (!seconds) return t("sessions.stats_unknown");
    const date = new Date(seconds * 1000);
    return `${relative(date, language)} (${date.toLocaleString(language)})`;
  };
  return (
    <>
      <Label>{t("sessions.stats_created")}</Label>
      <span className="text-sm">{when(stats.created)}</span>
      <Label>{t("sessions.stats_last")}</Label>
      <span className="text-sm">{stats.last_connected ? when(stats.last_connected) : t("sessions.stats_never")}</span>
      <Label>{t("sessions.stats_connected")}</Label>
      <span className="text-sm tabular-nums">{stats.connected}</span>
      <Label>{t("sessions.stats_failed")}</Label>
      <span className="text-sm tabular-nums">{stats.failed}</span>
    </>
  );
}

/** "3 days ago" and the like, in `language`. */
function relative(date: Date, language: string): string {
  const seconds = Math.round((date.getTime() - Date.now()) / 1000);
  const format = new Intl.RelativeTimeFormat(language, { numeric: "auto" });
  const units: [Intl.RelativeTimeFormatUnit, number][] = [
    ["year", 31536000],
    ["month", 2592000],
    ["day", 86400],
    ["hour", 3600],
    ["minute", 60],
  ];
  for (const [unit, size] of units) {
    if (Math.abs(seconds) >= size) return format.format(Math.round(seconds / size), unit);
  }
  return format.format(seconds, "second");
}
