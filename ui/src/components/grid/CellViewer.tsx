import { CircleAlert, CircleCheck, Download, Loader2, Upload } from "lucide-react";
import { useEffect, useMemo, useState } from "react";

import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { useI18n } from "@/lib/i18n";
import { resultsApi, type CellView } from "@/lib/results";
import { cn } from "@/lib/utils";
import { showError, useApp } from "@/stores/app";

import type { GridEditing } from "./ResultGrid";

type Mode = "text" | "json" | "hex";

/** Bytes per line of the hex view. */
const HEX_LINE = 16;

/** Where JSON fails to read: the message, with line and column when the
 *  engine names a position. */
function jsonError(text: string): string | null {
  try {
    JSON.parse(text);
    return null;
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    const at = /position (\d+)/.exec(message);
    if (!at) return message;
    const position = Number(at[1]);
    const before = text.slice(0, position).split("\n");
    return `${message} (${before.length}:${before[before.length - 1].length + 1})`;
  }
}

/** Text that looks like a JSON object or array. */
const looksLikeJson = (text: string) => /^\s*[[{]/.test(text) && jsonError(text) === null;

function hexLines(hex: string): string[] {
  const lines: string[] = [];
  const bytes = hex.length / 2;
  for (let offset = 0; offset < bytes; offset += HEX_LINE) {
    const part = hex.slice(offset * 2, Math.min(bytes, offset + HEX_LINE) * 2);
    const pairs = part.match(/../g) ?? [];
    const ascii = pairs
      .map((pair) => {
        const code = Number.parseInt(pair, 16);
        return code >= 32 && code < 127 ? String.fromCharCode(code) : ".";
      })
      .join("");
    lines.push(`${offset.toString(16).padStart(8, "0")}  ${pairs.join(" ").padEnd(HEX_LINE * 3 - 1)}  ${ascii}`);
  }
  return lines;
}

function size(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${(bytes / 1024 / 1024).toFixed(1)} MiB`;
}

/** One cell in a window of its own: long text, JSON formatted and checked,
 *  bytes in hex; saved to a file or (in the Data tab) edited and loaded
 *  from a file. */
export function CellViewer(props: {
  resultId: number;
  row: number;
  column: number;
  editing?: GridEditing;
  onClose: () => void;
}) {
  const { resultId, row, column, editing, onClose } = props;
  const { t, tf } = useI18n();
  const [view, setView] = useState<CellView | null>(null);
  const [mode, setMode] = useState<Mode>("text");
  const [text, setText] = useState("");
  const [loaded, setLoaded] = useState(0);

  useEffect(() => {
    let live = true;
    resultsApi.cellValue(resultId, row, column).then((found) => {
      if (!live) return;
      setView(found);
      const value = found?.value;
      const shown = value?.kind === "text" ? value.text : value?.kind === "bytes" ? (value.text ?? "") : "";
      setText(shown);
      setMode(value?.kind === "bytes" && value.text === null ? "hex" : looksLikeJson(shown) ? "json" : "text");
    }, showError);
    return () => {
      live = false;
    };
  }, [resultId, row, column, loaded]);

  const value = view?.value;
  const original = value?.kind === "text" ? value.text : value?.kind === "bytes" ? (value.text ?? "") : "";
  const canType = !!editing?.enabled && !!view?.editable && !(value?.kind === "bytes" && value.text === null);
  const changed = canType && text !== original;
  const error = useMemo(() => (mode === "json" ? jsonError(text) : null), [mode, text]);
  const hex = value?.kind === "bytes" ? hexLines(value.hex) : [];

  const formatJson = (indent: number) => {
    try {
      setText(JSON.stringify(JSON.parse(text), null, indent || undefined));
    } catch {
      // The error is shown under the text.
    }
  };

  const save = () => {
    if (!changed || !editing) return;
    editing.commit(row, column, text);
    onClose();
  };

  const saveFile = async () => {
    try {
      const path = await resultsApi.cellSaveFile(resultId, row, column);
      if (path) useApp.getState().setNotice({ key: "cell.saved_file", args: { path }, ok: true });
    } catch (e) {
      showError(e);
    }
  };

  const loadFile = async () => {
    if (!editing?.loadFile) return;
    await editing.loadFile(row, column);
    setLoaded((n) => n + 1);
  };

  const modes: Mode[] = value?.kind === "bytes" ? (value.text === null ? ["hex"] : ["text", "json", "hex"]) : ["text", "json"];
  const length = value?.kind === "bytes" ? size(value.size) : tf("cell.characters", { count: [...text].length });

  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent className="flex h-[min(720px,90vh)] flex-col gap-3 sm:max-w-4xl">
        <DialogHeader>
          <DialogTitle className="font-mono">{view?.column ?? "…"}</DialogTitle>
          <DialogDescription>
            {view?.typeName} · {tf("cell.row", { row: row + 1 })}
            {view && ` · ${length}`}
          </DialogDescription>
        </DialogHeader>

        {!view ? (
          <div className="grid flex-1 place-items-center">
            <Loader2 className="size-5 animate-spin text-muted-foreground" />
          </div>
        ) : value?.kind === "null" || value?.kind === "default" ? (
          <div className="grid flex-1 place-items-center rounded-md border">
            <span className="text-sm text-null italic">{value.kind === "null" ? "NULL" : "DEFAULT"}</span>
          </div>
        ) : (
          <>
            <div className="flex items-center gap-2">
              <div className="flex rounded-md border p-0.5 text-xs">
                {modes.map((m) => (
                  <button
                    key={m}
                    type="button"
                    onClick={() => setMode(m)}
                    className={cn("rounded px-3 py-1", mode === m ? "bg-accent font-medium" : "text-muted-foreground hover:text-foreground")}
                  >
                    {t(`cell.mode_${m}`)}
                  </button>
                ))}
              </div>
              {mode === "json" && (
                <>
                  <Button size="sm" variant="ghost" className="h-7 text-xs" disabled={!!error} onClick={() => formatJson(2)}>
                    {t("cell.json_format")}
                  </Button>
                  <Button size="sm" variant="ghost" className="h-7 text-xs" disabled={!!error} onClick={() => formatJson(0)}>
                    {t("cell.json_compact")}
                  </Button>
                  <span className={cn("ml-auto flex items-center gap-1 text-xs", error ? "text-destructive" : "text-success")}>
                    {error ? <CircleAlert className="size-3.5" /> : <CircleCheck className="size-3.5" />}
                    {error ? t("cell.json_invalid") : t("cell.json_valid")}
                  </span>
                </>
              )}
              {!canType && mode !== "hex" && <span className="ml-auto text-xs text-muted-foreground">{t("cell.read_only")}</span>}
            </div>

            {mode === "hex" ? (
              <div className="selectable min-h-0 flex-1 overflow-auto rounded-md border bg-sidebar p-2 font-mono text-[12px] leading-5 whitespace-pre">
                {hex.join("\n")}
                {value?.kind === "bytes" && value.size > value.hex.length / 2 && (
                  <p className="mt-2 font-sans text-xs text-muted-foreground">
                    {tf("cell.hex_more", { shown: size(value.hex.length / 2), total: size(value.size) })}
                  </p>
                )}
              </div>
            ) : (
              <textarea
                autoFocus
                value={text}
                readOnly={!canType}
                spellCheck={false}
                onChange={(e) => setText(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
                    e.preventDefault();
                    save();
                  }
                }}
                className="min-h-0 flex-1 resize-none rounded-md border bg-transparent p-2 font-mono text-[12px] leading-5 outline-none focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50"
              />
            )}
            {mode === "json" && error && <p className="selectable text-xs break-words text-destructive">{error}</p>}
          </>
        )}

        <div className="flex flex-wrap items-center gap-2">
          <Button size="sm" variant="outline" className="gap-1.5" disabled={!view || value?.kind === "null" || value?.kind === "default"} onClick={saveFile}>
            <Download className="size-3.5" />
            {t("cell.save_file")}
          </Button>
          {editing?.loadFile && view?.loadable && (
            <Button size="sm" variant="outline" className="gap-1.5" disabled={!editing.enabled} onClick={loadFile}>
              <Upload className="size-3.5" />
              {t("cell.load_file")}
            </Button>
          )}
          {editing && view?.editable && value?.kind !== "null" && (
            <Button
              size="sm"
              variant="ghost"
              disabled={!editing.enabled}
              onClick={() => {
                editing.setNull(row, column);
                onClose();
              }}
            >
              {t("edit.set_null")}
            </Button>
          )}
          <div className="ml-auto flex gap-2">
            <Button variant="outline" onClick={onClose}>
              {changed ? t("common.cancel") : t("common.close")}
            </Button>
            {canType && (
              <Button onClick={save} disabled={!changed}>
                {t("cell.apply")}
              </Button>
            )}
          </div>
        </div>
      </DialogContent>
    </Dialog>
  );
}
