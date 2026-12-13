import { Check, Pencil, Search, Star, Trash2, X } from "lucide-react";
import { useEffect, useState } from "react";

import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { adminApi, type Favorite } from "@/lib/admin";
import { useI18n } from "@/lib/i18n";
import { showError, useApp } from "@/stores/app";
import { useQueries } from "@/stores/query";

import { insertIntoEditor } from "./HistoryDialog";

/** The SQL of a query tab to save: the selection, or all of it. */
export function favoriteSql(id: string): string {
  const tab = useQueries.getState().tabs[id];
  if (!tab) return "";
  const { from, to } = tab.selection;
  return (from === to ? tab.text : tab.text.slice(from, to)).trim();
}

/** Favorite queries: search them, click one to add it to the editor,
 *  rename or delete them. */
export function FavoritesDialog() {
  const { t, tf } = useI18n();
  const open = useApp((s) => s.favoritesOpen);
  const [items, setItems] = useState<Favorite[]>([]);
  const [filter, setFilter] = useState("");
  const [renaming, setRenaming] = useState<{ index: number; name: string } | null>(null);

  useEffect(() => {
    if (!open) return;
    setFilter("");
    setRenaming(null);
    adminApi.favorites().then(setItems, showError);
  }, [open]);

  const store = (next: Favorite[]) => adminApi.saveFavorites(next).then(setItems, showError);
  const close = () => useApp.setState({ favoritesOpen: false });
  const needle = filter.trim().toLowerCase();
  const shown = items
    .map((item, index) => ({ item, index }))
    .filter(({ item }) => !needle || item.name.toLowerCase().includes(needle) || item.sql.toLowerCase().includes(needle));

  return (
    <Dialog open={open} onOpenChange={(value) => !value && close()}>
      <DialogContent className="flex h-[min(620px,88vh)] flex-col gap-3 sm:max-w-3xl">
        <DialogHeader>
          <DialogTitle>{t("favorites.title")}</DialogTitle>
          <DialogDescription>{t("favorites.hint")}</DialogDescription>
        </DialogHeader>
        <div className="flex items-center gap-2">
          <div className="relative flex-1">
            <Search className="absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground" />
            <Input
              autoFocus
              value={filter}
              placeholder={t("favorites.filter")}
              className="h-8 pl-8"
              onChange={(e) => setFilter(e.target.value)}
            />
          </div>
          <span className="text-xs whitespace-nowrap text-muted-foreground tabular-nums">
            {tf("favorites.count", { count: items.length })}
          </span>
        </div>
        <div className="min-h-0 flex-1 overflow-auto rounded-md border">
          {shown.length === 0 ? (
            <p className="p-4 text-xs text-muted-foreground">{items.length === 0 ? t("favorites.empty") : t("favorites.nothing")}</p>
          ) : (
            shown.map(({ item, index }) => (
              <div key={`${item.name}-${index}`} className="group flex items-start gap-2 border-b px-3 py-2 last:border-b-0 hover:bg-accent/60">
                <Star className="mt-0.5 size-3.5 shrink-0 fill-amber-400 text-amber-500" />
                {renaming?.index === index ? (
                  <form
                    className="flex flex-1 items-center gap-1"
                    onSubmit={(e) => {
                      e.preventDefault();
                      const name = renaming.name.trim();
                      if (name) store(items.map((f, k) => (k === index ? { ...f, name } : f)));
                      setRenaming(null);
                    }}
                  >
                    <Input
                      autoFocus
                      className="h-7 text-xs"
                      value={renaming.name}
                      onChange={(e) => setRenaming({ index, name: e.target.value })}
                      onKeyDown={(e) => e.key === "Escape" && (e.stopPropagation(), setRenaming(null))}
                    />
                    <Button type="submit" size="icon" variant="ghost" className="size-7">
                      <Check className="size-3.5" />
                    </Button>
                    <Button type="button" size="icon" variant="ghost" className="size-7" onClick={() => setRenaming(null)}>
                      <X className="size-3.5" />
                    </Button>
                  </form>
                ) : (
                  <button
                    type="button"
                    className="flex min-w-0 flex-1 flex-col gap-1 text-left"
                    onClick={() => {
                      if (insertIntoEditor(item.sql)) close();
                    }}
                  >
                    <span className="text-sm font-medium">{item.name}</span>
                    <code className="line-clamp-3 font-mono text-xs whitespace-pre-wrap text-muted-foreground">{item.sql}</code>
                  </button>
                )}
                {renaming?.index !== index && (
                  <div className="flex shrink-0 opacity-0 group-hover:opacity-100">
                    <Button
                      size="icon"
                      variant="ghost"
                      className="size-7"
                      title={t("favorites.rename")}
                      onClick={() => setRenaming({ index, name: item.name })}
                    >
                      <Pencil className="size-3.5" />
                    </Button>
                    <Button
                      size="icon"
                      variant="ghost"
                      className="size-7 text-destructive"
                      title={t("favorites.delete")}
                      onClick={() => store(items.filter((_, k) => k !== index))}
                    >
                      <Trash2 className="size-3.5" />
                    </Button>
                  </div>
                )}
              </div>
            ))
          )}
        </div>
      </DialogContent>
    </Dialog>
  );
}

/** Asks for the name of a new favorite query and saves it. */
export function NewFavoriteDialog() {
  const { t } = useI18n();
  const pending = useApp((s) => s.newFavorite);
  const [name, setName] = useState("");
  useEffect(() => {
    if (pending) setName(pending.sql.split("\n")[0].slice(0, 60));
  }, [pending]);
  if (!pending) return null;
  const close = () => useApp.setState({ newFavorite: null });
  const save = async () => {
    const trimmed = name.trim();
    if (!trimmed) return;
    try {
      const items = await adminApi.favorites();
      await adminApi.saveFavorites([...items, { name: trimmed, sql: pending.sql, created: Math.floor(Date.now() / 1000) }]);
      useApp.getState().setNotice({ key: "favorites.saved", args: { name: trimmed }, ok: true });
      close();
    } catch (error) {
      showError(error);
    }
  };
  return (
    <Dialog open onOpenChange={(value) => !value && close()}>
      <DialogContent className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>{t("favorites.new_title")}</DialogTitle>
          <DialogDescription>{t("favorites.new_hint")}</DialogDescription>
        </DialogHeader>
        <div className="grid gap-1.5">
          <Label htmlFor="favorite-name">{t("favorites.name")}</Label>
          <Input
            id="favorite-name"
            autoFocus
            value={name}
            onFocus={(e) => e.target.select()}
            onChange={(e) => setName(e.target.value)}
            onKeyDown={(e) => e.key === "Enter" && save()}
          />
        </div>
        <pre className="max-h-40 overflow-auto rounded-md border bg-sidebar p-2 font-mono text-xs whitespace-pre-wrap">{pending.sql}</pre>
        <div className="flex justify-end gap-2">
          <Button variant="outline" onClick={close}>
            {t("common.cancel")}
          </Button>
          <Button onClick={save} disabled={!name.trim()}>
            <Star className="size-4" />
            {t("favorites.save")}
          </Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}
