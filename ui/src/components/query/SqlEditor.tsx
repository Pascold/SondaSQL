import {
  acceptCompletion,
  autocompletion,
  completionKeymap,
  type CompletionContext,
  type CompletionResult,
} from "@codemirror/autocomplete";
import { defaultKeymap, history, historyKeymap, indentWithTab } from "@codemirror/commands";
import { sql } from "@codemirror/lang-sql";
import { bracketMatching, HighlightStyle, syntaxHighlighting } from "@codemirror/language";
import { highlightSelectionMatches, searchKeymap } from "@codemirror/search";
import { Compartment, EditorState, Prec, StateEffect, StateField } from "@codemirror/state";
import {
  Decoration,
  drawSelection,
  EditorView,
  highlightActiveLine,
  highlightActiveLineGutter,
  keymap,
  lineNumbers,
  placeholder,
  type DecorationSet,
} from "@codemirror/view";
import { tags } from "@lezer/highlight";
import { useEffect, useRef } from "react";

import { commandOf, eventKeys } from "@/lib/keymap";
import type { RunMode } from "@/lib/queries";
import { useDialect } from "./syntax";

export interface SqlEditorProps {
  value: string;
  onChange: (text: string) => void;
  /** F9, Ctrl+F9 and Ctrl+Enter, with the selection in UTF-16 units. */
  onRun: (mode: RunMode, from: number, to: number) => void;
  /** The selection (or cursor) moved, in UTF-16 units. */
  onSelection: (from: number, to: number) => void;
  /** Esc while a run is going on; returns false when nothing runs. */
  onCancel: () => boolean;
  /** Suggestions for the word before `cursor`. */
  complete: (text: string, cursor: number, explicit: boolean) => Promise<CompletionResult | null>;
  /** Line (from 0) of the last error, marked until the text changes;
   *  `key` tells runs apart. */
  errorMark: { line: number; key: number } | null;
  placeholder: string;
  /** Texts of the search panel (Ctrl+F) in the user's language, keyed
   *  by CodeMirror's English phrases. */
  phrases: Record<string, string>;
  /** The editor gets the focus when it is shown. */
  autoFocus?: boolean;
}

/** Colors of SQL; the values come from the theme (index.css). */
export const highlight = HighlightStyle.define([
  { tag: [tags.keyword, tags.operatorKeyword, tags.modifier], color: "var(--syntax-keyword)", fontWeight: "500" },
  { tag: [tags.typeName, tags.bool, tags.null], color: "var(--syntax-keyword)" },
  { tag: [tags.string, tags.special(tags.string)], color: "var(--syntax-string)" },
  { tag: [tags.number], color: "var(--syntax-number)" },
  { tag: [tags.comment, tags.lineComment, tags.blockComment], color: "var(--syntax-comment)", fontStyle: "italic" },
  { tag: [tags.special(tags.name), tags.quote], color: "var(--syntax-name)" },
  { tag: [tags.variableName, tags.special(tags.variableName)], color: "var(--foreground)" },
  { tag: [tags.labelName], color: "var(--syntax-variable)" },
]);

const MONO = '"JetBrains Mono", "Cascadia Mono", "Cascadia Code", "SF Mono", Menlo, Consolas, "DejaVu Sans Mono", monospace';

export const theme = EditorView.theme({
  "&": { height: "100%", fontSize: "13px", backgroundColor: "var(--background)", color: "var(--foreground)" },
  "&.cm-focused": { outline: "none" },
  ".cm-scroller": { fontFamily: MONO, lineHeight: "1.55" },
  ".cm-content": { caretColor: "var(--primary)", padding: "6px 0" },
  ".cm-cursor": { borderLeftColor: "var(--primary)", borderLeftWidth: "2px" },
  ".cm-gutters": {
    backgroundColor: "var(--sidebar)",
    color: "var(--muted-foreground)",
    borderRight: "1px solid var(--border)",
  },
  ".cm-lineNumbers .cm-gutterElement": { padding: "0 10px 0 14px", minWidth: "36px" },
  ".cm-activeLine": { backgroundColor: "color-mix(in oklch, var(--accent) 45%, transparent)" },
  ".cm-activeLineGutter": { backgroundColor: "var(--accent)", color: "var(--foreground)" },
  "&.cm-focused .cm-selectionBackground, .cm-selectionBackground, ::selection": {
    backgroundColor: "color-mix(in oklch, var(--primary) 28%, transparent) !important",
  },
  ".cm-selectionMatch": { backgroundColor: "color-mix(in oklch, var(--primary) 14%, transparent)" },
  ".cm-matchingBracket": { backgroundColor: "color-mix(in oklch, var(--primary) 22%, transparent)", outline: "none" },
  ".cm-error-line": { backgroundColor: "var(--error-line)" },
  ".cm-placeholder": { color: "var(--muted-foreground)" },
  ".cm-tooltip": {
    backgroundColor: "var(--popover)",
    color: "var(--popover-foreground)",
    border: "1px solid var(--border)",
    borderRadius: "6px",
    overflow: "hidden",
    boxShadow: "0 8px 24px rgb(0 0 0 / 0.25)",
  },
  ".cm-tooltip-autocomplete > ul": { fontFamily: MONO, fontSize: "12px", maxHeight: "16em" },
  ".cm-tooltip-autocomplete > ul > li": { padding: "2px 10px 2px 6px" },
  ".cm-tooltip-autocomplete > ul > li[aria-selected]": {
    backgroundColor: "color-mix(in oklch, var(--primary) 25%, transparent)",
    color: "var(--foreground)",
  },
  ".cm-completionDetail": { color: "var(--muted-foreground)", fontStyle: "normal", marginLeft: "1em" },
  ".cm-panels": { backgroundColor: "var(--sidebar)", color: "var(--foreground)", borderColor: "var(--border)" },
  ".cm-panel.cm-search": { padding: "6px 8px", fontFamily: "inherit", fontSize: "12px" },
  ".cm-panel.cm-search label": { fontSize: "12px", color: "var(--muted-foreground)" },
  ".cm-textfield": {
    backgroundColor: "var(--background)",
    color: "var(--foreground)",
    border: "1px solid var(--border)",
    borderRadius: "5px",
    padding: "3px 6px",
    fontSize: "12px",
  },
  ".cm-button": {
    backgroundImage: "none",
    backgroundColor: "var(--secondary)",
    color: "var(--foreground)",
    border: "1px solid var(--border)",
    borderRadius: "5px",
    padding: "3px 8px",
    fontSize: "12px",
  },
  ".cm-panel.cm-search [name=close]": { color: "var(--muted-foreground)", fontSize: "16px" },
});

