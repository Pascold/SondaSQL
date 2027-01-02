import {
  CircleAlert,
  CircleX,
  Database,
  Eye,
  EyeOff,
  Globe,
  Loader2,
  Plus,
  RefreshCw,
  RotateCcw,
  Save,
  Search,
  Table2,
  Trash2,
  UserPlus,
  UserRound,
  X,
} from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { SqlViewer } from "@/components/query/SqlViewer";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import {
  adminApi,
  readRows,
  sameScope,
  scopeLabel,
  type Account,
  type Grant,
  type GrantScope,
  type UserDesign,
  type UserPlan,
  type UserTools,
} from "@/lib/admin";
import { useI18n } from "@/lib/i18n";
import { execute } from "@/lib/tools";
import { cn } from "@/lib/utils";
import { connectionOf, useConnections } from "@/stores/connections";
import { useDriver } from "@/stores/drivers";

const accountName = (a: Account) => (a.host ? `${a.user || "''"}@${a.host}` : a.user || "''");
const sameDesign = (a: UserDesign | null, b: UserDesign | null) => JSON.stringify(a) === JSON.stringify(b);

/** The accounts of a server and their privileges: add, change, rename and
 *  drop accounts, grant and revoke privileges globally, on a database or
 *  on a table. Saving shows the statements first. */
