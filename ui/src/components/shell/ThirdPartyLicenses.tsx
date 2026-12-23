import { ChevronRight, Search } from "lucide-react";
import { useEffect, useMemo, useState } from "react";

import attributions from "../../../../ATTRIBUTIONS.md?raw";
import { Markdown } from "@/components/shell/Markdown";
import { Input } from "@/components/ui/input";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";

/** A dependency as scripts/licenses.mjs writes it. */
interface Package {
  name: string;
  version: string;
  license: string;
  repository: string;
  /** Where the source code of this version is, if its license asks to say. */
  source?: string;
  /** Indexes of `Licenses.texts`. */
  texts: number[];
  /** The package has no license file: this is the standard text. */
  standard?: boolean;
}

interface Licenses {
  rust: Package[];
  npm: Package[];
  texts: string[];
}

// Made by `npm run build` (and `npm run dev`); loaded only when shown, so
// the large file stays out of the first screen.
const files = import.meta.glob<{ default: Licenses }>("../../generated/licenses.json");

async function loadLicenses(): Promise<Licenses | null> {
  const load = Object.values(files)[0];
  return load ? (await load()).default : null;
}

type Section = "assets" | "rust" | "npm";

/** The assets of ATTRIBUTIONS.md and the licenses of every Rust crate and
 *  npm package the app is built from. */
export function ThirdPartyLicenses() {
  const { t } = useI18n();
  const [section, setSection] = useState<Section>("assets");
  const [licenses, setLicenses] = useState<Licenses | null | "loading">("loading");

  useEffect(() => {
    let live = true;
    loadLicenses()
      .then((loaded) => live && setLicenses(loaded))
      .catch(() => live && setLicenses(null));
    return () => {
      live = false;
    };
  }, []);

  const count = (list: "rust" | "npm") =>
    licenses && licenses !== "loading" ? ` (${licenses[list].length})` : "";
  const sections: [Section, string][] = [
    ["assets", t("about.section_assets")],
    ["rust", t("about.section_rust") + count("rust")],
    ["npm", t("about.section_npm") + count("npm")],
  ];

  return (
    <div className="flex min-h-0 flex-col gap-3">
      <div role="tablist" className="flex gap-1 rounded-md bg-muted p-1">
        {sections.map(([id, label]) => (
          <button
            key={id}
            type="button"
            role="tab"
            aria-selected={section === id}
            className={cn(
              "flex-1 rounded px-3 py-1 text-sm text-muted-foreground transition-colors",
              section === id && "bg-background font-medium text-foreground shadow-sm",
            )}
            onClick={() => setSection(id)}
          >
            {label}
          </button>
        ))}
      </div>
      {section === "assets" ? (
        <div className="h-[55vh] overflow-auto rounded-md border p-4">
          <Markdown source={attributions} />
        </div>
      ) : licenses === "loading" ? (
        <p className="h-[55vh] p-4 text-sm text-muted-foreground">{t("about.licenses_loading")}</p>
      ) : licenses === null ? (
        <p className="h-[55vh] p-4 text-sm text-muted-foreground">{t("about.licenses_missing")}</p>
      ) : (
        <PackageList key={section} packages={licenses[section]} texts={licenses.texts} />
      )}
    </div>
  );
}

function PackageList({ packages, texts }: { packages: Package[]; texts: string[] }) {
  const { t, tf } = useI18n();
  const [filter, setFilter] = useState("");
  const [open, setOpen] = useState<string | null>(null);
  const shown = useMemo(() => {
    const words = filter.trim().toLowerCase();
    if (!words) return packages;
    return packages.filter((p) => `${p.name} ${p.license}`.toLowerCase().includes(words));
  }, [packages, filter]);

  return (
    <div className="flex h-[55vh] min-h-0 flex-col gap-2">
      <div className="relative">
        <Search className="pointer-events-none absolute top-1/2 left-2.5 size-4 -translate-y-1/2 text-muted-foreground" />
        <Input
          value={filter}
          onChange={(e) => setFilter(e.target.value)}
          placeholder={t("about.licenses_search")}
          className="pl-8"
        />
      </div>
      <div className="min-h-0 flex-1 overflow-auto rounded-md border">
        {shown.length === 0 && <p className="p-3 text-sm text-muted-foreground">{t("about.licenses_none")}</p>}
        {shown.map((p) => {
          const id = `${p.name}@${p.version}`;
          const expanded = open === id;
          return (
            <div key={id} className="border-b border-border/50 last:border-b-0">
              <button
                type="button"
                aria-expanded={expanded}
                className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-sm hover:bg-accent/50"
                onClick={() => setOpen(expanded ? null : id)}
              >
                <ChevronRight
                  className={cn("size-3.5 shrink-0 text-muted-foreground transition-transform", expanded && "rotate-90")}
                />
                <span className="truncate font-medium">{p.name}</span>
                <span className="shrink-0 text-xs text-muted-foreground tabular-nums">{p.version}</span>
                <span className="ml-auto truncate pl-3 text-xs text-muted-foreground">{p.license}</span>
              </button>
              {expanded && (
                <div className="space-y-2 px-3 pb-3 pl-8 text-xs select-text">
                  {p.repository && <p className="text-muted-foreground">{p.repository}</p>}
                  {p.source && (
                    <p className="text-muted-foreground">{tf("about.licenses_source", { url: p.source })}</p>
                  )}
                  {p.standard && <p className="text-muted-foreground">{t("about.licenses_standard")}</p>}
                  {p.texts.map((n) => (
                    <pre key={n} className="overflow-x-auto rounded-md bg-muted p-3 font-mono whitespace-pre-wrap">
                      {texts[n]}
                    </pre>
                  ))}
                </div>
              )}
            </div>
          );
        })}
      </div>
    </div>
  );
}
