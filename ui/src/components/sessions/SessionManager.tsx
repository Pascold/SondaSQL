import {
  ArrowDown,
  ArrowUp,
  ChevronRight,
  CircleCheck,
  CircleX,
  Copy,
  Eye,
  EyeOff,
  Folder,
  FolderOpen,
  Import,
  BarChart3,
  KeyRound,
  Loader2,
  Lock,
  Plug,
  Plus,
  Search,
  Trash2,
  Wrench,
  X,
} from "lucide-react";
import { Fragment, useCallback, useEffect, useRef, useState } from "react";

import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { Button } from "@/components/ui/button";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuTrigger,
} from "@/components/ui/context-menu";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { useI18n } from "@/lib/i18n";
import {
  COLOR_CLASSES,
  NO_SSH,
  SESSION_COLORS,
  sessionsApi,
  type DriverInfo,
  type FormError,
  type HostKey,
  type Session,
  type SessionForm,
  type SshAuth,
  type SshSession,
} from "@/lib/sessions";
import { cn } from "@/lib/utils";
import { DbIcon, DriverIcons, productOf } from "@/components/shell/DbIcon";
import { SessionMark } from "@/components/shell/SessionMark";
import { HeidiImportDialog } from "@/components/sessions/HeidiImportDialog";
import { AdvancedPage, CheckField, Field, Hint, StatsPage, TlsPage } from "@/components/sessions/SessionPages";
import { onWorkerEvent, requestId, serverLabel, type RequestId, type Result, type ServerInfo } from "@/lib/worker";
import { showError, useApp } from "@/stores/app";
import { useConnections } from "@/stores/connections";

type PasswordState = { state: "ready" } | { state: "loading" } | { state: "failed"; error: string };

interface Draft {
  session: Session;
  /** Kept as text while typing; checked by the Rust side. */
  port: string;
  password: string;
  passwordState: PasswordState;
  passwordChanged: boolean;
  /** The SSH password or the passphrase of the SSH key. */
  sshSecret: string;
  sshSecretState: PasswordState;
  sshSecretChanged: boolean;
  /** The saved version; `null` for a session that was never saved. */
  original: Session | null;
}

/** What to do once unsaved changes are saved or discarded. */
type Pending = { kind: "select"; id: string } | { kind: "new" } | { kind: "close" };

type TestState =
  | { state: "idle" }
  | { state: "running"; request: RequestId }
  | { state: "done"; result: Result<ServerInfo> };

/** The checked draft: the session as it would be saved, or the problems. */
type Checked = { ok: Session } | { problems: string[] };

/** An SSH server key waiting for the user to trust it or not. */
type HostKeyQuestion = { address: string; key: HostKey; answer: (trusted: boolean) => void };

type Page = "general" | "ssh" | "tls" | "advanced" | "stats";

/** The page of the form a problem is shown on. */
const pageOf = (key: string): Page =>
  key.startsWith("sessions.problem_ssh_") ? "ssh" : key.startsWith("sessions.problem_tls_") ? "tls" : "general";

const PAGE_KEYS: Record<Page, string> = {
  general: "sessions.page_general",
  ssh: "sessions.page_ssh",
  tls: "sessions.page_tls",
  advanced: "sessions.page_advanced",
  stats: "sessions.page_stats",
};

const PAGE_ICONS: Record<Page, React.ReactNode> = {
  general: null,
  ssh: <KeyRound className="size-3.5" />,
  tls: <Lock className="size-3.5" />,
  advanced: <Wrench className="size-3.5" />,
  stats: <BarChart3 className="size-3.5" />,
};

/** The user and password typed for a session that asks for them. */
type Login = { user: string; password: string };

/** The SSH secret is asked for and kept. */
const hasSshSecret = (ssh: SshSession | undefined) => !!ssh?.enabled && ssh.auth !== "agent";

function draftOf(session: Session, original: Session | null): Draft {
  return {
    session,
    port: String(session.port),
    password: "",
    passwordState: { state: "ready" },
    passwordChanged: false,
    sshSecret: "",
    sshSecretState: { state: "ready" },
    sshSecretChanged: false,
    original,
  };
}

function formOf(draft: Draft): SessionForm {
  return {
    session: draft.session,
    port: draft.port,
    password: draft.password,
    passwordChanged: draft.passwordChanged,
    sshSecret: draft.sshSecret,
    sshSecretChanged: draft.sshSecretChanged,
  };
}

/** A check of the Rust side, and the session it was made for. */
interface CheckState {
  id: string;
  original: Session | null;
  checked: Checked | null;
}

/** Whether the form differs from the saved session. Without a check of
 *  this session yet (one was just selected), the form is compared as it
 *  is, so a fresh session does not look changed for a moment. */
function isDirty(draft: Draft, checked: Checked | null): boolean {
  if (!draft.original || draft.passwordChanged || draft.sshSecretChanged) return true;
  if (!checked) {
    return draft.port !== String(draft.original.port) || JSON.stringify(draft.session) !== JSON.stringify(draft.original);
  }
  if (!("ok" in checked)) return true;
  return JSON.stringify(checked.ok) !== JSON.stringify(draft.original);
}

const CLOSED_FOLDERS_KEY = "sondasql.sessionFolders.closed";

/** The folders closed in the list, kept by the web view. */
function loadClosedFolders(): Set<string> {
  try {
    const saved = JSON.parse(localStorage.getItem(CLOSED_FOLDERS_KEY) ?? "[]");
    return new Set(Array.isArray(saved) ? saved.filter((f) => typeof f === "string") : []);
  } catch {
    return new Set();
  }
}

/** The folder of a session, empty for none. */
const folderOf = (session: Session) => session.folder?.trim() ?? "";

/** Whether a session matches the search `text`: by name, folder, host,
 *  user or database. */
function matches(session: Session, text: string): boolean {
  const words = text.toLowerCase().split(/\s+/).filter(Boolean);
  const haystack = [session.name, session.folder ?? "", session.host, session.user, session.database]
    .join("\n")
    .toLowerCase();
  return words.every((word) => haystack.includes(word));
}

/** A session being dragged in the list, from where the pointer went down. */
interface Drag {
  id: string;
  folder: string;
  y: number;
  active: boolean;
}

/** Where a dragged session goes: before or after the session `id`. */
interface DropAt {
  id: string;
  after: boolean;
}

/** Sessions without a folder first, then each folder by name; the order
 *  of the sessions stays. */
function groupByFolder(sessions: Session[]): [string, Session[]][] {
  const groups = new Map<string, Session[]>([["", []]]);
  for (const session of sessions) {
    const folder = session.folder?.trim() ?? "";
    groups.set(folder, [...(groups.get(folder) ?? []), session]);
  }
  return [...groups].sort(([a], [b]) => (a === "" ? -1 : b === "" ? 1 : a.localeCompare(b)));
}

