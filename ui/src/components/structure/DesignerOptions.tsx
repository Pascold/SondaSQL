import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import type { TableDesign, TableOptions } from "@/lib/design";
import { useI18n } from "@/lib/i18n";
import { useDesigner } from "@/stores/designer";

import type { Choices } from "./TableDesigner";

/** Engine, character set and collation, comment, and what the designer
 *  keeps as it is. */
export function OptionsSection(props: { tab: string; draft: TableDesign; choices: Choices; readOnly: boolean }) {
  const { tab, draft, choices, readOnly } = props;
  const { t } = useI18n();
  const set = (change: Partial<TableOptions>) =>
    useDesigner.getState().edit(tab, (d) => ({ ...d, options: { ...d.options, ...change } }));
  const { options } = draft;
  return (
    <div className="grid max-w-3xl grid-cols-[10rem_1fr] items-center gap-x-4 gap-y-3 p-4 text-sm">
      <datalist id={`${tab}-engines`}>
        {choices.engines.map((engine) => (
          <option key={engine} value={engine} />
        ))}
      </datalist>
      <datalist id={`${tab}-table-collations`}>
        {[...choices.collations.keys()].map((name) => (
          <option key={name} value={name} />
        ))}
      </datalist>

      {choices.tableOptions && (
      <>
      <Label htmlFor={`${tab}-engine`}>{t("design.engine")}</Label>
      <Input
        id={`${tab}-engine`}
        className="h-8 w-64 font-mono text-xs"
        list={`${tab}-engines`}
        value={options.engine}
        disabled={readOnly}
        placeholder={t("design.server_default")}
        onChange={(e) => set({ engine: e.target.value })}
      />

      <Label htmlFor={`${tab}-collation`}>{t("design.collation")}</Label>
      <div className="flex items-center gap-2">
        <Input
          id={`${tab}-collation`}
          className="h-8 w-64 font-mono text-xs"
          list={`${tab}-table-collations`}
          value={options.collation}
          disabled={readOnly}
          placeholder={t("design.server_default")}
          onChange={(e) => {
            const collation = e.target.value;
            set({ collation, charset: choices.collations.get(collation) ?? (collation ? options.charset : "") });
          }}
        />
        {options.charset && <span className="font-mono text-xs text-muted-foreground">{options.charset}</span>}
      </div>
      </>
      )}

      {choices.comments && (
      <>
      <Label htmlFor={`${tab}-comment`} className="self-start pt-2">
        {t("design.comment")}
      </Label>
      <textarea
        id={`${tab}-comment`}
        className="min-h-20 rounded-md border bg-transparent px-3 py-2 text-xs shadow-xs outline-none focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50 disabled:opacity-50"
        value={options.comment}
        disabled={readOnly}
        onChange={(e) => set({ comment: e.target.value })}
      />
      </>
      )}

      {options.other && (
        <>
          <Label className="self-start pt-0.5">{t("design.other_options")}</Label>
          <p className="selectable font-mono text-xs break-all text-muted-foreground">{options.other}</p>
        </>
      )}
      {draft.otherDefinitions.length > 0 && (
        <>
          <Label className="self-start pt-0.5">{t("design.other_definitions")}</Label>
          <div className="selectable space-y-1 font-mono text-xs text-muted-foreground">
            {draft.otherDefinitions.map((definition) => (
              <p key={definition}>{definition}</p>
            ))}
          </div>
        </>
      )}
    </div>
  );
}