export function UsersTab({ conn }: { conn: number }) {
  const { t, tf } = useI18n();
  const connection = useConnections((s) => connectionOf(s.list, conn));
  const driver = connection?.session.driver;
  const end = useDriver(conn)?.statementEnd ?? ";";
  const readOnly = connection?.session.read_only ?? false;
  const [tools, setTools] = useState<UserTools | null | undefined>(undefined);
  const [accounts, setAccounts] = useState<Account[] | null>(null);
  const [listError, setListError] = useState<string | null>(null);
  const [filter, setFilter] = useState("");
  const [selected, setSelected] = useState<Account | null>(null);
  const [original, setOriginal] = useState<UserDesign | null>(null);
  const [draft, setDraft] = useState<UserDesign | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [plan, setPlan] = useState<UserPlan | null>(null);
  const [confirming, setConfirming] = useState<UserPlan | null>(null);
  const [dropping, setDropping] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);

  useEffect(() => {
    if (driver) adminApi.userTools(driver).then(setTools, (e) => setListError(String(e)));
  }, [driver]);

  const loadAccounts = useCallback(async () => {
    if (!tools) return;
    try {
      const read = await readRows(conn, null, tools.listAccounts);
      setAccounts(read.rows.map((row) => ({ user: row[0] ?? "", host: row[1] ?? "" })));
      setListError(null);
    } catch (e) {
      setListError(String(e));
    }
  }, [conn, tools]);
  useEffect(() => {
    loadAccounts();
  }, [loadAccounts]);

  const open = useCallback(
    async (account: Account) => {
      if (!driver) return;
      setSelected(account);
      setLoading(true);
      setError(null);
      setSaveError(null);
      setPlan(null);
      try {
        const statement = await adminApi.grantsStatement(driver, account);
        const read = await readRows(conn, null, statement);
        const design = await adminApi.userDesign(
          driver,
          account,
          read.rows.map((row) => row[0] ?? ""),
        );
        setOriginal(design);
        setDraft(structuredClone(design));
      } catch (e) {
        setError(String(e));
        setOriginal(null);
        setDraft(null);
      } finally {
        setLoading(false);
      }
    },
    [conn, driver],
  );

  const startNew = () => {
    setSelected(null);
    setOriginal(null);
    setError(null);
    setSaveError(null);
    setDraft({ original: null, user: "", host: tools?.hosts === false ? "" : "%", password: null, grants: [], other: [] });
  };

  const dirty = draft !== null && (original === null || !sameDesign(original, draft));
  // What saving would run, a moment after the last change.
  const planTimer = useRef<ReturnType<typeof setTimeout>>(undefined);
  useEffect(() => {
    clearTimeout(planTimer.current);
    if (!driver || !draft || !dirty) {
      setPlan(null);
      return;
    }
    planTimer.current = setTimeout(() => {
      adminApi.userStatements(driver, original, draft).then(setPlan, (e) => setSaveError(String(e)));
    }, 250);
  }, [driver, original, draft, dirty]);

  const edit = (change: Partial<UserDesign>) => {
    setSaveError(null);
    setDraft((d) => (d ? { ...d, ...change } : d));
  };
  const setGrant = (index: number, change: Partial<Grant>) =>
    setDraft((d) => (d ? { ...d, grants: d.grants.map((g, k) => (k === index ? { ...g, ...change } : g)) } : d));

  const askSave = async () => {
    if (!driver || !draft) return;
    try {
      const result = await adminApi.userStatements(driver, original, draft);
      setPlan(result);
      if (result.problems.length === 0) setConfirming(result);
    } catch (e) {
      setSaveError(String(e));
    }
  };

  const save = async () => {
    if (!confirming || !draft) return;
    setSaving(true);
    setSaveError(null);
    try {
      const done = await execute(conn, null, confirming.statements.map((s) => s.run));
      setConfirming(null);
      await loadAccounts();
      const account = { user: draft.user, host: draft.host };
      if (done.error) {
        // What ran before the error stays: read the account again (under
        // its new name, if renaming or creating it ran first).
        if (done.done.length > 0) await open(original?.original && !confirming.statements[0].run.startsWith("RENAME") ? original.original : account);
        setSaveError(done.error);
        return;
      }
      await open(account);
    } catch (e) {
      setSaveError(String(e));
    } finally {
      setSaving(false);
    }
  };

  const askDrop = async () => {
    if (!driver || !original?.original) return;
    try {
      setDropping(await adminApi.dropUser(driver, original.original));
    } catch (e) {
      setSaveError(String(e));
    }
  };
  const drop = async () => {
    if (!dropping) return;
    setSaving(true);
    try {
      const done = await execute(conn, null, [dropping]);
      if (done.error) {
        setSaveError(done.error);
      } else {
        setSelected(null);
        setOriginal(null);
        setDraft(null);
      }
      setDropping(null);
      await loadAccounts();
    } finally {
      setSaving(false);
    }
  };

  if (tools === null) return <p className="p-6 text-sm text-muted-foreground">{t("users.unsupported")}</p>;

  const needle = filter.trim().toLowerCase();
  const shown = (accounts ?? []).filter((a) => !needle || accountName(a).toLowerCase().includes(needle));
  const problems = plan?.problems ?? [];
  const disabled = readOnly || saving;

  return (
    <div className="flex h-full">
      <aside className="flex w-64 shrink-0 flex-col border-r bg-sidebar">
        <div className="flex h-10 shrink-0 items-center gap-1 border-b px-2">
          <div className="relative flex-1">
            <Search className="pointer-events-none absolute top-1/2 left-2 size-3.5 -translate-y-1/2 text-muted-foreground" />
            <Input
              className="h-7 pl-7 text-xs"
              placeholder={t("users.filter")}
              value={filter}
              onChange={(e) => setFilter(e.target.value)}
            />
          </div>
          <Button size="icon" variant="ghost" className="size-7" title={t("menu.refresh")} onClick={loadAccounts}>
            <RefreshCw className="size-3.5" />
          </Button>
          <Button size="icon" variant="ghost" className="size-7" title={t("users.add")} disabled={readOnly} onClick={startNew}>
            <UserPlus className="size-3.5" />
          </Button>
        </div>
        {listError && (
          <p className="selectable border-b px-3 py-2 text-xs break-words text-destructive">{listError}</p>
        )}
        <div className="min-h-0 flex-1 overflow-auto py-1 text-xs">
          {draft && !original && (
            <div className="flex h-7 items-center gap-1.5 bg-sidebar-accent px-3 text-sidebar-accent-foreground">
              <UserPlus className="size-3.5 shrink-0 text-primary" />
              <span className="truncate italic">{draft.user ? accountName(draft) : t("users.new_account")}</span>
            </div>
          )}
          {accounts === null && !listError ? (
            <Loader2 className="m-3 size-4 animate-spin text-muted-foreground" />
          ) : (
            shown.map((account) => {
              const active = selected !== null && accountName(selected) === accountName(account) && original !== null;
              return (
                <button
                  key={accountName(account)}
                  type="button"
                  onClick={() => open(account)}
                  className={cn(
                    "flex h-7 w-full items-center gap-1.5 px-3 text-left",
                    active ? "bg-sidebar-accent text-sidebar-accent-foreground" : "hover:bg-sidebar-accent/50",
                  )}
                >
                  <UserRound className="size-3.5 shrink-0 text-muted-foreground" />
                  <span className="truncate">{account.user || "''"}</span>
                  {(tools?.hosts ?? true) && (
                    <span className="ml-auto truncate pl-2 text-[11px] text-muted-foreground">@{account.host}</span>
                  )}
                </button>
              );
            })
          )}
        </div>
        {accounts && (
          <p className="shrink-0 border-t px-3 py-1 text-[11px] text-muted-foreground">
            {tf("users.count", { count: accounts.length })}
          </p>
        )}
      </aside>

      <main className="flex min-w-0 flex-1 flex-col">
        {!draft ? (
          <div className="grid h-full place-items-center p-6 text-center text-sm text-muted-foreground">
            {loading ? <Loader2 className="size-5 animate-spin" /> : error ? <span className="text-destructive">{error}</span> : t("users.pick")}
          </div>
        ) : (
          <>
            <div className="flex h-11 shrink-0 items-center gap-2 border-b px-3">
              <UserRound className="size-4 text-primary" />
              <span className="truncate font-medium">
                {original?.original ? accountName(original.original) : t("users.new_account")}
              </span>
              {loading && <Loader2 className="size-3.5 animate-spin text-muted-foreground" />}
              <div className="ml-auto flex items-center gap-2">
                {readOnly && <span className="text-xs text-muted-foreground">{t("design.read_only")}</span>}
                {original?.original && (
                  <Button size="sm" variant="ghost" className="h-7 gap-1.5 text-destructive" disabled={disabled} onClick={askDrop}>
                    <Trash2 className="size-3.5" />
                    {t("users.drop")}
                  </Button>
                )}
                {dirty && !readOnly && (
                  <Button
                    size="sm"
                    variant="ghost"
                    className="h-7 gap-1.5"
                    disabled={saving}
                    onClick={() => (original ? setDraft(structuredClone(original)) : setDraft(null))}
                  >
                    <RotateCcw className="size-3.5" />
                    {t("design.discard")}
                  </Button>
                )}
                <Button size="sm" className="h-7 gap-1.5" disabled={!dirty || disabled} onClick={askSave}>
                  {saving ? <Loader2 className="size-3.5 animate-spin" /> : <Save className="size-3.5" />}
                  {original ? t("design.save") : t("design.create")}
                </Button>
              </div>
            </div>

            {(saveError || (problems.length > 0 && dirty)) && (
              <div className="selectable shrink-0 space-y-0.5 border-b bg-destructive/5 px-3 py-1.5 text-xs text-destructive">
                {saveError && (
                  <p className="flex items-start gap-1.5 break-all">
                    <CircleX className="mt-px size-3.5 shrink-0" />
                    {saveError}
                  </p>
                )}
                {problems.map((p, k) => (
                  <p key={k} className="flex items-start gap-1.5">
                    <CircleAlert className="mt-px size-3.5 shrink-0" />
                    {tf(p.key, p.args)}
                  </p>
                ))}
              </div>
            )}

            <div className="min-h-0 flex-1 overflow-auto">
              <AccountFields draft={draft} isNew={original === null} disabled={disabled} edit={edit} hosts={tools?.hosts ?? true} />
              <div className="space-y-3 px-4 pb-6">
                <div className="flex items-center gap-2 pt-2">
                  <h3 className="text-sm font-medium">{t("users.privileges")}</h3>
                  <span className="text-xs text-muted-foreground">{t("users.privileges_hint")}</span>
                </div>
                {draft.grants.length === 0 && <p className="text-xs text-muted-foreground">{t("users.no_grants")}</p>}
                {draft.grants.map((grant, k) => (
                  <GrantCard
                    key={scopeLabel(grant.scope) + grant.scope.level}
                    grant={grant}
                    known={
                      !tools
                        ? []
                        : grant.scope.level === "database" && grant.scope.database.includes(".")
                          ? tools.schema
                          : tools[grant.scope.level]
                    }
                    disabled={disabled}
                    onChange={(change) => setGrant(k, change)}
                    onRemove={() => edit({ grants: draft.grants.filter((_, i) => i !== k) })}
                  />
                ))}
                {!disabled && (
                  <AddScope
                    conn={conn}
                    taken={draft.grants.map((g) => g.scope)}
                    onAdd={(scope) => edit({ grants: [...draft.grants, { scope, privileges: [], grantOption: false, kept: [] }] })}
                  />
                )}
                {draft.other.length > 0 && (
                  <div className="rounded-md border p-3">
                    <p className="mb-1.5 text-xs font-medium">{t("users.other_grants")}</p>
                    <div className="selectable space-y-1 font-mono text-[11px] break-all text-muted-foreground">
                      {draft.other.map((line) => (
                        <p key={line}>{line}</p>
                      ))}
                    </div>
                  </div>
                )}
              </div>
            </div>
          </>
        )}
      </main>

      <Dialog open={confirming !== null} onOpenChange={(value) => !value && !saving && setConfirming(null)}>
        <DialogContent className="sm:max-w-3xl" showCloseButton={!saving}>
          <DialogHeader>
            <DialogTitle>
              {original?.original
                ? tf("users.confirm_title", { account: accountName(original.original) })
                : t("users.confirm_create")}
            </DialogTitle>
            <DialogDescription>{t("users.confirm_text")}</DialogDescription>
          </DialogHeader>
          <div className="h-72 overflow-hidden rounded-md border">
            <SqlViewer text={(confirming?.statements ?? []).map((s) => `${s.shown}${end}`).join("\n")} />
          </div>
          <div className="flex justify-end gap-2">
            <Button variant="outline" onClick={() => setConfirming(null)} disabled={saving}>
              {t("common.cancel")}
            </Button>
            <Button
              variant={(confirming?.statements ?? []).some((s) => /^(REVOKE|DROP)\b/i.test(s.run)) ? "destructive" : "default"}
              onClick={save}
              disabled={saving}
            >
              {saving && <Loader2 className="size-4 animate-spin" />}
              {t("design.run")}
            </Button>
          </div>
        </DialogContent>
      </Dialog>

      <Dialog open={dropping !== null} onOpenChange={(value) => !value && !saving && setDropping(null)}>
        <DialogContent className="sm:max-w-lg" showCloseButton={!saving}>
          <DialogHeader>
            <DialogTitle>{tf("users.drop_title", { account: original?.original ? accountName(original.original) : "" })}</DialogTitle>
            <DialogDescription>{t("users.drop_text")}</DialogDescription>
          </DialogHeader>
          <div className="h-12 overflow-hidden rounded-md border">
            <SqlViewer text={dropping ?? ""} />
          </div>
          <div className="flex justify-end gap-2">
            <Button variant="outline" onClick={() => setDropping(null)} disabled={saving}>
              {t("common.cancel")}
            </Button>
            <Button variant="destructive" onClick={drop} disabled={saving}>
              {saving && <Loader2 className="size-4 animate-spin" />}
              {t("users.drop")}
            </Button>
          </div>
        </DialogContent>
      </Dialog>
    </div>
  );
}

