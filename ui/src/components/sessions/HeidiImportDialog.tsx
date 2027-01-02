import { FolderOpen, Import, Loader2 } from "lucide-react";
import { useEffect, useState } from "react";

import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { useI18n } from "@/lib/i18n";
import { sessionsApi, type HeidiFound, type HeidiSource, type Session } from "@/lib/sessions";
import { isWindows } from "@/lib/platform";
import { cn } from "@/lib/utils";

const KIND_NAMES: Record<string, string> = { mysql: "MariaDB / MySQL", postgres: "PostgreSQL", sqlite: "SQLite", mssql: "Microsoft SQL Server" };

/** Picks sessions of HeidiSQL, from the registry or a portable copy's
 *  settings, and adds them to the session manager; passwords only when
 *  asked, into the system password store. */
export function HeidiImportDialog(props: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  sessions: Session[];
  onImported: (made: Session[]) => void;
}) {
  const { t, tf } = useI18n();
  const [source, setSource] = useState<HeidiSource | null>(null);
  const [found, setFound] = useState<HeidiFound[] | null>(null);
  const [picked, setPicked] = useState<Set<number>>(new Set());
  const [passwords, setPasswords] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const exists = (f: HeidiFound) =>
    props.sessions.some((s) => s.name === f.name && (s.folder ?? "") === f.folder);

  const read = async (next: HeidiSource) => {
    setSource(next);
    setFound(null);
    setError(null);
    setBusy(true);
    try {
      const list = await sessionsApi.heidisqlSessions(next);
      setFound(list);
      // What can come and is not here yet.
      setPicked(new Set(list.filter((f) => f.session && !exists(f)).map((f) => f.index)));
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  useEffect(() => {
    if (!props.open) return;
    setFound(null);
    setPasswords(false);
    setError(null);
    if (isWindows()) read({ kind: "registry" });
    else setSource(null);
    // Read again each time the window opens.
  }, [props.open]);

  const chooseFile = async () => {
    const path = await sessionsApi.pickHeidisqlFile();
    if (path) await read({ kind: "file", path });
  };

  const run = async () => {
    if (!source) return;
    setBusy(true);
    setError(null);
    try {
      const made = await sessionsApi.importHeidisql(source, [...picked], passwords);
      props.onImported(made);
      props.onOpenChange(false);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  const toggle = (index: number, on: boolean) =>
    setPicked((now) => {
      const next = new Set(now);
      if (on) next.add(index);
      else next.delete(index);
      return next;
    });
  const importable = found?.filter((f) => f.session) ?? [];

  return (
    <Dialog open={props.open} onOpenChange={(open) => !busy && props.onOpenChange(open)}>
      <DialogContent className="flex max-h-[85vh] flex-col sm:max-w-2xl">
        <DialogHeader>
          <DialogTitle>{t("heidisql.title")}</DialogTitle>
          <DialogDescription>{t("heidisql.hint")}</DialogDescription>
        </DialogHeader>

        <div className="flex flex-wrap items-center gap-2">
          {isWindows() && (
            <Button variant={source?.kind === "registry" ? "secondary" : "outline"} size="sm" onClick={() => read({ kind: "registry" })}>
              {t("heidisql.registry")}
            </Button>
          )}
          <Button variant={source?.kind === "file" ? "secondary" : "outline"} size="sm" onClick={chooseFile}>
            <FolderOpen className="size-4" />
            {t("heidisql.portable")}
          </Button>
          {source?.kind === "file" && <span className="min-w-0 truncate font-mono text-xs text-muted-foreground">{source.path}</span>}
        </div>

        {busy && !found && (
          <p className="flex items-center gap-2 text-sm text-muted-foreground">
            <Loader2 className="size-4 animate-spin" />
            {t("heidisql.reading")}
          </p>
        )}
        {error && <p className="selectable text-sm break-words text-destructive">{error}</p>}

        {found && (
          <div className="min-h-0 flex-1 overflow-y-auto rounded-md border">
            {found.length === 0 && <p className="p-3 text-sm text-muted-foreground">{t("heidisql.none")}</p>}
            {found.map((f) => {
              const supported = !!f.session;
              return (
                <label
                  key={f.index}
                  className={cn(
                    "flex items-center gap-2.5 border-b px-3 py-1.5 text-sm last:border-b-0",
                    !supported && "opacity-50",
                  )}
                >
                  <Checkbox
                    checked={picked.has(f.index)}
                    disabled={!supported}
                    onCheckedChange={(v) => toggle(f.index, v === true)}
                  />
                  <span className="min-w-0 flex-1 truncate">
                    {f.folder && <span className="text-muted-foreground">{f.folder} / </span>}
                    {f.name}
                  </span>
                  {exists(f) && supported && <span className="text-xs text-warning">{t("heidisql.exists")}</span>}
                  <span className="shrink-0 text-xs text-muted-foreground">
                    {supported ? (KIND_NAMES[f.kind] ?? f.kind) : tf("heidisql.unsupported", { kind: f.kind })}
                  </span>
                  <span className="w-40 shrink-0 truncate text-right font-mono text-xs text-muted-foreground" title={f.session?.host}>
                    {f.session?.host}
                  </span>
                </label>
              );
            })}
          </div>
        )}

        {found && importable.length > 0 && (
          <label className="flex items-start gap-2 text-sm">
            <Checkbox className="mt-0.5" checked={passwords} onCheckedChange={(v) => setPasswords(v === true)} />
            <span className="grid gap-0.5">
              {t("heidisql.passwords")}
              <span className="text-xs text-muted-foreground">{t("heidisql.passwords_hint")}</span>
            </span>
          </label>
        )}

        <div className="flex items-center justify-end gap-2">
          {found && (
            <span className="mr-auto text-xs text-muted-foreground">
              {tf("heidisql.picked", { picked: picked.size, total: importable.length })}
            </span>
          )}
          <Button variant="outline" onClick={() => props.onOpenChange(false)} disabled={busy}>
            {t("common.cancel")}
          </Button>
          <Button onClick={run} disabled={busy || picked.size === 0}>
            {busy && found ? <Loader2 className="size-4 animate-spin" /> : <Import className="size-4" />}
            {t("heidisql.import")}
          </Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}
