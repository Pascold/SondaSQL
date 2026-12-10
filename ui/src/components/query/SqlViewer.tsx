import { sql } from "@codemirror/lang-sql";
import { syntaxHighlighting } from "@codemirror/language";
import { EditorState } from "@codemirror/state";
import { EditorView, lineNumbers } from "@codemirror/view";
import { useEffect, useRef } from "react";

import { highlight, theme } from "./SqlEditor";
import { useDialect } from "./syntax";

/** SQL to read and select, highlighted like the editor. */
export function SqlViewer({ text }: { text: string }) {
  const host = useRef<HTMLDivElement>(null);
  const dialect = useDialect();
  useEffect(() => {
    const view = new EditorView({
      state: EditorState.create({
        doc: text,
        extensions: [
          lineNumbers(),
          sql({ dialect }),
          syntaxHighlighting(highlight),
          theme,
          EditorState.readOnly.of(true),
          EditorView.lineWrapping,
        ],
      }),
      parent: host.current!,
    });
    return () => view.destroy();
  }, [text, dialect]);
  return <div ref={host} className="h-full min-h-0 overflow-hidden" />;
}
