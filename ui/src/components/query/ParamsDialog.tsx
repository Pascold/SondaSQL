import { useEffect, useState } from "react";

import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { useI18n } from "@/lib/i18n";
import { useQueries } from "@/stores/query";

/** The values typed last, by parameter name. */
const STORAGE_KEY = "sondasql.params";

function lastValues(): Record<string, string> {
  try {
    const stored = JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "{}");
    return stored && typeof stored === "object" ? stored : {};
  } catch {
    return {};
  }
}

function keepValues(values: Record<string, string>) {
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify({ ...lastValues(), ...values }));
  } catch {
    // Not keeping them is fine.
  }
}

/** Asks for the values of the named parameters (`:name`) of a run. */
export function ParamsDialog() {
  const { t } = useI18n();
  const asking = useQueries((s) => s.asking);
  const [values, setValues] = useState<Record<string, string>>({});

  useEffect(() => {
    if (!asking) return;
    const last = lastValues();
    setValues(Object.fromEntries(asking.names.map((name) => [name, last[name] ?? ""])));
  }, [asking]);

  const run = () => {
    if (!asking) return;
    keepValues(values);
    useQueries.getState().run(asking.id, asking.mode, values);
  };

  return (
    <Dialog open={asking !== null} onOpenChange={(open) => !open && useQueries.getState().stopAsking()}>
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>{t("params.title")}</DialogTitle>
          <DialogDescription>{t("params.text")}</DialogDescription>
        </DialogHeader>
        <form
          className="grid grid-cols-[minmax(6rem,auto)_1fr] items-center gap-x-3 gap-y-2"
          onSubmit={(e) => {
            e.preventDefault();
            run();
          }}
        >
          {asking?.names.map((name, index) => (
            <div key={name} className="contents">
              <Label htmlFor={`param-${name}`} className="font-mono text-xs">
                :{name}
              </Label>
              <Input
                id={`param-${name}`}
                autoFocus={index === 0}
                value={values[name] ?? ""}
                spellCheck={false}
                className="h-8 font-mono text-xs"
                onChange={(e) => setValues({ ...values, [name]: e.target.value })}
                onKeyDown={(e) => {
                  if (e.key === "Enter") {
                    e.preventDefault();
                    run();
                  }
                }}
              />
            </div>
          ))}
        </form>
        <DialogFooter>
          <Button variant="outline" onClick={() => useQueries.getState().stopAsking()}>
            {t("common.cancel")}
          </Button>
          <Button onClick={run}>{t("params.run")}</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
