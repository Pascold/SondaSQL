import { ArrowDown, ArrowUp } from "lucide-react";

import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { useI18n } from "@/lib/i18n";
import type { Column } from "@/lib/results";

import { defaultLayout, type ColumnLayout } from "./gridLayout";

interface Props {
  open: boolean;
  columns: Column[];
  layout: ColumnLayout;
  onChange: (layout: ColumnLayout) => void;
  onClose: () => void;
}

/** Which columns the grid shows, and in what order. */
export function ColumnsDialog({ open, columns, layout, onChange, onClose }: Props) {
  const { t, tf } = useI18n();
  const shown = layout.order.length - layout.hidden.size;
  const toggle = (id: string, show: boolean) => {
    const hidden = new Set(layout.hidden);
    if (show) hidden.delete(id);
    else if (shown > 1) hidden.add(id);
    onChange({ ...layout, hidden });
  };
  const move = (from: number, to: number) => {
    if (to < 0 || to >= layout.order.length) return;
    const order = [...layout.order];
    const [id] = order.splice(from, 1);
    order.splice(to, 0, id);
    onChange({ ...layout, order });
  };
  return (
    <Dialog open={open} onOpenChange={(next) => !next && onClose()}>
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>{t("grid.columns_title")}</DialogTitle>
          <DialogDescription>{tf("grid.columns_text", { shown, count: columns.length })}</DialogDescription>
        </DialogHeader>
        <ul className="max-h-[55vh] overflow-auto rounded-md border">
          {layout.order.map((id, place) => {
            const column = columns[Number(id)];
            const visible = !layout.hidden.has(id);
            return (
              <li key={id} className="flex h-8 items-center gap-2 border-b px-2 text-xs last:border-b-0">
                <Checkbox
                  id={`column-${id}`}
                  checked={visible}
                  disabled={visible && shown <= 1}
                  onCheckedChange={(checked) => toggle(id, checked === true)}
                />
                <label htmlFor={`column-${id}`} className="flex min-w-0 flex-1 items-baseline gap-2">
                  <span className="truncate font-mono">{column?.name}</span>
                  <span className="truncate text-[11px] text-muted-foreground">{column?.typeName}</span>
                </label>
                <Button
                  size="icon"
                  variant="ghost"
                  className="size-6"
                  disabled={place === 0}
                  title={t("grid.move_up")}
                  onClick={() => move(place, place - 1)}
                >
                  <ArrowUp className="size-3.5" />
                </Button>
                <Button
                  size="icon"
                  variant="ghost"
                  className="size-6"
                  disabled={place === layout.order.length - 1}
                  title={t("grid.move_down")}
                  onClick={() => move(place, place + 1)}
                >
                  <ArrowDown className="size-3.5" />
                </Button>
              </li>
            );
          })}
        </ul>
        <div className="flex items-center justify-end gap-2">
          <Button variant="ghost" className="mr-auto" onClick={() => onChange(defaultLayout(columns.length))}>
            {t("grid.columns_reset")}
          </Button>
          <Button onClick={onClose}>{t("common.close")}</Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}
