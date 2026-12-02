// Applies the light or dark theme to the page and the window frame.
import { getCurrentWindow } from "@tauri-apps/api/window";

import type { Theme } from "./api";

const dark = window.matchMedia("(prefers-color-scheme: dark)");

export function resolveTheme(theme: Theme): "dark" | "light" {
  if (theme === "system") return dark.matches ? "dark" : "light";
  return theme;
}

/** Applies `theme` and follows the system while it is "system". Returns a
 *  function that stops following. */
export function applyTheme(theme: Theme): () => void {
  const apply = () => {
    document.documentElement.classList.toggle("dark", resolveTheme(theme) === "dark");
  };
  apply();
  getCurrentWindow()
    .setTheme(theme === "system" ? null : theme)
    .catch(() => {});
  dark.addEventListener("change", apply);
  return () => dark.removeEventListener("change", apply);
}
