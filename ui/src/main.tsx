import { StrictMode } from "react";
import { createRoot } from "react-dom/client";

import { App } from "@/app/App";
import { TooltipProvider } from "@/components/ui/tooltip";

import "./index.css";

// Only text fields and the browser's own menus would use the context menu;
// SondaSQL brings its own where one makes sense.
document.addEventListener("contextmenu", (event) => {
  const target = event.target as HTMLElement | null;
  if (!target?.closest("input, textarea, .selectable")) event.preventDefault();
});

// Keys the web view would handle as a browser: reloading (it would lose the
// open connections), printing, searching the page and so on. SondaSQL
// gives some of them its own meaning.
const BROWSER_KEYS = new Set(["f3", "f5", "f7", "mod+r", "mod+shift+r", "mod+p", "mod+f", "mod+g", "mod+u", "mod+j"]);
// The SQL editor searches with these itself.
const EDITOR_KEYS = new Set(["f3", "mod+f", "mod+g", "mod+shift+g"]);
window.addEventListener(
  "keydown",
  (event) => {
    const key = event.key.toLowerCase();
    const mod = event.ctrlKey || event.metaKey;
    const name = mod ? `mod+${event.shiftKey ? "shift+" : ""}${key}` : key;
    const inEditor = (event.target as HTMLElement | null)?.closest?.(".cm-editor");
    if (inEditor && EDITOR_KEYS.has(name)) return;
    if (BROWSER_KEYS.has(name)) event.preventDefault();
  },
  { capture: true },
);

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <TooltipProvider delayDuration={400}>
      <App />
    </TooltipProvider>
  </StrictMode>,
);
