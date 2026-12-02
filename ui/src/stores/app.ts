// Window-wide state: the status bar message and which dialogs are open.
import { create } from "zustand";

/** A status bar message: a text key with placeholders, or a text the Rust
 *  side already translated. */
export type AppNotice = { key: string; args: Record<string, string> } | { text: string };

interface AppStore {
  notice: AppNotice | null;
  setNotice: (notice: AppNotice | null) => void;
  sessionManagerOpen: boolean;
  setSessionManagerOpen: (open: boolean) => void;
}

export const useApp = create<AppStore>((set) => ({
  notice: null,
  setNotice: (notice) => set({ notice }),
  sessionManagerOpen: false,
  setSessionManagerOpen: (sessionManagerOpen) => set({ sessionManagerOpen }),
}));

/** Shows an error from a command in the status bar. */
export function showError(error: unknown) {
  useApp.getState().setNotice({ text: String(error) });
}
