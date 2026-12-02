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

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <TooltipProvider delayDuration={400}>
      <App />
    </TooltipProvider>
  </StrictMode>,
);
