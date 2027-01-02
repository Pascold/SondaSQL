import type { CompletionResult } from "@codemirror/autocomplete";
import { CircleAlert, CircleCheck, Download, FolderOpen, History, ListTree, Loader2, Network, Play, Save, Square, Star, StarPlus, TextCursorInput, TextSelect, WandSparkles } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { copyTargetOf, EditBar, keysOf, PreviewDialog, RecordToggle, useGridEditing } from "@/components/data/DataView";
import { ResultGrid } from "@/components/grid/ResultGrid";
import { TransactionButtons } from "@/components/shell/TransactionControls";
import { Button } from "@/components/ui/button";
import { ResizableHandle, ResizablePanel, ResizablePanelGroup } from "@/components/ui/resizable";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { useI18n, type I18n } from "@/lib/i18n";
import { useKeysLabels, withKeys } from "@/lib/keymap";
import { queriesApi, type RunMode } from "@/lib/queries";
import { resultsApi, type PlanNode } from "@/lib/results";
import { cn } from "@/lib/utils";
import { showError, useApp } from "@/stores/app";
import { connectionOf, useConnections, type Connection } from "@/stores/connections";
import { useData } from "@/stores/data";
import { openFile, saveFile } from "@/stores/editors";
import { formatQuery } from "@/stores/tools";
import { rowsResults, useQueries, type QueryRun } from "@/stores/query";

import { favoriteSql } from "./FavoritesDialog";
import { PlanView } from "./PlanView";
import { SqlEditor } from "./SqlEditor";

/** The value of the database list for the session's default database. */
const DEFAULT_DATABASE = "\u0000default";

/** The name `text` ends with, plain or in quotes, and the text before it. */
function lastName(text: string): [string, string] | null {
  const quote = text.at(-1);
  if (quote === "]") {
    const open = text.lastIndexOf("[");
    return open < 0 ? null : [text.slice(open + 1, -1).replaceAll("]]", "]"), text.slice(0, open)];
  }
  if (quote === "`" || quote === '"') {
    const open = text.lastIndexOf(quote, text.length - 2);
    return open < 0 ? null : [text.slice(open + 1, -1), text.slice(0, open)];
  }
  const word = /[\p{L}\p{N}_$]+$/u.exec(text);
  return word ? [word[0], text.slice(0, word.index)] : null;
}

/** The database or schema that the text before the cursor names before a
 *  dot: `audit.` or `audit.logs.`. SQL Server also writes
 *  `database.schema.`. */
function typedSpaces(head: string): string[] {
  const typed = head.replace(/[\p{L}\p{N}_$]*$/u, "");
  if (!typed.endsWith(".")) return [];
  const found = lastName(typed.slice(0, -1));
  if (!found) return [];
  // `db.table.`: the database is the name before the table.
  const before = found[1].endsWith(".") ? lastName(found[1].slice(0, -1)) : null;
  return before ? [before[0], `${before[0]}.${found[0]}`] : [found[0]];
}

/** The database or schema `name` and its namespace, if the connection has
 *  it and it is not the one of the tab. */
function otherNamespace(name: string, connection: Connection | undefined, database: string | null): [string, string] | null {
  if (connection?.databases.state !== "loaded") return null;
  const nodes = connection.databases.value;
  const own = nodes.find((d) => d.name === database);
  // A schema of the same database, or another database.
  const parent = own?.parent ?? own?.name;
  const node =
    nodes.find((d) => d.parent !== undefined && d.parent === parent && (d.label ?? d.name) === name) ??
    // Also `database.schema` of SQL Server, which is the name of the node.
    nodes.find((d) => d.name === name);
  if (!node || node.name === database) return null;
  return [name, node.name];
}

/** The SQL editor of a tab and the results of its last run. */