export function SessionManager() {
  const { t, tf } = useI18n();
  const open = useApp((s) => s.sessionManagerOpen);
  const setOpen = useApp((s) => s.setSessionManagerOpen);
  const connect = useConnections((s) => s.connect);
  const connecting = useConnections((s) => s.connecting !== null);
  const connectError = useConnections((s) => s.connectError);

  const [sessions, setSessions] = useState<Session[]>([]);
  const [drivers, setDrivers] = useState<DriverInfo[]>([]);
  const [draft, setDraft] = useState<Draft | null>(null);
  const [checkState, setCheckState] = useState<CheckState | null>(null);
  // A check of another session (the one selected before) does not count.
  const checked =
    checkState && draft && checkState.id === draft.session.id && checkState.original === draft.original ? checkState.checked : null;
  const [pending, setPending] = useState<Pending | null>(null);
  const [deleteAsked, setDeleteAsked] = useState(false);
  const [test, setTest] = useState<TestState>({ state: "idle" });
  const [showPassword, setShowPassword] = useState(false);
  const [showSshSecret, setShowSshSecret] = useState(false);
  const [heidiOpen, setHeidiOpen] = useState(false);
  const [page, setPage] = useState<Page>("general");
  // A session that asks for the login: what is typed, and who waits.
  const [loginAsk, setLoginAsk] = useState<(Login & { answer: (login: Login | null) => void }) | null>(null);
  const askLogin = (user: string) =>
    new Promise<Login | null>((answer) => setLoginAsk({ user, password: "", answer }));
  const [hostKeyQuestion, setHostKeyQuestion] = useState<HostKeyQuestion | null>(null);
  /** Requests for SSH server keys and who waits for the answer. */
  const hostKeyRequests = useRef(new Map<RequestId, (result: Result<HostKey>) => void>());
  const [failure, setFailure] = useState<string | null>(null);
  const [closedFolders, setClosedFolders] = useState<Set<string>>(loadClosedFolders);
  const [query, setQuery] = useState("");
  // Dragging a session to another place in its folder.
  const drag = useRef<Drag | null>(null);
  const dropAt = useRef<DropAt | null>(null);
  const dragged = useRef(false);
  const [dragging, setDragging] = useState<string | null>(null);
  const [dropTarget, setDropTarget] = useState<DropAt | null>(null);
  const draftRef = useRef(draft);
  draftRef.current = draft;

  const dirty = draft !== null && isDirty(draft, checked);

  const selectSession = useCallback((session: Session) => {
    const next = draftOf(session, session);
    if (session.save_password) {
      next.passwordState = { state: "loading" };
      sessionsApi.loadPassword(session.id).catch((error) => {
        setDraft((d) => (d?.session.id === session.id ? { ...d, passwordState: { state: "failed", error: String(error) } } : d));
      });
    }
    if (session.save_password && hasSshSecret(session.ssh)) {
      next.sshSecretState = { state: "loading" };
      sessionsApi.loadPassword(session.id, true).catch((error) => {
        setDraft((d) => (d?.session.id === session.id ? { ...d, sshSecretState: { state: "failed", error: String(error) } } : d));
      });
    }
    setDraft(next);
    setTest({ state: "idle" });
    setFailure(null);
    setShowPassword(false);
    setShowSshSecret(false);
    useConnections.setState({ connectError: null });
  }, []);

  // Loads the list when the window opens and selects the first session.
  useEffect(() => {
    if (!open) return;
    Promise.all([sessionsApi.list(), sessionsApi.drivers()]).then(([list, drivers]) => {
      setSessions(list);
      setDrivers(drivers);
      if (!draftRef.current && list[0]) selectSession(list[0]);
    }, showError);
  }, [open, selectSession]);

  // Answers of the worker for this window.
  useEffect(
    () =>
      onWorkerEvent((event) => {
        if (event.type === "passwordLoaded") {
          setDraft((d) => {
            if (!d) return d;
            if (event.session === `${d.session.id}-ssh`) {
              if (d.sshSecretState.state !== "loading") return d;
              if ("Err" in event.result) return { ...d, sshSecretState: { state: "failed", error: event.result.Err } };
              return { ...d, sshSecret: event.result.Ok ?? "", sshSecretState: { state: "ready" } };
            }
            if (d.session.id !== event.session || d.passwordState.state !== "loading") return d;
            if ("Err" in event.result) return { ...d, passwordState: { state: "failed", error: event.result.Err } };
            return { ...d, password: event.result.Ok ?? "", passwordState: { state: "ready" } };
          });
        } else if (event.type === "sshHostKey") {
          const answer = hostKeyRequests.current.get(event.request);
          hostKeyRequests.current.delete(event.request);
          answer?.(event.result);
        } else if (event.type === "connectionTested") {
          setTest((test) =>
            test.state === "running" && test.request === event.request ? { state: "done", result: event.result } : test,
          );
        }
      }),
    [],
  );

  // The Rust side checks every change, so the form shows what is wrong.
  useEffect(() => {
    if (!draft) {
      setCheckState(null);
      return;
    }
    let current = true;
    const of = { id: draft.session.id, original: draft.original };
    sessionsApi.check(draft.session, draft.port).then(
      (ok) => current && setCheckState({ ...of, checked: { ok } }),
      (error: FormError) =>
        current && setCheckState({ ...of, checked: error.kind === "invalid" ? { problems: error.problems } : null }),
    );
    return () => {
      current = false;
    };
  }, [draft]);

  const edit = (change: Partial<Session>) =>
    setDraft((d) => (d ? { ...d, session: { ...d.session, ...change } } : d));

  /** Another SSH server needs its key trusted again. */
  const editSsh = (change: Partial<SshSession>) =>
    setDraft((d) => {
      if (!d) return d;
      const ssh = { ...NO_SSH, ...d.session.ssh, ...change };
      const before = d.session.ssh;
      if (before && (ssh.host.trim() !== before.host.trim() || ssh.port !== before.port)) ssh.host_key = "";
      return { ...d, session: { ...d.session, ssh } };
    });

  /** Makes sure the user trusts the key of the SSH server before the
   *  session connects through it. The draft to go on with, or `null`. */
  const trustHostKey = async (current: Draft): Promise<Draft | null> => {
    const ssh = current.session.ssh;
    if (!ssh?.enabled || ssh.host_key) return current;
    const request = requestId();
    const result = await new Promise<Result<HostKey>>((resolve) => {
      hostKeyRequests.current.set(request, resolve);
      sessionsApi.sshHostKey(request, ssh.host, ssh.port).catch((error) => {
        hostKeyRequests.current.delete(request);
        resolve({ Err: String(error) });
      });
    });
    if ("Err" in result) {
      setFailure(tf("sessions.test_failed", { error: result.Err }));
      return null;
    }
    const key = result.Ok;
    const address = ssh.host.includes(":") ? `[${ssh.host}]:${ssh.port}` : `${ssh.host}:${ssh.port}`;
    const trusted = await new Promise<boolean>((answer) => setHostKeyQuestion({ address, key, answer }));
    setHostKeyQuestion(null);
    if (!trusted) return null;
    const withKey = (session: Session): Session => ({ ...session, ssh: { ...NO_SSH, ...session.ssh, host_key: key.fingerprint } });
    // A saved session keeps the key at once; the rest of the form stays
    // as it is.
    const savedSsh = current.original?.ssh;
    const sameServer = savedSsh?.enabled && savedSsh.host.trim() === ssh.host.trim() && savedSsh.port === ssh.port;
    let original = current.original;
    if (original && sameServer) {
      await sessionsApi.trustSshKey(original.id, key.fingerprint);
      original = withKey(original);
      setSessions((list) => list.map((s) => (s.id === original!.id ? original! : s)));
    }
    const next = { ...current, session: withKey(current.session), original };
    setDraft((d) => (d?.session.id === next.session.id ? { ...d, session: next.session, original } : d));
    return next;
  };

  const newSession = async () => {
    const session = await sessionsApi.create(t("sessions.new_name"));
    setDraft(draftOf(session, null));
    setTest({ state: "idle" });
    setFailure(null);
  };

  const duplicate = async () => {
    if (!draft) return;
    const id = await sessionsApi.newId();
    const session = { ...draft.session, id, name: tf("sessions.copy_name", { name: draft.session.name }) };
    setDraft({
      ...draftOf(session, null),
      port: draft.port,
      password: draft.password,
      passwordChanged: draft.password !== "",
      sshSecret: draft.sshSecret,
      sshSecretChanged: draft.sshSecret !== "",
    });
    setTest({ state: "idle" });
  };

  /** Saves the draft; false if it is not valid or saving failed. */
  const save = async (from?: Draft): Promise<Draft | null> => {
    const draft = from ?? draftRef.current;
    if (!draft) return null;
    try {
      const saved = await sessionsApi.save(formOf(draft));
      const next = {
        ...draft,
        session: saved,
        port: String(saved.port),
        original: saved,
        passwordChanged: false,
        sshSecretChanged: false,
      };
      setDraft(next);
      setSessions(await sessionsApi.list());
      setFailure(null);
      return next;
    } catch (error) {
      const e = error as FormError;
      if (e.kind === "failed") setFailure(e.message);
      return null;
    }
  };

  const perform = (next: Pending) => {
    if (next.kind === "select") {
      const session = sessions.find((s) => s.id === next.id);
      if (session) selectSession(session);
    } else if (next.kind === "new") {
      newSession().catch(showError);
    } else {
      setOpen(false);
      setDraft(null);
      setTest({ state: "idle" });
    }
  };

  /** Does `next` now, or asks first when there are unsaved changes. */
  const leave = (next: Pending) => {
    if (dirty) setPending(next);
    else perform(next);
  };

  const remove = async () => {
    setDeleteAsked(false);
    if (!draft) return;
    if (draft.original) {
      try {
        await sessionsApi.remove(draft.session.id);
      } catch (error) {
        showError(error);
      }
    }
    const list = await sessionsApi.list();
    setSessions(list);
    setDraft(null);
    if (list[0]) selectSession(list[0]);
  };

  const runTest = async () => {
    if (!draft) return;
    setFailure(null);
    const current = await trustHostKey(draft);
    if (!current) return;
    let form = formOf(current);
    if (current.session.prompt_login) {
      const login = await askLogin(current.session.user);
      if (!login) return;
      form = { ...form, session: { ...form.session, user: login.user }, password: login.password };
    }
    const request = requestId();
    setTest({ state: "running", request });
    sessionsApi.test(request, form).catch((error: FormError) => {
      setTest({ state: "idle" });
      if (error.kind === "failed") setFailure(error.message);
    });
  };

  /** Saves pending changes, then connects with the session in the form. */
  const openSession = async () => {
    if (!draft || connecting || draft.passwordState.state === "loading" || draft.sshSecretState.state === "loading") return;
    setFailure(null);
    const trusted = await trustHostKey(draft);
    if (!trusted) return;
    const current = isDirty(trusted, checked) ? await save(trusted) : trusted;
    if (!current?.original) return;
    setTest({ state: "idle" });
    if (current.original.prompt_login) {
      const login = await askLogin(current.original.user);
      if (!login) return;
      await connect(current.original, login.password, current.sshSecret, login.user);
      return;
    }
    await connect(current.original, current.password, current.sshSecret);
  };

  const problems = checked && "problems" in checked ? checked.problems : [];
  const tls = draft?.session.tls ?? false;
  const canOpen =
    draft !== null &&
    problems.length === 0 &&
    !connecting &&
    draft.passwordState.state !== "loading" &&
    draft.sshSecretState.state !== "loading";
  const ssh = { ...NO_SSH, ...draft?.session.ssh };
  const driverOfDraft = drivers.find((d) => d.id === draft?.session.driver);
  const fileBased = driverOfDraft?.kind === "file";
  const pages: Page[] = fileBased ? ["general", "advanced", "stats"] : ["general", "ssh", "tls", "advanced", "stats"];
  const shownPage: Page = pages.includes(page) ? page : "general";
  const pageProblems = problems.filter((key) => pageOf(key) === shownPage);
  const mysql = driverOfDraft?.id === "mysql";
  const promptLogin = draft?.session.prompt_login ?? false;

  // Sessions by folder: those without one first, then the folders by name;
  // while searching only those that match, with their folders open.
  const searching = query.trim() !== "";
  const sessionGroups = groupByFolder(searching ? sessions.filter((s) => matches(s, query)) : sessions);

  /** Saves the order of the list: `ids` first, as given. */
  const reorder = (ids: string[]) => {
    setSessions((now) => ids.map((id) => now.find((s) => s.id === id)).filter((s): s is Session => !!s));
    sessionsApi.order(ids).then(setSessions, (error) => {
      showError(error);
      sessionsApi.list().then(setSessions, showError);
    });
  };
  /** Moves session `id` right before or after `target`. */
  const moveTo = (id: string, target: string, after: boolean) => {
    const ids = sessions.map((s) => s.id).filter((i) => i !== id);
    const at = ids.indexOf(target);
    if (at < 0 || id === target) return;
    ids.splice(after ? at + 1 : at, 0, id);
    reorder(ids);
  };
  /** The session next to `id` in its folder, `step` places away. */
  const neighbour = (id: string, step: -1 | 1): Session | undefined => {
    const session = sessions.find((s) => s.id === id);
    if (!session) return undefined;
    const same = sessions.filter((s) => folderOf(s) === folderOf(session));
    return same[same.findIndex((s) => s.id === id) + step];
  };
  const moveBy = (id: string, step: -1 | 1) => {
    const next = neighbour(id, step);
    if (next) moveTo(id, next.id, step > 0);
  };
  const endDrag = () => {
    const done = drag.current;
    drag.current = null;
    if (done?.active) {
      // The click that ends a drag does not select.
      dragged.current = true;
      if (dropAt.current) moveTo(done.id, dropAt.current.id, dropAt.current.after);
    }
    dropAt.current = null;
    setDragging(null);
    setDropTarget(null);
  };
  const toggleFolder = (folder: string) =>
    setClosedFolders((now) => {
      const next = new Set(now);
      if (!next.delete(folder)) next.add(folder);
      try {
        localStorage.setItem(CLOSED_FOLDERS_KEY, JSON.stringify([...next]));
      } catch {
        // Not keeping it only opens the folders again.
      }
      return next;
    });
  const folderBlock = (folder: string, rows: React.ReactNode[]) => {
    if (!folder) return <Fragment key="">{rows}</Fragment>;
    const closed = closedFolders.has(folder) && !searching;
    return (
      <div key={`folder:${folder}`}>
        <button
          type="button"
          onClick={() => toggleFolder(folder)}
          className="flex w-full items-center gap-1.5 rounded-md px-1.5 py-1 text-left text-xs font-medium text-muted-foreground hover:bg-sidebar-accent/60 hover:text-foreground"
        >
          <ChevronRight className={cn("size-3.5 shrink-0 transition-transform", !closed && "rotate-90")} />
          {closed ? <Folder className="size-3.5 shrink-0" /> : <FolderOpen className="size-3.5 shrink-0" />}
          <span className="min-w-0 flex-1 truncate">{folder}</span>
          <span className="text-[11px] tabular-nums">{rows.length}</span>
        </button>
        {!closed && <div className="pl-3">{rows}</div>}
      </div>
    );
  };
  const folders = groupByFolder(sessions)
    .map(([folder]) => folder)
    .filter(Boolean);

  return (
    <>
      <Dialog open={open} onOpenChange={(value) => !value && leave({ kind: "close" })}>
        <DialogContent
          className="flex h-[min(660px,92vh)] flex-col gap-0 p-0 sm:max-w-[820px]"
          onEscapeKeyDown={(e) => {
            // Escape empties the search before it closes the window.
            if (query) {
              e.preventDefault();
              setQuery("");
            }
          }}
        >
          <div className="border-b px-5 py-3.5">
            <DialogTitle>{t("sessions.title")}</DialogTitle>
            <DialogDescription className="sr-only">{t("sessions.none_selected")}</DialogDescription>
          </div>
          <div className="flex min-h-0 flex-1">
            {/* The saved sessions. */}
            <div className="flex w-60 shrink-0 flex-col border-r bg-sidebar">
              <div className="flex items-center gap-1 border-b p-2">
                <Button size="sm" variant="ghost" className="h-7 gap-1.5 px-2" onClick={() => leave({ kind: "new" })}>
                  <Plus className="size-3.5" />
                  {t("sessions.new")}
                </Button>
                <Tooltip>
                  <TooltipTrigger asChild>
                    <Button size="icon" variant="ghost" className="size-7" onClick={() => setHeidiOpen(true)}>
                      <Import className="size-3.5" />
                      <span className="sr-only">{t("heidisql.menu")}</span>
                    </Button>
                  </TooltipTrigger>
                  <TooltipContent>{t("heidisql.menu")}</TooltipContent>
                </Tooltip>
                <Tooltip>
                  <TooltipTrigger asChild>
                    <span>
                      <Button
                        size="icon"
                        variant="ghost"
                        className="size-7"
                        disabled={!draft?.original || dirty}
                        onClick={() => duplicate().catch(showError)}
                      >
                        <Copy className="size-3.5" />
                        <span className="sr-only">{t("sessions.duplicate")}</span>
                      </Button>
                    </span>
                  </TooltipTrigger>
                  <TooltipContent>
                    {t("sessions.duplicate")}
                    {(!draft?.original || dirty) && ` – ${t("sessions.duplicate_hint")}`}
                  </TooltipContent>
                </Tooltip>
                <Tooltip>
                  <TooltipTrigger asChild>
                    <Button
                      size="icon"
                      variant="ghost"
                      className="ml-auto size-7 hover:text-destructive"
                      disabled={!draft}
                      onClick={() => (draft?.original ? setDeleteAsked(true) : remove())}
                    >
                      <Trash2 className="size-3.5" />
                      <span className="sr-only">{t("sessions.delete")}</span>
                    </Button>
                  </TooltipTrigger>
                  <TooltipContent>{t("sessions.delete")}</TooltipContent>
                </Tooltip>
              </div>
              <div className="border-b p-1.5">
                <div className="relative">
                  <Search className="pointer-events-none absolute top-1/2 left-2 size-3.5 -translate-y-1/2 text-muted-foreground" />
                  <Input
                    value={query}
                    onChange={(e) => setQuery(e.target.value)}
                    placeholder={t("sessions.search")}
                    aria-label={t("sessions.search")}
                    className="h-7 pr-7 pl-7 text-xs"
                  />
                  {query && (
                    <button
                      type="button"
                      onClick={() => setQuery("")}
                      title={t("sessions.search_clear")}
                      className="absolute top-1/2 right-1.5 grid size-4 -translate-y-1/2 place-items-center rounded-sm text-muted-foreground hover:text-foreground"
                    >
                      <X className="size-3" />
                    </button>
                  )}
                </div>
              </div>
              <div className="flex-1 overflow-y-auto p-1.5">
                {sessions.length === 0 && !draft && (
                  <p className="p-3 text-xs text-muted-foreground">{t("sessions.empty")}</p>
                )}
                {searching && sessionGroups.every(([, list]) => list.length === 0) && (
                  <p className="p-3 text-xs text-muted-foreground">{t("sessions.search_none")}</p>
                )}
                {sessionGroups.map(([folder, list]) => folderBlock(folder, list.map((session) => {
                  const selected = draft?.session.id === session.id;
                  // The menu works on the session in the form; a right click
                  // selects it first (asking about unsaved changes).
                  const ready = selected && draft !== null;
                  return (
                    <ContextMenu key={session.id}>
                    <ContextMenuTrigger asChild>
                    <button
                      type="button"
                      data-session={session.id}
                      data-folder={folderOf(session)}
                      onClick={() => {
                        if (dragged.current) {
                          dragged.current = false;
                          return;
                        }
                        if (!selected) leave({ kind: "select", id: session.id });
                      }}
                      onContextMenu={() => !selected && leave({ kind: "select", id: session.id })}
                      onDoubleClick={() => selected && openSession()}
                      onPointerDown={(e) => {
                        if (e.button !== 0 || searching) return;
                        dragged.current = false;
                        drag.current = { id: session.id, folder: folderOf(session), y: e.clientY, active: false };
                        e.currentTarget.setPointerCapture(e.pointerId);
                      }}
                      onPointerMove={(e) => {
                        const now = drag.current;
                        if (!now) return;
                        if (!now.active) {
                          if (Math.abs(e.clientY - now.y) < 5) return;
                          now.active = true;
                          setDragging(now.id);
                        }
                        // Only within the folder of the session.
                        const over = document.elementFromPoint(e.clientX, e.clientY)?.closest<HTMLElement>("[data-session]");
                        const id = over?.dataset.session;
                        if (!over || !id || id === now.id || over.dataset.folder !== now.folder) {
                          dropAt.current = null;
                          setDropTarget(null);
                          return;
                        }
                        const box = over.getBoundingClientRect();
                        const at = { id, after: e.clientY > box.top + box.height / 2 };
                        dropAt.current = at;
                        setDropTarget((old) => (old?.id === at.id && old.after === at.after ? old : at));
                      }}
                      onPointerUp={endDrag}
                      onPointerCancel={endDrag}
                      onLostPointerCapture={() => drag.current && endDrag()}
                      title={searching ? t("sessions.open_hint") : `${t("sessions.open_hint")}\n${t("sessions.drag_hint")}`}
                      className={cn(
                        "relative flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left",
                        selected ? "bg-sidebar-accent text-sidebar-accent-foreground" : "hover:bg-sidebar-accent/60",
                        dragging === session.id && "opacity-50",
                        dragging && "cursor-grabbing",
                      )}
                    >
                      {dropTarget?.id === session.id && (
                        <span
                          className={cn(
                            "pointer-events-none absolute inset-x-1 h-0.5 rounded-full bg-primary",
                            dropTarget.after ? "-bottom-px" : "-top-px",
                          )}
                        />
                      )}
                      <DbIcon product={productOf(session)} />
                      <span className="min-w-0 flex-1 truncate">{session.name}</span>
                      <SessionMark session={session} />
                      {selected && dirty && <span className="size-1.5 shrink-0 rounded-full bg-warning" />}
                    </button>
                    </ContextMenuTrigger>
                    <ContextMenuContent>
                      <ContextMenuItem disabled={!ready || connecting} onSelect={() => openSession()}>
                        <Plug />
                        {t("sessions.open")}
                      </ContextMenuItem>
                      <ContextMenuItem disabled={!ready || dirty} onSelect={() => duplicate().catch(showError)}>
                        <Copy />
                        {t("sessions.duplicate")}
                      </ContextMenuItem>
                      <ContextMenuSeparator />
                      <ContextMenuItem disabled={searching || !neighbour(session.id, -1)} onSelect={() => moveBy(session.id, -1)}>
                        <ArrowUp />
                        {t("sessions.move_up")}
                      </ContextMenuItem>
                      <ContextMenuItem disabled={searching || !neighbour(session.id, 1)} onSelect={() => moveBy(session.id, 1)}>
                        <ArrowDown />
                        {t("sessions.move_down")}
                      </ContextMenuItem>
                      <ContextMenuSeparator />
                      <ContextMenuItem variant="destructive" disabled={!ready} onSelect={() => setDeleteAsked(true)}>
                        <Trash2 />
                        {t("sessions.delete")}
                      </ContextMenuItem>
                    </ContextMenuContent>
                    </ContextMenu>
                  );

                })))}
                {draft && !draft.original && (
                  <div className="flex items-center gap-2 rounded-md bg-sidebar-accent px-2 py-1.5 italic">
                    <DbIcon product={productOf(draft.session)} />
                    <span className="truncate">{draft.session.name || t("sessions.new_name")}</span>
                  </div>
                )}
              </div>
            </div>

            {/* The form. */}
            {draft ? (
              <form
                className="flex min-w-0 flex-1 flex-col"
                onSubmit={(e) => {
                  e.preventDefault();
                  openSession();
                }}
              >
                <div className="flex gap-1 border-b px-5 pt-2" role="tablist">
                  {pages.map((id) => (
                    <button
                      key={id}
                      type="button"
                      role="tab"
                      aria-selected={shownPage === id}
                      onClick={() => setPage(id)}
                      className={cn(
                        "-mb-px flex items-center gap-1.5 border-b-2 px-2.5 pb-2 text-sm whitespace-nowrap",
                        shownPage === id ? "border-primary text-foreground" : "border-transparent text-muted-foreground hover:text-foreground",
                      )}
                    >
                      {PAGE_ICONS[id]}
                      {t(PAGE_KEYS[id])}
                      {((id === "ssh" && ssh.enabled) || (id === "tls" && tls)) && <span className="size-1.5 rounded-full bg-success" />}
                      {problems.some((key) => pageOf(key) === id) && shownPage !== id && (
                        <span className="size-1.5 rounded-full bg-destructive" />
                      )}
                    </button>
                  ))}
                </div>
                <div className="grid flex-1 grid-cols-[8.5rem_1fr] content-start items-center gap-x-4 gap-y-2.5 overflow-y-auto p-5">
                  {shownPage === "advanced" ? (
                    <AdvancedPage session={draft.session} edit={edit} driver={driverOfDraft} />
                  ) : shownPage === "tls" ? (
                    <TlsPage session={draft.session} edit={edit} driver={driverOfDraft} />
                  ) : shownPage === "stats" ? (
                    <StatsPage session={draft.session} saved={draft.original !== null} />
                  ) : shownPage === "general" ? (
                  <>
                  <Field id="s-name" label={t("sessions.name")}>
                    <Input id="s-name" value={draft.session.name} onChange={(e) => edit({ name: e.target.value })} />
                  </Field>
                  <Field id="s-folder" label={t("sessions.folder")}>
                    <Input
                      id="s-folder"
                      list="s-folders"
                      value={draft.session.folder ?? ""}
                      placeholder={t("sessions.folder_hint")}
                      onChange={(e) => edit({ folder: e.target.value })}
                    />
                    <datalist id="s-folders">
                      {folders.map((folder) => (
                        <option key={folder} value={folder} />
                      ))}
                    </datalist>
                  </Field>
                  <Field id="s-driver" label={t("sessions.driver")}>
                    <Select
                      value={draft.session.driver}
                      onValueChange={(id) => {
                        const driver = drivers.find((d) => d.id === id);
                        // SQL Server logs in over TLS in any case, so a new
                        // session encrypts the rest too; the others start
                        // without it, as their test servers have none.
                        const mssql = id === "mssql";
                        if (mssql !== (draft.session.driver === "mssql")) {
                          edit({ tls: mssql, tls_verify: mssql, tls_verify_host: true, tls_strict: false });
                        }
                        edit({ driver: id });
                        if (driver) setDraft((d) => (d ? { ...d, port: String(driver.defaultPort) } : d));
                      }}
                    >
                      <SelectTrigger id="s-driver" className="w-full">
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        {drivers.map((driver) => (
                          <SelectItem key={driver.id} value={driver.id}>
                            <DriverIcons driver={driver.id} />
                            {driver.name}
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                  </Field>
                  {fileBased ? (
                    <Field id="s-host" label={t("sessions.file")}>
                      <div className="flex gap-2">
                        <Input
                          id="s-host"
                          className="flex-1 font-mono text-xs"
                          placeholder={t("sessions.file_hint")}
                          value={draft.session.host}
                          onChange={(e) => edit({ host: e.target.value })}
                        />
                        <Button
                          type="button"
                          variant="outline"
                          size="sm"
                          onClick={() => sessionsApi.pickDatabaseFile(false).then((path) => path && edit({ host: path }), showError)}
                        >
                          {t("sessions.file_open")}
                        </Button>
                        <Button
                          type="button"
                          variant="outline"
                          size="sm"
                          onClick={() => sessionsApi.pickDatabaseFile(true).then((path) => path && edit({ host: path }), showError)}
                        >
                          {t("sessions.file_new")}
                        </Button>
                      </div>
                    </Field>
                  ) : (
                  <Field id="s-host" label={t("sessions.host")}>
                    <div className="flex gap-2">
                      <Input
                        id="s-host"
                        className="flex-1"
                        placeholder={draft.session.driver === "mssql" ? t("sessions.host_hint_instance") : undefined}
                        value={draft.session.host}
                        onChange={(e) => edit({ host: e.target.value })}
                      />
                      <Label htmlFor="s-port" className="text-muted-foreground">
                        {t("sessions.port")}
                      </Label>
                      <Input
                        id="s-port"
                        className="w-24"
                        inputMode="numeric"
                        value={draft.port}
                        onChange={(e) => setDraft({ ...draft, port: e.target.value })}
                      />
                    </div>
                  </Field>
                  )}
                  {!fileBased && (
                  <>
                  <span />
                  <CheckField
                    id="s-prompt-login"
                    checked={promptLogin}
                    onChange={(prompt_login) => edit({ prompt_login, ...(prompt_login ? { save_password: false } : {}) })}
                    label={t("sessions.prompt_login")}
                    hint={t("sessions.prompt_login_hint")}
                  />
                  <Field id="s-user" label={t("sessions.user")}>
                    <Input
                      id="s-user"
                      disabled={promptLogin}
                      placeholder={promptLogin ? t("sessions.prompt_login_asked") : ""}
                      value={draft.session.user}
                      onChange={(e) => edit({ user: e.target.value })}
                    />
                  </Field>
                  <Field id="s-password" label={t("sessions.password")}>
                    <div className="relative">
                      <Input
                        id="s-password"
                        type={showPassword ? "text" : "password"}
                        className="pr-9"
                        disabled={draft.passwordState.state === "loading" || promptLogin}
                        placeholder={
                          promptLogin
                            ? t("sessions.prompt_login_asked")
                            : draft.passwordState.state === "loading"
                              ? t("sessions.password_loading")
                              : ""
                        }
                        value={draft.password}
                        onChange={(e) => setDraft({ ...draft, password: e.target.value, passwordChanged: true })}
                      />
                      <button
                        type="button"
                        title={t("sessions.show_password")}
                        onClick={() => setShowPassword(!showPassword)}
                        className="absolute inset-y-0 right-0 grid w-9 place-items-center text-muted-foreground hover:text-foreground"
                      >
                        {showPassword ? <EyeOff className="size-4" /> : <Eye className="size-4" />}
                      </button>
                    </div>
                  </Field>
                  {draft.passwordState.state === "failed" && (
                    <Hint error>{tf("sessions.password_load_failed", { error: draft.passwordState.error })}</Hint>
                  )}
                  <span />
                  <CheckField
                    id="s-save-password"
                    checked={draft.session.save_password}
                    disabled={promptLogin}
                    onChange={(save_password) => edit({ save_password })}
                    label={t("sessions.save_password")}
                    hint={t("sessions.save_password_hint")}
                  />
                  <Field id="s-database" label={t("sessions.database")}>
                    <Input
                      id="s-database"
                      placeholder={t(driverOfDraft?.schemas ? "sessions.database_hint_schemas" : "sessions.database_hint")}
                      value={draft.session.database}
                      onChange={(e) => edit({ database: e.target.value })}
                    />
                  </Field>
                  <Field id="s-databases" label={t("sessions.databases")}>
                    <Input
                      id="s-databases"
                      placeholder={t("sessions.databases_hint")}
                      value={draft.session.databases ?? ""}
                      onChange={(e) => edit({ databases: e.target.value })}
                    />
                  </Field>
                  {mysql && (
                    <>
                      <span />
                      <CheckField
                        id="s-compress"
                        checked={draft.session.compress ?? false}
                        onChange={(compress) => edit({ compress })}
                        label={t("sessions.compress")}
                        hint={t("sessions.compress_hint")}
                      />
                    </>
                  )}
                  </>
                  )}
                  <Label>{t("sessions.color")}</Label>
                  <div className="flex items-center gap-1.5" role="radiogroup" aria-label={t("sessions.color")}>
                    {["", ...SESSION_COLORS].map((color) => {
                      const chosen = (draft.session.color ?? "") === color;
                      return (
                        <button
                          key={color || "none"}
                          type="button"
                          role="radio"
                          aria-checked={chosen}
                          title={t(`sessions.color_${color || "none"}`)}
                          onClick={() => edit({ color })}
                          className={cn(
                            "grid size-5 place-items-center rounded-full border",
                            color ? COLOR_CLASSES[color] : "bg-background",
                            chosen && "ring-2 ring-ring ring-offset-1 ring-offset-background",
                          )}
                        >
                          {!color && <span className="h-px w-3 rotate-45 bg-muted-foreground" />}
                        </button>
                      );
                    })}
                  </div>
                  <span />
                  <CheckField
                    id="s-read-only"
                    checked={draft.session.read_only ?? false}
                    onChange={(read_only) => edit({ read_only })}
                    label={t("sessions.read_only")}
                    hint={t("sessions.read_only_hint")}
                  />
                  <span />
                  <CheckField
                    id="s-manual-commit"
                    checked={(draft.session.manual_commit ?? false) && !draft.session.read_only}
                    disabled={draft.session.read_only ?? false}
                    onChange={(manual_commit) => edit({ manual_commit })}
                    label={t("sessions.manual_commit")}
                    hint={t("sessions.manual_commit_hint")}
                  />
                  {/* A text area can shrink in the grid: its height is kept. */}
                  <Label htmlFor="s-comment" className="self-start pt-1.5">
                    {t("sessions.comment")}
                  </Label>
                  <textarea
                    id="s-comment"
                    rows={3}
                    value={draft.session.comment ?? ""}
                    onChange={(e) => edit({ comment: e.target.value })}
                    className="min-h-20 w-full resize-y rounded-md border border-input bg-transparent px-3 py-2 text-sm shadow-xs outline-none placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50 dark:bg-input/30"
                  />
                  </>
                  ) : (
                  <>
                  <span />
                  <CheckField
                    id="s-ssh"
                    checked={ssh.enabled}
                    onChange={(enabled) => editSsh({ enabled })}
                    label={t("sessions.ssh_use")}
                    hint={t("sessions.ssh_use_hint")}
                  />
                  <Field id="s-ssh-host" label={t("sessions.ssh_host")}>
                    <div className="flex gap-2">
                      <Input
                        id="s-ssh-host"
                        className="flex-1"
                        disabled={!ssh.enabled}
                        value={ssh.host}
                        onChange={(e) => editSsh({ host: e.target.value })}
                      />
                      <Label htmlFor="s-ssh-port" className="text-muted-foreground">
                        {t("sessions.port")}
                      </Label>
                      <Input
                        id="s-ssh-port"
                        className="w-24"
                        inputMode="numeric"
                        disabled={!ssh.enabled}
                        value={ssh.port || ""}
                        onChange={(e) => {
                          const port = Number(e.target.value.trim());
                          editSsh({ port: Number.isInteger(port) && port > 0 && port <= 65535 ? port : 0 });
                        }}
                      />
                    </div>
                  </Field>
                  <Field id="s-ssh-user" label={t("sessions.ssh_user")}>
                    <Input
                      id="s-ssh-user"
                      disabled={!ssh.enabled}
                      value={ssh.user}
                      onChange={(e) => editSsh({ user: e.target.value })}
                    />
                  </Field>
                  <Field id="s-ssh-auth" label={t("sessions.ssh_auth")}>
                    <Select
                      value={ssh.auth}
                      disabled={!ssh.enabled}
                      onValueChange={(auth) => editSsh({ auth: auth as SshAuth })}
                    >
                      <SelectTrigger id="s-ssh-auth" className="w-full">
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        {(["password", "key", "agent"] as const).map((auth) => (
                          <SelectItem key={auth} value={auth}>
                            {t(`sessions.ssh_auth_${auth}`)}
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                  </Field>
                  {ssh.auth === "key" && (
                    <Field id="s-ssh-key" label={t("sessions.ssh_key_file")}>
                      <div className="flex gap-2">
                        <Input
                          id="s-ssh-key"
                          className="flex-1"
                          disabled={!ssh.enabled}
                          placeholder="~/.ssh/id_ed25519"
                          value={ssh.key_file ?? ""}
                          onChange={(e) => editSsh({ key_file: e.target.value })}
                        />
                        <Button
                          type="button"
                          variant="outline"
                          size="sm"
                          disabled={!ssh.enabled}
                          onClick={() =>
                            sessionsApi.pickSshKey().then((path) => path && editSsh({ key_file: path }), showError)
                          }
                        >
                          {t("sessions.ssh_browse")}
                        </Button>
                      </div>
                    </Field>
                  )}
                  {ssh.auth !== "agent" && (
                    <Field id="s-ssh-secret" label={t(ssh.auth === "key" ? "sessions.ssh_passphrase" : "sessions.password")}>
                      <div className="relative">
                        <Input
                          id="s-ssh-secret"
                          type={showSshSecret ? "text" : "password"}
                          className="pr-9"
                          disabled={!ssh.enabled || draft.sshSecretState.state === "loading"}
                          placeholder={
                            draft.sshSecretState.state === "loading"
                              ? t("sessions.password_loading")
                              : ssh.auth === "key"
                                ? t("sessions.ssh_passphrase_hint")
                                : ""
                          }
                          value={draft.sshSecret}
                          onChange={(e) => setDraft({ ...draft, sshSecret: e.target.value, sshSecretChanged: true })}
                        />
                        <button
                          type="button"
                          title={t("sessions.show_password")}
                          onClick={() => setShowSshSecret(!showSshSecret)}
                          className="absolute inset-y-0 right-0 grid w-9 place-items-center text-muted-foreground hover:text-foreground"
                        >
                          {showSshSecret ? <EyeOff className="size-4" /> : <Eye className="size-4" />}
                        </button>
                      </div>
                    </Field>
                  )}
                  {draft.sshSecretState.state === "failed" && (
                    <Hint error>{tf("sessions.password_load_failed", { error: draft.sshSecretState.error })}</Hint>
                  )}
                  {ssh.auth === "agent" && <Hint>{t("sessions.ssh_agent_hint")}</Hint>}
                  <Label>{t("sessions.ssh_host_key")}</Label>
                  <div className="flex min-w-0 items-center gap-2">
                    <span className={cn("selectable min-w-0 flex-1 truncate text-xs", ssh.host_key ? "font-mono" : "text-muted-foreground")}>
                      {ssh.host_key || t("sessions.ssh_host_key_none")}
                    </span>
                    {ssh.host_key && (
                      <Button type="button" variant="outline" size="sm" onClick={() => editSsh({ host_key: "" })}>
                        {t("sessions.ssh_forget_key")}
                      </Button>
                    )}
                  </div>
                  <Hint>{t("sessions.ssh_database_hint")}</Hint>
                  </>
                  )}
                  {pageProblems.length > 0 && (
                    <>
                      <span />
                      <ul className="text-xs text-destructive">
                        {pageProblems.map((key) => (
                          <li key={key}>{t(key)}</li>
                        ))}
                      </ul>
                    </>
                  )}
                </div>

                {/* Result of the test or the connect, and the buttons. */}
                <div className="flex flex-col gap-2 border-t px-5 py-3">
                  <Outcome test={test} connecting={connecting} connectError={connectError} failure={failure} />
                  <div className="flex items-center gap-2">
                    <Button type="button" variant="outline" size="sm" disabled={problems.length > 0} onClick={() => runTest()}>
                      {t("sessions.test")}
                    </Button>
                    {dirty && <span className="text-xs text-warning">{t("sessions.unsaved")}</span>}
                    <div className="ml-auto flex gap-2">
                      <Button
                        type="button"
                        variant="secondary"
                        size="sm"
                        disabled={!dirty || problems.length > 0}
                        onClick={() => save()}
                      >
                        {t("sessions.save")}
                      </Button>
                      <Button type="submit" size="sm" disabled={!canOpen} title={t("sessions.open_hint")}>
                        {connecting && <Loader2 className="size-3.5 animate-spin" />}
                        {t("sessions.open")}
                      </Button>
                    </div>
                  </div>
                </div>
              </form>
            ) : (
              <div className="grid flex-1 place-items-center p-8 text-center text-muted-foreground">
                {t("sessions.none_selected")}
              </div>
            )}
          </div>
        </DialogContent>
      </Dialog>

      {/* The login of a session that asks for it. */}
      <Dialog open={loginAsk !== null} onOpenChange={(value) => {
          if (!value && loginAsk) {
            loginAsk.answer(null);
            setLoginAsk(null);
          }
        }}>
        <DialogContent className="sm:max-w-sm">
          <DialogTitle>{tf("sessions.login_title", { name: draft?.session.name ?? "" })}</DialogTitle>
          <DialogDescription>{t("sessions.login_hint")}</DialogDescription>
          {loginAsk && (
            <form
              className="grid gap-3"
              onSubmit={(e) => {
                e.preventDefault();
                loginAsk.answer({ user: loginAsk.user.trim(), password: loginAsk.password });
                setLoginAsk(null);
              }}
            >
              <div className="grid gap-1.5">
                <Label htmlFor="login-user">{t("sessions.user")}</Label>
                <Input
                  id="login-user"
                  autoFocus={!loginAsk.user}
                  value={loginAsk.user}
                  onChange={(e) => setLoginAsk({ ...loginAsk, user: e.target.value })}
                />
              </div>
              <div className="grid gap-1.5">
                <Label htmlFor="login-password">{t("sessions.password")}</Label>
                <Input
                  id="login-password"
                  type="password"
                  autoFocus={!!loginAsk.user}
                  value={loginAsk.password}
                  onChange={(e) => setLoginAsk({ ...loginAsk, password: e.target.value })}
                />
              </div>
              <div className="flex justify-end gap-2">
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  onClick={() => {
                    loginAsk.answer(null);
                    setLoginAsk(null);
                  }}
                >
                  {t("sessions.login_cancel")}
                </Button>
                <Button type="submit" size="sm" disabled={!loginAsk.user.trim()}>
                  {t("sessions.login_ok")}
                </Button>
              </div>
            </form>
          )}
        </DialogContent>
      </Dialog>

      {/* Unsaved changes. */}
      <AlertDialog open={pending !== null} onOpenChange={(value) => !value && setPending(null)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{tf("sessions.unsaved_title", { name: draft?.session.name ?? "" })}</AlertDialogTitle>
            <AlertDialogDescription>{t("sessions.unsaved_text")}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
            <Button
              variant="outline"
              onClick={() => {
                const next = pending;
                setPending(null);
                if (next) perform(next);
              }}
            >
              {t("sessions.discard")}
            </Button>
            <AlertDialogAction
              disabled={problems.length > 0}
              onClick={async () => {
                const next = pending;
                setPending(null);
                if ((await save()) && next) perform(next);
              }}
            >
              {t("sessions.save")}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>

      <HeidiImportDialog
        open={heidiOpen}
        onOpenChange={setHeidiOpen}
        sessions={sessions}
        onImported={async (made) => {
          const list = await sessionsApi.list();
          setSessions(list);
          if (made[0] && !dirty) {
            const first = list.find((s) => s.id === made[0].id);
            if (first) selectSession(first);
          }
        }}
      />

      {/* Trusting the key of an SSH server. */}
      <AlertDialog open={hostKeyQuestion !== null} onOpenChange={(value) => !value && hostKeyQuestion?.answer(false)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{tf("sessions.ssh_trust_title", { address: hostKeyQuestion?.address ?? "" })}</AlertDialogTitle>
            <AlertDialogDescription>{t("sessions.ssh_trust_text")}</AlertDialogDescription>
          </AlertDialogHeader>
          <div className="selectable grid gap-1 rounded-md bg-muted px-3 py-2 font-mono text-xs">
            <span className="text-muted-foreground">{hostKeyQuestion?.key.algorithm}</span>
            <span className="break-all">{hostKeyQuestion?.key.fingerprint}</span>
          </div>
          <AlertDialogFooter>
            <AlertDialogCancel onClick={() => hostKeyQuestion?.answer(false)}>{t("common.cancel")}</AlertDialogCancel>
            <AlertDialogAction onClick={() => hostKeyQuestion?.answer(true)}>{t("sessions.ssh_trust")}</AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>

      {/* Deleting a saved session. */}
      <AlertDialog open={deleteAsked} onOpenChange={setDeleteAsked}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{tf("sessions.delete_title", { name: draft?.session.name ?? "" })}</AlertDialogTitle>
            <AlertDialogDescription>{t("sessions.delete_text")}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t("common.cancel")}</AlertDialogCancel>
            <AlertDialogAction variant="destructive" onClick={remove}>
              {t("sessions.delete")}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  );
}

function Outcome(props: {
  test: TestState;
  connecting: boolean;
  connectError: string | null;
  failure: string | null;
}) {
  const { t, tf } = useI18n();
  let content: React.ReactNode = null;
  if (props.connecting) {
    content = <Line icon={<Loader2 className="size-3.5 animate-spin" />}>{t("sessions.connecting")}</Line>;
  } else if (props.failure) {
    content = <Line error>{props.failure}</Line>;
  } else if (props.test.state === "running") {
    content = <Line icon={<Loader2 className="size-3.5 animate-spin" />}>{t("sessions.testing")}</Line>;
  } else if (props.test.state === "done") {
    const result = props.test.result;
    content =
      "Ok" in result ? (
        <Line ok>{tf(result.Ok.tls ? "sessions.test_ok_tls" : "sessions.test_ok", { server: serverLabel(result.Ok) })}</Line>
      ) : (
        <Line error>{tf("sessions.test_failed", { error: result.Err })}</Line>
      );
  } else if (props.connectError) {
    content = <Line error>{tf("sessions.test_failed", { error: props.connectError })}</Line>;
  }
  return <div className="min-h-5 text-xs">{content}</div>;
}

function Line(props: { children: React.ReactNode; icon?: React.ReactNode; ok?: boolean; error?: boolean }) {
  const icon =
    props.icon ??
    (props.ok ? <CircleCheck className="size-3.5 text-success" /> : props.error ? <CircleX className="size-3.5" /> : null);
  return (
    <p className={cn("selectable flex items-start gap-1.5", props.error && "text-destructive")}>
      <span className="mt-px shrink-0">{icon}</span>
      <span className="break-words">{props.children}</span>
    </p>
  );
}
