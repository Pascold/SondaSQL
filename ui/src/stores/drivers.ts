// The database types SondaSQL has, and what each of them offers: the
// user interface shows only what the database of a connection has.
import { create } from "zustand";

import { sessionsApi, type DriverInfo } from "@/lib/sessions";
import type { ConnId } from "@/lib/worker";

import { connectionOf, useConnections } from "./connections";

interface DriversStore {
  list: DriverInfo[];
  load: () => Promise<void>;
}

export const useDrivers = create<DriversStore>((set) => ({
  list: [],
  async load() {
    try {
      set({ list: await sessionsApi.drivers() });
    } catch {
      // Without the list every feature stays shown, as before.
    }
  },
}));

/** What the database type `id` offers; `undefined` before the list came. */
export function driverInfo(list: DriverInfo[], id: string | undefined): DriverInfo | undefined {
  return list.find((d) => d.id === id);
}

/** What the database of connection `conn` offers. */
export function useDriver(conn: ConnId | undefined): DriverInfo | undefined {
  const id = useConnections((s) => connectionOf(s.list, conn)?.session.driver);
  return useDrivers((s) => driverInfo(s.list, id));
}