/** Marks the line of an error. */
const setErrorLine = StateEffect.define<number | null>();
const errorLineField = StateField.define<DecorationSet>({
  create: () => Decoration.none,
  update(marks, transaction) {
    if (transaction.docChanged) return Decoration.none;
    for (const effect of transaction.effects) {
      if (!effect.is(setErrorLine)) continue;
      const line = effect.value;
      if (line === null || line >= transaction.state.doc.lines) return Decoration.none;
      const at = transaction.state.doc.line(line + 1).from;
      return Decoration.set([Decoration.line({ class: "cm-error-line" }).range(at)]);
    }
    return marks;
  },
  provide: (field) => EditorView.decorations.from(field),
});

/** The SQL editor: CodeMirror with MySQL highlighting, line numbers and
 *  completion of names. */
export function SqlEditor(props: SqlEditorProps) {
  const host = useRef<HTMLDivElement>(null);
  const dialect = useDialect();
  const dialectRef = useRef(dialect);
  dialectRef.current = dialect;
  const language = useRef(new Compartment());
  const view = useRef<EditorView | null>(null);
  // The handlers change with every render; the editor calls the latest.
  const latest = useRef(props);
  latest.current = props;

  useEffect(() => {
    const run = (mode: RunMode) => (target: EditorView) => {
      const selection = target.state.selection.main;
      latest.current.onRun(mode, selection.from, selection.to);
      return true;
    };
    const source = async (context: CompletionContext): Promise<CompletionResult | null> => {
      const text = context.state.doc.toString();
      return latest.current.complete(text, context.pos, context.explicit);
    };
    const state = EditorState.create({
      doc: latest.current.value,
      extensions: [
        // The keys of the settings run and cancel, before the keys of the
        // editor itself.
        Prec.highest(
          EditorView.domEventHandlers({
            keydown: (event, target) => {
              const command = commandOf(eventKeys(event), "query");
              const done =
                command === "query.run_all"
                  ? run("all")(target)
                  : command === "query.run_selection"
                    ? run("selection")(target)
                    : command === "query.run_current"
                      ? run("current")(target)
                      : command === "query.cancel"
                        ? latest.current.onCancel()
                        : false;
              if (done) event.preventDefault();
              return done;
            },
          }),
        ),
        // Like Enter, Tab takes the chosen name; without the list it indents.
        Prec.highest(keymap.of([{ key: "Tab", run: acceptCompletion }])),
        lineNumbers(),
        highlightActiveLineGutter(),
        highlightActiveLine(),
        history(),
        drawSelection(),
        bracketMatching(),
        highlightSelectionMatches(),
        sql({ dialect: dialectRef.current }),
        syntaxHighlighting(highlight),
        autocompletion({ override: [source], icons: false }),
        keymap.of([...completionKeymap, ...searchKeymap, ...historyKeymap, ...defaultKeymap, indentWithTab]),
        placeholder(latest.current.placeholder),
        language.current.of(EditorState.phrases.of(latest.current.phrases)),
        errorLineField,
        theme,
        EditorView.updateListener.of((update) => {
          if (update.docChanged) latest.current.onChange(update.state.doc.toString());
          if (update.selectionSet || update.docChanged) {
            const main = update.state.selection.main;
            latest.current.onSelection(main.from, main.to);
          }

        }),
      ],
    });
    view.current = new EditorView({ state, parent: host.current! });
    if (latest.current.autoFocus) view.current.focus();
    return () => {
      view.current?.destroy();
      view.current = null;
    };
  }, []);

  // A text set from outside (the query history) replaces the document.
  useEffect(() => {
    const editor = view.current;
    if (!editor || editor.state.doc.toString() === props.value) return;
    editor.dispatch({
      changes: { from: 0, to: editor.state.doc.length, insert: props.value },
      selection: { anchor: props.value.length },
    });
    editor.focus();
  }, [props.value]);

  // Only a new mark (another line or another run) is set; the mark goes
  // away by itself once the text changes.
  const markLine = props.errorMark?.line ?? null;
  const markKey = props.errorMark?.key ?? null;
  useEffect(() => {
    view.current?.dispatch({ effects: setErrorLine.of(markLine) });
  }, [markLine, markKey]);

  // Another language: the search panel follows.
  useEffect(() => {
    view.current?.dispatch({
      effects: language.current.reconfigure(EditorState.phrases.of(props.phrases)),
    });
  }, [props.phrases]);


  return <div ref={host} className="h-full min-h-0 overflow-hidden" />;
}
