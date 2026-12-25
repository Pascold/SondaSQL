import { CircleCheck, CircleX, Clipboard, Save } from "lucide-react";
import { useEffect, useState } from "react";

import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { useI18n } from "@/lib/i18n";
import { resultsApi, type ExportOptions, type ExportRequest } from "@/lib/results";
import { cn } from "@/lib/utils";
import { useApp } from "@/stores/app";

type Message = { ok: boolean; text: string };

/** How the formats are named on their buttons. */
const FORMAT_NAMES = { csv: "CSV", xlsx: "Excel", sql: "SQL INSERT", json: "JSON", markdown: "Markdown" } as const;

/** Shown rows as CSV, an Excel file, `INSERT` statements, JSON or Markdown,
 *  to a file or the clipboard. The choices stay for the next export. */
export function ExportDialog() {
  const { t, tf } = useI18n();
  const source = useApp((s) => s.exportSource);
  const options = useApp((s) => s.exportOptions);
  const setOptions = useApp((s) => s.setExportOptions);
  const [table, setTable] = useState("");
  const [message, setMessage] = useState<Message | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    setTable(source?.table ?? "");
    setMessage(null);
  }, [source]);

  if (!source) return null;
  const rows = source.result.rowCount;
  const change = (next: Partial<ExportOptions>) => setOptions({ ...options, ...next });
  const changeCsv = (next: Partial<ExportOptions["csv"]>) => change({ csv: { ...options.csv, ...next } });
  const request = (): ExportRequest => ({
    id: source.result.id,
    options,
    database: source.database,
    table: table.trim() || source.table,
    driver: source.driver,
  });

  const toFile = async () => {
    setBusy(true);
    try {
      const file = await resultsApi.exportFile(request());
      if (file) {
        const cut = file.cut > 0 ? ` ${tf("export.cut", { count: file.cut })}` : "";
        setMessage({ ok: true, text: tf("export.saved", { rows, path: file.path }) + cut });
      }
    } catch (error) {
      setMessage({ ok: false, text: String(error) });
    } finally {
      setBusy(false);
    }
  };

  const toClipboard = async () => {
    try {
      await navigator.clipboard.writeText(await resultsApi.exportText(request()));
      setMessage({ ok: true, text: tf("export.copied", { rows }) });
    } catch (error) {
      setMessage({ ok: false, text: String(error) });
    }
  };

  return (
    <Dialog open onOpenChange={(open) => !open && useApp.getState().setExportSource(null)}>
      <DialogContent className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>{t("export.title")}</DialogTitle>
          <DialogDescription>
            {source.what} · {tf("export.rows", { rows, columns: source.result.columns.length })}
          </DialogDescription>
        </DialogHeader>

        <div className="grid grid-cols-[9rem_1fr] items-center gap-x-4 gap-y-3">
          <Label>{t("export.format")}</Label>
          <div className="flex rounded-md border p-0.5">
            {(["csv", "xlsx", "sql", "json", "markdown"] as const).map((format) => (
              <button
                key={format}
                type="button"
                onClick={() => change({ format })}
                className={cn(
                  "flex-1 rounded px-2 py-1 text-xs whitespace-nowrap",
                  options.format === format ? "bg-accent font-medium" : "text-muted-foreground hover:text-foreground",
                )}
              >
                {FORMAT_NAMES[format]}
              </button>
            ))}
          </div>

          {options.format === "csv" ? (
            <>
              <Label htmlFor="export-delimiter">{t("export.delimiter")}</Label>
              <Select value={options.csv.delimiter} onValueChange={(delimiter) => changeCsv({ delimiter })}>
                <SelectTrigger id="export-delimiter" className="w-full">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value=",">{t("export.comma")} ( , )</SelectItem>
                  <SelectItem value=";">{t("export.semicolon")} ( ; )</SelectItem>
                  <SelectItem value={"\t"}>{t("export.tab")}</SelectItem>
                </SelectContent>
              </Select>
              <span />
              <div className="flex flex-col gap-2">
                <Check
                  id="export-header"
                  checked={options.csv.header}
                  onChange={(header) => changeCsv({ header })}
                  label={t("export.header")}
                />
                <Check
                  id="export-null"
                  checked={options.csv.null === "NULL"}
                  onChange={(word) => changeCsv({ null: word ? "NULL" : "" })}
                  label={t("export.null_word")}
                />
                <Check
                  id="export-bom"
                  checked={options.csv.bom}
                  onChange={(bom) => changeCsv({ bom })}
                  label={t("export.bom")}
                  hint={t("export.bom_hint")}
                />
                <Check
                  id="export-formulas"
                  checked={options.csv.guardFormulas}
                  onChange={(guardFormulas) => changeCsv({ guardFormulas })}
                  label={t("export.formulas")}
                  hint={t("export.formulas_hint")}
                />
              </div>
            </>
          ) : options.format !== "sql" ? (
            <>
              <span />
              <p className="text-xs text-muted-foreground">{t(`export.hint_${options.format}`)}</p>
            </>
          ) : (
            <>
              <Label htmlFor="export-table">{t("export.table")}</Label>
              <Input id="export-table" className="font-mono" value={table} onChange={(e) => setTable(e.target.value)} />
              <Label htmlFor="export-rows">{t("export.rows_per_insert")}</Label>
              <Input
                id="export-rows"
                type="number"
                min={1}
                className="w-28"
                value={options.rowsPerInsert}
                onChange={(e) => change({ rowsPerInsert: Math.max(1, Number.parseInt(e.target.value, 10) || 1) })}
              />
              {source.database && (
                <>
                  <span />
                  <Check
                    id="export-database"
                    checked={options.withDatabase}
                    onChange={(withDatabase) => change({ withDatabase })}
                    label={tf("export.with_database", { database: source.database })}
                  />
                </>
              )}
            </>
          )}
        </div>

        {message && (
          <p
            className={cn(
              "selectable flex items-start gap-1.5 text-xs break-all",
              message.ok ? "text-success" : "text-destructive",
            )}
          >
            {message.ok ? <CircleCheck className="mt-px size-3.5 shrink-0" /> : <CircleX className="mt-px size-3.5 shrink-0" />}
            {message.text}
          </p>
        )}

        <div className="flex justify-end gap-2">
          {options.format !== "xlsx" && (
            <Button variant="outline" onClick={toClipboard}>
              <Clipboard className="size-4" />
              {t("export.to_clipboard")}
            </Button>
          )}
          <Button onClick={toFile} disabled={busy}>
            <Save className="size-4" />
            {t("export.to_file")}
          </Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}

function Check(props: { id: string; checked: boolean; onChange: (checked: boolean) => void; label: string; hint?: string }) {
  return (
    <div className="flex items-start gap-2">
      <Checkbox
        id={props.id}
        className="mt-0.5"
        checked={props.checked}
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