function AccountFields(props: {
  draft: UserDesign;
  isNew: boolean;
  disabled: boolean;
  edit: (change: Partial<UserDesign>) => void;
  /** Accounts have a host. */
  hosts: boolean;
}) {
  const { draft, isNew, disabled, edit, hosts } = props;
  const { t } = useI18n();
  const [visible, setVisible] = useState(false);
  return (
    <div className="grid max-w-3xl grid-cols-[9rem_1fr] items-center gap-x-4 gap-y-2.5 p-4 text-sm">
      <datalist id="users-hosts">
        {["%", "localhost", "127.0.0.1", "::1"].map((host) => (
          <option key={host} value={host} />
        ))}
      </datalist>
      <label className="text-xs text-muted-foreground" htmlFor="users-user">
        {t("users.user")}
      </label>
      <Input
        id="users-user"
        className="h-8 w-72 font-mono text-xs"
        value={draft.user}
        disabled={disabled}
        autoFocus={isNew}
        spellCheck={false}
        autoComplete="off"
        onChange={(e) => edit({ user: e.target.value })}
      />
      {hosts && (
      <>
      <label className="text-xs text-muted-foreground" htmlFor="users-host">
        {t("users.host")}
      </label>
      <div className="flex items-center gap-3">
        <Input
          id="users-host"
          className="h-8 w-72 font-mono text-xs"
          list="users-hosts"
          value={draft.host}
          disabled={disabled}
          spellCheck={false}
          autoComplete="off"
          onChange={(e) => edit({ host: e.target.value })}
        />
        <span className="text-xs text-muted-foreground">{t("users.host_hint")}</span>
      </div>
      </>
      )}
      <label className="text-xs text-muted-foreground" htmlFor="users-password">
        {t("users.password")}
      </label>
      <div className="flex items-center gap-2">
        <div className="relative w-72">
          <Input
            id="users-password"
            type={visible ? "text" : "password"}
            className="h-8 pr-8 text-xs"
            value={draft.password ?? ""}
            disabled={disabled}
            autoComplete="new-password"
            placeholder={isNew ? t("users.password_none") : t("users.password_keep")}
            onChange={(e) => edit({ password: e.target.value === "" ? null : e.target.value })}
          />
          <button
            type="button"
            tabIndex={-1}
            className="absolute top-1/2 right-2 -translate-y-1/2 text-muted-foreground hover:text-foreground"
            onClick={() => setVisible((v) => !v)}
          >
            {visible ? <EyeOff className="size-3.5" /> : <Eye className="size-3.5" />}
          </button>
        </div>
        {!isNew && draft.password !== null && <span className="text-xs text-primary">{t("users.password_changes")}</span>}
      </div>
    </div>
  );
}