export function QueryTab({ id }: { id: string }) {
  const i18n = useI18n();
  const { t, tf } = i18n;
  const keys = useKeysLabels();
  const named = (id: Parameters<typeof keys>[0]) => keys(id) || t("shortcuts.none");
  const runKeys = {
    run_all: named("query.run_all"),
    run_current: named("query.run_current"),
    run_selection: named("query.run_selection"),
    cancel: named("query.cancel"),
  };
  const tab = useQueries((s) => s.tabs[id]);
  const connection = useConnections((s) => connectionOf(s.list, tab?.conn));
  const queries = useQueries.getState();

  const run = useCallback(
    (mode: RunMode, from?: number, to?: number) => {
      const store = useQueries.getState();
      if (from !== undefined && to !== undefined) store.setSelection(id, from, to);
      store.run(id, mode);
    },
    [id],
  );
  const complete = useCallback(
    async (text: string, cursor: number, explicit: boolean): Promise<CompletionResult | null> => {
      const current = useQueries.getState().tabs[id];
      if (!current) return null;
      const connection = connectionOf(useConnections.getState().list, current.conn);
      const driver = connection?.session.driver ?? "";
      const spaces = new Set(await queriesApi.spacesUsed(driver, text, cursor));
      for (const typed of typedSpaces(text.slice(0, cursor))) spaces.add(typed);
      const others = [...spaces]
        .map((name) => otherNamespace(name, connection, current.database))
        .filter((other) => other !== null);
      await Promise.all(others.map((other) => useQueries.getState().loadNamesOf(current.conn, other[1])));
      const found = await queriesApi.complete(current.conn, current.database, text, cursor, explicit, driver, others);
      if (!found) return null;
      return {
        from: found.from,
        to: found.to,
        // The core's order (tables, columns, keywords) stays.
        options: found.items.map((item, index) => ({
          boost: 99 - index,
          label: item.label,
          apply: item.text,
          detail: item.detail ?? t(`query.complete_${item.kind}`),
          type: item.kind === "keyword" ? "keyword" : item.kind === "table" ? "type" : item.kind === "function" ? "function" : "property",
        })),
      };
    },
    [id, t],
  );

  const phrases = useMemo(
    () => ({
      Find: t("editor.find"),
      Replace: t("editor.replace"),
      next: t("editor.next"),
      previous: t("editor.previous"),
      all: t("editor.all"),
      "match case": t("editor.match_case"),
      regexp: t("editor.regexp"),
      "by word": t("editor.by_word"),
      replace: t("editor.replace_one"),
      "replace all": t("editor.replace_all"),
      close: t("editor.close"),
    }),
    [t],
  );

  // A result of one table with its key can be edited like a Data tab.
  const shownResult = tab && typeof tab.view === "number" ? rowsResults(tab.run)[tab.view] : undefined;
  const viewId = shownResult ? `${id}:${shownResult.result.id}` : "";
  const resultView = useData((s) => (viewId ? s.views[viewId] : undefined));
  const driver = connection?.session.driver;
  const readOnly = connection?.session.read_only ?? false;
  useEffect(() => {
    const source = shownResult?.result.source;
    if (!shownResult || !source || !driver || !tab || useData.getState().views[viewId]) return;
    let live = true;
    queriesApi.selectsOneTable(driver, shownResult.sql).then((one) => {
      if (!live || !one) return;
      const page = { result: shownResult.result, hasMore: false, seconds: 0 };
      useData.getState().adopt(viewId, id, tab.conn, source.database, source.table, driver, readOnly, page);
    }, showError);
    return () => {
      live = false;
    };
  }, [viewId, driver, readOnly]);
  const editing = useGridEditing(viewId, resultView);
  const selectedRows = useRef<number[]>([]);
  const onSelectRows = useCallback((rows: number[]) => {
    selectedRows.current = rows;
  }, []);
  const [record, setRecord] = useState(false);

  // A result of EXPLAIN shows its plan as a tree, the rows on demand.
  const [plan, setPlan] = useState<{ id: number; node: PlanNode } | null>(null);
  const [planShown, setPlanShown] = useState(true);
  const explained = shownResult && /^\s*(explain|describe)\b/i.test(shownResult.sql) ? shownResult.result.id : null;
  useEffect(() => {
    if (explained === null) return;
    let live = true;
    resultsApi.explainPlan(explained).then((node) => {
      if (live) setPlan(node ? { id: explained, node } : null);
    }, () => {});
    return () => {
      live = false;
    };
  }, [explained]);
  const shownPlan = plan && plan.id === explained ? plan.node : null;

  if (!tab) return null;
  const databases = connection?.databases.state === "loaded" ? connection.databases.value.map((d) => d.name) : [];
  const runState = tab.run;
  const running = runState?.running ?? false;
  const results = rowsResults(runState);
  const shown = typeof tab.view === "number" ? results[tab.view] : undefined;

  const exportResult = (k: number) => {
    const target = results[k];
    if (!target || !connection) return;
    useApp.getState().setExportSource({
      // With its saved changes, if it is edited.
      result: k === tab.view && resultView?.page ? resultView.page.result : target.result,
      database: tab.database,
      table: "result",
      driver: connection.session.driver,
      what: tf("export.what_result", { number: k + 1 }),
    });
  };

  // "Database:" before the name in the toolbar, where there is room; the
  // open list, which is outside of the tab, has only the names.
  const databaseLabel = <span className="hidden @4xl:inline">{tf("query.database", { database: "" })}</span>;

  return (
    // Labels of the toolbar show by the width of the tab, not the window:
    // the side panel takes its part.
    <div className="@container flex h-full flex-col">
      {/* Run, cancel, database, history. What does not fit goes to a second line. */}
      <div data-toolbar className="flex min-h-10 shrink-0 flex-wrap items-center gap-1 border-b px-2 py-1">
        <ToolButton label={withKeys(t("query.run_all"), keys("query.run_all"))} disabled={running} onClick={() => run("all")} primary>
          <Play className="size-3.5" />
          {t("query.run_all")}
        </ToolButton>
        <ToolButton label={withKeys(t("query.run_current"), keys("query.run_current"))} disabled={running} onClick={() => run("current")}>
          <TextCursorInput className="size-3.5" />
          <span className="hidden @5xl:inline">{t("query.run_current")}</span>
        </ToolButton>
        <ToolButton label={withKeys(t("query.run_selection"), keys("query.run_selection"))} disabled={running} onClick={() => run("selection")}>
          <TextSelect className="size-3.5" />
          <span className="hidden @5xl:inline">{t("query.run_selection")}</span>
        </ToolButton>
        <ToolButton label={withKeys(t("query.explain_hint"), keys("query.explain"))} disabled={running} onClick={() => run("explain")}>
          <ListTree className="size-3.5" />
          <span className="hidden @6xl:inline">{t("query.explain")}</span>
        </ToolButton>
        <ToolButton label={`${t("query.cancel")} (Esc)`} disabled={!running} onClick={() => queries.cancel(id)}>
          <Square className="size-3.5" />
        </ToolButton>
        <div className="mx-1 h-4 w-px bg-border" />
        {!readOnly && (
          <>
            <TransactionButtons conn={tab.conn} />
            <div className="mx-1 h-4 w-px bg-border" />
          </>
        )}
        <Select
          value={tab.database ?? DEFAULT_DATABASE}
          onValueChange={(value) => queries.setDatabase(id, value === DEFAULT_DATABASE ? null : value)}
        >
          <SelectTrigger size="sm" className="h-7 max-w-64 min-w-28 text-xs @4xl:min-w-40">
            <SelectValue placeholder={t("query.no_database")} />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value={DEFAULT_DATABASE} className="text-xs">
              {databaseLabel}
              {t("query.no_database")}
            </SelectItem>
            {databases.map((name) => (
              <SelectItem key={name} value={name} className="text-xs">
                {databaseLabel}
                {name}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
        <ToolButton label={withKeys(t("history.open_hint"), keys("history.open"))} onClick={() => useApp.setState({ historyOpen: true })}>
          <History className="size-3.5" />
          <span className="hidden @6xl:inline">{t("history.open")}</span>
        </ToolButton>
        <ToolButton label={t("favorites.open_hint")} onClick={() => useApp.setState({ favoritesOpen: true })}>
          <Star className="size-3.5" />
          <span className="hidden @6xl:inline">{t("favorites.open")}</span>
        </ToolButton>
        <ToolButton
          label={t("favorites.add_hint")}
          disabled={!tab.text.trim()}
          onClick={() => useApp.setState({ newFavorite: { sql: favoriteSql(id) } })}
        >
          <StarPlus className="size-3.5" />
        </ToolButton>
        <ToolButton label={withKeys(t("format.hint"), keys("query.format"))} onClick={() => formatQuery(id)}>
          <WandSparkles className="size-3.5" />
        </ToolButton>
        <div className="mx-1 h-4 w-px bg-border" />
        <ToolButton label={withKeys(t("file.open_hint"), keys("file.open"))} onClick={() => openFile(tab.conn, tab.database)}>
          <FolderOpen className="size-3.5" />
        </ToolButton>
        <ToolButton label={withKeys(t("file.save_hint"), keys("file.save"))} onClick={() => saveFile(id)}>
          <Save className="size-3.5" />
        </ToolButton>
        {/* The status bar names the session too: here only where there is room. */}
        <span className="hidden min-w-0 flex-1 truncate pl-2 text-right text-xs text-muted-foreground @4xl:inline">{connection?.session.name}</span>
      </div>

      <ResizablePanelGroup orientation="vertical" className="min-h-0 flex-1">
        <ResizablePanel defaultSize="50" minSize={80}>
          <SqlEditor
            value={tab.text}
            onChange={(text) => queries.setText(id, text)}
            onRun={run}
            onSelection={(from, to) => queries.setSelection(id, from, to)}
            onCancel={() => queries.cancel(id)}
            complete={complete}
            errorMark={runState?.error ? { line: runState.error.line, key: runState.request } : null}
            placeholder={tf("query.hint", runKeys)}
            phrases={phrases}
            autoFocus
          />
        </ResizablePanel>
        <ResizableHandle />
        <ResizablePanel defaultSize="50" minSize={80}>
          <div className="flex h-full flex-col">
            <RunStatus run={runState} i18n={i18n} />
            {runState && (
              <div className="flex h-8 shrink-0 items-stretch overflow-x-auto border-b bg-sidebar text-xs">
                {results.map((target, k) => (
                  <ResultTabButton key={target.result.id} selected={tab.view === k} onClick={() => queries.setView(id, k)}>
                    {tf("query.result_tab", { number: k + 1, rows: target.result.rowCount })}
                  </ResultTabButton>
                ))}
                <ResultTabButton selected={tab.view === "messages"} onClick={() => queries.setView(id, "messages")}>
                  {t("query.messages")}
                </ResultTabButton>
                {shown && typeof tab.view === "number" && (
                  <span className="my-0.5 ml-auto flex">
                    {shownPlan && (
                      <Button
                        size="sm"
                        variant="ghost"
                        className="h-7 gap-1.5"
                        aria-pressed={planShown}
                        onClick={() => setPlanShown(!planShown)}
                      >
                        <Network className="size-3.5" />
                        {planShown ? t("plan.show_rows") : t("plan.show_plan")}
                      </Button>
                    )}
                    {!(shownPlan && planShown) && <RecordToggle record={record} onRecord={setRecord} />}
                  </span>
                )}
                {shown && typeof tab.view === "number" && (
                  <Tooltip>
                    <TooltipTrigger asChild>
                      <Button size="sm" variant="ghost" className="my-0.5 h-7 gap-1.5" onClick={() => exportResult(tab.view as number)}>
                        <Download className="size-3.5" />
                        {t("export.open")}
                      </Button>
                    </TooltipTrigger>
                    <TooltipContent>{t("export.open_hint")}</TooltipContent>
                  </Tooltip>
                )}
              </div>
            )}
            <div className="relative min-h-0 flex-1">
              {shown ? (
                <div className="flex h-full flex-col">
                  {shown.truncated && (
                    <p className="shrink-0 border-b bg-warning/10 px-3 py-1 text-xs text-warning">
                      {tf(shown.stopped ? "query.truncated_more" : "query.truncated", { shown: shown.result.rowCount, total: shown.total })}
                    </p>
                  )}
                  {resultView && <EditBar tab={viewId} view={resultView} selectedRows={() => selectedRows.current} />}
                  <div className="min-h-0 flex-1">
                    {shownPlan && planShown ? (
                      <PlanView plan={shownPlan} />
                    ) : (
                      <ResultGrid
                        key={shown.result.id}
                        result={resultView?.page?.result ?? shown.result}
                        editing={editing}
                        onSelectRows={onSelectRows}
                        record={record}
                        keys={keysOf(resultView)}
                        copyTarget={
                          resultView
                            ? copyTargetOf(resultView)
                            : driver
                              ? {
                                  driver,
                                  database: shown.result.source?.database ?? null,
                                  table: shown.result.source?.table ?? "table_name",
                                  key: [],
                                }
                              : null
                        }
                      />
                    )}
                  </div>
                  {resultView && <PreviewDialog tab={viewId} view={resultView} />}
                </div>
              ) : runState ? (
                <Messages run={runState} i18n={i18n} />
              ) : (
                <p className="p-4 text-xs text-muted-foreground">{tf("query.shortcuts", runKeys)}</p>
              )}
            </div>
          </div>
        </ResizablePanel>
      </ResizablePanelGroup>
    </div>
  );
}

/** Progress of a run, or how it ended. */
function RunStatus({ run, i18n }: { run: QueryRun | null; i18n: I18n }) {
  const { t, tf } = i18n;
  const [, tick] = useState(0);
  useEffect(() => {
    if (!run?.running) return;
    const timer = setInterval(() => tick((n) => n + 1), 100);
    return () => clearInterval(timer);
  }, [run?.running]);
  if (!run) return null;
  const count = run.statements.length;
  const done = run.done.length;
  const seconds = ((run.seconds ?? (Date.now() - run.startedAt) / 1000)).toFixed(3);
  let icon = <Loader2 className="size-3.5 animate-spin" />;
  let text: string;
  let tone = "text-muted-foreground";
  if (run.running) {
    text = run.cancelRequested ? t("query.cancelling") : tf("query.running", { current: done + 1, count, seconds });
  } else if (count === 0) {
    icon = <CircleAlert className="size-3.5" />;
    text = t("query.nothing");
  } else if (run.error) {
    icon = <CircleAlert className="size-3.5" />;
    text = tf("query.error", { line: run.error.line + 1, message: run.error.message });
    tone = "text-destructive";
  } else if (run.cancelled) {
    icon = <CircleAlert className="size-3.5" />;
    text = tf("query.cancelled", { done, count, seconds });
    tone = "text-warning";
  } else {
    icon = <CircleCheck className="size-3.5" />;
    text = tf("query.finished", { done, count, seconds });
    tone = "text-success";
  }
  return (
    <div className={cn("selectable flex shrink-0 items-start gap-1.5 border-b px-3 py-1.5 text-xs", tone)}>
      <span className="mt-px shrink-0">{icon}</span>
      <span className="min-w-0 break-words">
        {text}
        {run.cancelError && <span className="text-destructive"> · {tf("query.cancel_failed", { error: run.cancelError })}</span>}
      </span>
    </div>
  );
}

/** What every statement did. */
function Messages({ run, i18n }: { run: QueryRun; i18n: I18n }) {
  const { t, tf } = i18n;
  const lines: { text: string; error?: boolean }[] = [];
  for (const { index, info } of run.done) {
    const line = (run.statements[index]?.line ?? 0) + 1;
    const seconds = info.seconds.toFixed(3);
    for (const outcome of info.outcomes) {
      if (outcome.kind === "rows") {
        const key = outcome.stopped ? "query.message_rows_more" : "query.message_rows";
        lines.push({ text: tf(key, { line, rows: outcome.stopped ? outcome.result.rowCount : outcome.total, seconds }) });
      } else if (outcome.kind === "messages") {
        for (const text of outcome.lines) lines.push({ text });
      } else {
        let text = tf("query.message_affected", { line, rows: outcome.rows, seconds });
        if (outcome.lastInsertId) text += tf("query.message_insert_id", { id: outcome.lastInsertId });
        if (outcome.warnings > 0) text += tf("query.message_warnings", { warnings: outcome.warnings });
        lines.push({ text });
      }
    }
  }
  if (run.error) {
    lines.push({ text: tf("query.error", { line: run.error.line + 1, message: run.error.message }), error: true });
    // The limit of the session stopped it: here or on the server
    // (MariaDB 1969, MySQL 3024, PostgreSQL 57014).
    const limit = connectionTimeout(run);
    if (limit !== null) {
      lines.push({ text: limit > 0 ? tf("query.timed_out", { seconds: limit }) : t("query.timed_out_server"), error: true });
    }
  }
  else if (run.cancelled && !run.running) {
    const seconds = (run.seconds ?? 0).toFixed(3);
    lines.push({ text: tf("query.cancelled", { done: run.done.length, count: run.statements.length, seconds }) });
  }
  if (lines.length === 0 && !run.running && run.statements.length === 0) lines.push({ text: t("query.nothing") });
  return (
    <div className="selectable h-full overflow-auto p-3 font-mono text-xs">
      {lines.map((line, i) => (
        <p key={i} className={cn("py-0.5 break-words whitespace-pre-wrap", line.error && "text-destructive")}>
          {line.text}
        </p>
      ))}
    </div>
  );
}

/** The query timeout that stopped the failed statement of `run`, if one did. */
function connectionTimeout(run: QueryRun): number | null {
  if (!run.error) return null;
  if (run.timedOut && run.timedOut.index === run.error.index) return run.timedOut.seconds;
  return /\(error (1969|3024)\)|\[57014\]/.test(run.error.message) ? 0 : null;
}

function ResultTabButton(props: { selected: boolean; onClick: () => void; children: React.ReactNode }) {
  return (
    <button
      type="button"
      onClick={props.onClick}
      className={cn(
        "relative shrink-0 border-r px-3 whitespace-nowrap",
        props.selected ? "bg-background text-foreground" : "text-muted-foreground hover:text-foreground",
      )}
    >
      {props.selected && <span className="absolute inset-x-0 top-0 h-0.5 bg-primary" />}
      {props.children}
    </button>
  );
}

function ToolButton(props: {
  label: string;
  disabled?: boolean;
  primary?: boolean;
  onClick: () => void;
  children: React.ReactNode;
}) {
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <span>
          <Button
            size="sm"
            variant={props.primary ? "default" : "ghost"}
            className="h-7 gap-1.5 px-2"
            disabled={props.disabled}
            onClick={props.onClick}
          >
            {props.children}
          </Button>
        </span>
      </TooltipTrigger>
      <TooltipContent>{props.label}</TooltipContent>
    </Tooltip>
  );
}
