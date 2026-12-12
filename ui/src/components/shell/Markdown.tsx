import type { ReactNode } from "react";

/** Inline marks: **bold**, `code` and [text](url). A link shows its text,
 *  and its address after it when that is a web page the text does not
 *  already name; the app opens no other sites, so it is not clickable. */
function inline(text: string): ReactNode[] {
  const out: ReactNode[] = [];
  const pattern = /\*\*(.+?)\*\*|`([^`]+)`|\[([^\]]+)\]\(([^)]+)\)/g;
  let last = 0;
  for (const m of text.matchAll(pattern)) {
    const at = m.index ?? 0;
    if (at > last) out.push(text.slice(last, at));
    const key = out.length;
    if (m[1] !== undefined) {
      out.push(<strong key={key}>{inline(m[1])}</strong>);
    } else if (m[2] !== undefined) {
      out.push(
        <code key={key} className="rounded bg-muted px-1 py-0.5 font-mono text-[0.85em]">
          {m[2]}
        </code>,
      );
    } else {
      const [label, url] = [m[3], m[4]];
      const shown = /^https?:/.test(url) && !url.includes(label.replace(/`/g, ""));
      out.push(
        <span key={key} title={url}>
          {inline(label)}
          {shown && <span className="text-muted-foreground"> ({url})</span>}
        </span>,
      );
    }
    last = at + m[0].length;
  }
  if (last < text.length) out.push(text.slice(last));
  return out;
}

const cells = (row: string) =>
  row
    .trim()
    .replace(/^\||\|$/g, "")
    .split("|")
    .map((c) => c.trim());

/** A small Markdown view for the documents bundled with the app: headings,
 *  paragraphs, lists, tables, fenced code and inline marks. It builds
 *  elements, never HTML, and knows nothing more than those files use. */
export function Markdown({ source }: { source: string }) {
  const lines = source.replace(/\r\n/g, "\n").split("\n");
  const blocks: ReactNode[] = [];
  let i = 0;
  while (i < lines.length) {
    const line = lines[i];
    const key = blocks.length;
    if (!line.trim()) {
      i++;
    } else if (line.startsWith("```")) {
      const code: string[] = [];
      for (i++; i < lines.length && !lines[i].startsWith("```"); i++) code.push(lines[i]);
      i++;
      blocks.push(
        <pre key={key} className="overflow-x-auto rounded-md bg-muted p-3 font-mono text-xs leading-relaxed">
          {code.join("\n")}
        </pre>,
      );
    } else if (/^#{1,6} /.test(line)) {
      const level = line.indexOf(" ");
      const text = inline(line.slice(level + 1));
      const className = ["text-lg font-semibold", "mt-2 text-base font-semibold", "mt-1 text-sm font-semibold"][
        Math.min(level, 3) - 1
      ];
      blocks.push(
        <p key={key} role="heading" aria-level={level} className={className}>
          {text}
        </p>,
      );
      i++;
    } else if (line.startsWith("|")) {
      const rows: string[][] = [];
      for (; i < lines.length && lines[i].startsWith("|"); i++) {
        if (!/^\|[\s|:-]+\|$/.test(lines[i].trim())) rows.push(cells(lines[i]));
      }
      const [head, ...body] = rows;
      blocks.push(
        <table key={key} className="w-full border-collapse text-left text-xs">
          <thead>
            <tr>
              {head.map((c, n) => (
                <th key={n} className="border-b px-2 py-1 font-medium">
                  {inline(c)}
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {body.map((row, r) => (
              <tr key={r}>
                {row.map((c, n) => (
                  <td key={n} className="border-b border-border/50 px-2 py-1">
                    {inline(c)}
                  </td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>,
      );
    } else if (line.startsWith("- ")) {
      const items: string[] = [];
      for (; i < lines.length && (lines[i].startsWith("- ") || /^ {2}\S/.test(lines[i])); i++) {
        if (lines[i].startsWith("- ")) items.push(lines[i].slice(2));
        else items[items.length - 1] += " " + lines[i].trim();
      }
      blocks.push(
        <ul key={key} className="list-disc space-y-0.5 pl-5">
          {items.map((item, n) => (
            <li key={n}>{inline(item)}</li>
          ))}
        </ul>,
      );
    } else {
      const text: string[] = [];
      for (; i < lines.length && lines[i].trim() && !/^(#{1,6} |```|\||- )/.test(lines[i]); i++) {
        text.push(lines[i].trim());
      }
      blocks.push(<p key={key}>{inline(text.join(" "))}</p>);
    }
  }
  return <div className="space-y-3 text-sm leading-relaxed select-text">{blocks}</div>;
}