const SCOPE_ICONS = {
  global: <Globe className="size-3.5 text-primary" />,
  database: <Database className="size-3.5 text-muted-foreground" />,
  table: <Table2 className="size-3.5 text-muted-foreground" />,
};

/** The privileges on one scope as check boxes. */
function GrantCard(props: {
  grant: Grant;
  known: string[];
  disabled: boolean;
  onChange: (change: Partial<Grant>) => void;
  onRemove: () => void;
}) {
  const { grant, known, disabled, onChange, onRemove } = props;
  const { t, tf } = useI18n();
  const has = new Set(grant.privileges);
  const toggle = (privilege: string, on: boolean) =>
    onChange({
      privileges: on ? known.filter((p) => has.has(p) || p === privilege) : grant.privileges.filter((p) => p !== privilege),
    });
  const title =
    grant.scope.level === "global"
      ? t("users.scope_global")
      : grant.scope.level === "database"
        ? tf("users.scope_database", { database: grant.scope.database })
        : tf("users.scope_table", { table: `${grant.scope.database}.${grant.scope.table}` });
  return (
    <div className="rounded-md border">
      <div className="flex flex-wrap items-center gap-2 border-b bg-sidebar px-3 py-1.5 text-xs">
        {SCOPE_ICONS[grant.scope.level]}
        <span className="font-medium">{title}</span>
        <span className="text-muted-foreground tabular-nums">
          {tf("users.chosen", { count: grant.privileges.length, total: known.length })}
        </span>
        <div className="ml-auto flex items-center gap-3">
          <button type="button" className="text-primary hover:underline disabled:opacity-50" disabled={disabled} onClick={() => onChange({ privileges: [...known] })}>
            {t("maintenance.all")}
          </button>
          <button type="button" className="text-primary hover:underline disabled:opacity-50" disabled={disabled} onClick={() => onChange({ privileges: [] })}>
            {t("maintenance.none")}
          </button>
          <label className="flex items-center gap-1.5">
            <Checkbox checked={grant.grantOption} disabled={disabled} onCheckedChange={(v) => onChange({ grantOption: v === true })} />
            {t("users.grant_option")}
          </label>
          <Button size="icon" variant="ghost" className="size-6" title={t("users.remove_scope")} disabled={disabled} onClick={onRemove}>
            <X className="size-3.5" />
          </Button>
        </div>
      </div>
      <div className="grid grid-cols-[repeat(auto-fill,minmax(12rem,1fr))] gap-x-4 gap-y-1 p-3">
        {known.map((privilege) => (
          <label key={privilege} className="flex items-center gap-2 text-xs">
            <Checkbox checked={has.has(privilege)} disabled={disabled} onCheckedChange={(v) => toggle(privilege, v === true)} />
            <span className="font-mono">{privilege}</span>
          </label>
        ))}
      </div>
      {grant.kept.length > 0 && (
        <p className="selectable border-t px-3 py-1.5 text-[11px] text-muted-foreground">
          {t("users.kept")} <span className="font-mono">{grant.kept.join(", ")}</span>
        </p>
      )}
    </div>
  );
}

