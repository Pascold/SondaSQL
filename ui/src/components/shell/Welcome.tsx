import { Keyboard, Settings } from "lucide-react";

import logo from "../../../../assets/icon/sondasql.svg";
import { Button } from "@/components/ui/button";
import { useI18n } from "@/lib/i18n";
import { type CommandId, useKeysLabels } from "@/lib/keymap";
import { useApp } from "@/stores/app";

interface Props {
  name: string;
  version: string;
}

/** The shortcuts the start tab lists. */
const LISTED: { id: CommandId; label: string }[] = [
  { id: "sessions.open", label: "menu.sessions" },
  { id: "query.new", label: "shell.new_query" },
  { id: "sidebar.toggle", label: "shell.toggle_sidebar" },
  { id: "tab.close", label: "shell.close_tab" },
  { id: "settings.open", label: "menu.settings" },
];

/** The start tab. */
export function Welcome({ name, version }: Props) {
  const { t } = useI18n();
  const keys = useKeysLabels();
  const openSettings = (page: "general" | "shortcuts") => useApp.setState({ settingsPage: page });
  return (
    <div className="flex h-full flex-col items-center justify-center gap-3 p-8 text-center">
      <img src={logo} alt="" className="size-20 opacity-95" draggable={false} />
      <h1 className="text-2xl font-semibold tracking-tight">{name}</h1>
      <p className="max-w-md text-muted-foreground">{t("welcome.tagline")}</p>
      <div className="mt-4 grid grid-cols-[auto_auto] gap-x-6 gap-y-1.5 text-left text-xs text-muted-foreground">
        {LISTED.map(({ id, label }) => (
          <div key={id} className="contents">
            <span>{t(label)}</span>
            <Kbd>{keys(id) || t("shortcuts.none")}</Kbd>
          </div>
        ))}
      </div>
      <p className="mt-3 max-w-sm text-xs text-muted-foreground">{t("welcome.hint")}</p>
      <div className="flex gap-2">
        <Button size="sm" variant="outline" className="h-7 gap-1.5" onClick={() => openSettings("general")}>
          <Settings className="size-3.5" />
          {t("welcome.open_settings")}
        </Button>
        <Button size="sm" variant="outline" className="h-7 gap-1.5" onClick={() => openSettings("shortcuts")}>
          <Keyboard className="size-3.5" />
          {t("welcome.shortcuts")}
        </Button>
      </div>
      <p className="mt-6 text-xs text-muted-foreground/70 tabular-nums">v{version}</p>
    </div>
  );
}

function Kbd({ children }: { children: string }) {
  return (
    <kbd className="justify-self-end rounded border bg-muted px-1.5 font-mono text-[11px] text-foreground/80">
      {children}
    </kbd>
  );
}
