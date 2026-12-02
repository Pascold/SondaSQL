import logo from "../../../../assets/icon/sondasql.svg";
import { useI18n } from "@/lib/i18n";
import { shortcutLabel } from "@/lib/platform";

interface Props {
  name: string;
  version: string;
}

/** The start tab. */
export function Welcome({ name, version }: Props) {
  const { t } = useI18n();
  return (
    <div className="flex h-full flex-col items-center justify-center gap-3 p-8 text-center">
      <img src={logo} alt="" className="size-20 opacity-95" draggable={false} />
      <h1 className="text-2xl font-semibold tracking-tight">{name}</h1>
      <p className="max-w-md text-muted-foreground">{t("welcome.tagline")}</p>
      <div className="mt-4 grid grid-cols-[auto_auto] gap-x-6 gap-y-1.5 text-left text-xs text-muted-foreground">
        <span>{t("menu.settings")}</span>
        <Kbd>{shortcutLabel("Ctrl+,")}</Kbd>
        <span>{t("shell.toggle_sidebar")}</span>
        <Kbd>{shortcutLabel("Ctrl+B")}</Kbd>
        <span>{t("shell.close_tab")}</span>
        <Kbd>{shortcutLabel("Ctrl+W")}</Kbd>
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