/** Picks a scope that has no grant yet. */
function AddScope({ conn, taken, onAdd }: { conn: number; taken: GrantScope[]; onAdd: (scope: GrantScope) => void }) {
  const { t } = useI18n();
  const [level, setLevel] = useState<GrantScope["level"]>("database");
  const [database, setDatabase] = useState("");
  const [table, setTable] = useState("");
  const connection = useConnections((s) => connectionOf(s.list, conn));
  const databases = connection?.databases.state === "loaded" ? connection.databases.value : [];
  const objects = databases.find((d) => d.name === database)?.objects;
  const tables = useMemo(
    () => (objects?.state === "loaded" ? objects.value.filter((o) => o.kind === "table").map((o) => o.name) : []),
    [objects],
  );
  const idle = level === "table" && objects?.state === "idle";
  useEffect(() => {
    if (idle && database) useConnections.getState().loadObjects(conn, database);
  }, [idle, conn, database]);

  const scope: GrantScope | null =
    level === "global"
      ? { level }
      : level === "database"
        ? database
          ? { level, database }
          : null
        : database && table
          ? { level, database, table }
          : null;
  const exists = scope !== null && taken.some((s) => sameScope(s, scope));

  return (
    <div className="flex flex-wrap items-center gap-2 rounded-md border border-dashed px-3 py-2 text-xs">
      <span className="text-muted-foreground">{t("users.add_scope")}</span>
      <Select value={level} onValueChange={(value) => setLevel(value as GrantScope["level"])}>
        <SelectTrigger size="sm" className="h-7 w-40 text-xs">
          <SelectValue />
        </SelectTrigger>
        <SelectContent>
          {(["global", "database", "table"] as const).map((value) => (
            <SelectItem key={value} value={value} className="text-xs">
              {t(`users.level_${value}`)}
            </SelectItem>
          ))}
        </SelectContent>
      </Select>
      {level !== "global" && (
        <Select
          value={database || undefined}
          onValueChange={(value) => {
            setDatabase(value);
            setTable("");
          }}
        >
          <SelectTrigger size="sm" className="h-7 w-48 text-xs">
            <SelectValue placeholder={t("users.pick_database")} />
          </SelectTrigger>
          <SelectContent>
            {databases.map((d) => (
              <SelectItem key={d.name} value={d.name} className="text-xs">
                {d.name}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
      )}
      {level === "table" && (
        <Select value={table || undefined} disabled={!database} onValueChange={setTable}>
          <SelectTrigger size="sm" className="h-7 w-48 text-xs">
            <SelectValue placeholder={t("users.pick_table")} />
          </SelectTrigger>
          <SelectContent>
            {tables.map((name) => (
              <SelectItem key={name} value={name} className="text-xs">
                {name}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
      )}
      <Button size="sm" variant="outline" className="h-7 gap-1.5" disabled={!scope || exists} onClick={() => scope && onAdd(scope)}>
        <Plus className="size-3.5" />
        {t("users.add_scope_button")}
      </Button>
      {exists && <span className="text-muted-foreground">{t("users.scope_exists")}</span>}
    </div>
  );
}
