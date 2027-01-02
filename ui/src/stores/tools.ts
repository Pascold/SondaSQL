// Ready queries and operations from the tree.
import { releaseLists, resultsApi, type StructureInfo } from "@/lib/results";
import { toolsApi, type QueryKind } from "@/lib/tools";
import { externalRequests, onWorkerEvent, requestId, type ConnId, type ObjectKind } from "@/lib/worker";

import { showError } from "./app";
import { connectionOf, useConnections } from "./connections";
import { useQueries } from "./query";
import { useTabs } from "./tabs";

/** The structure of an object, read for a moment; its lists are let go. */
export function loadStructure(conn: ConnId, database: string, name: string, kind: ObjectKind): Promise<StructureInfo> {
  const request = requestId();
  externalRequests.add(request);
  return new Promise((resolve, reject) => {
    const stop = onWorkerEvent((event) => {
      if (event.type !== "structure" || event.request !== request) return;
      stop();
      externalRequests.delete(request);
      if ("Ok" in event.result) {
        releaseLists(event.result.Ok);
        resolve(event.result.Ok);
      } else {
        reject(event.result.Err);
      }
    });
    resultsApi.loadStructure(conn, request, database, name, kind).catch((error) => {
      stop();
      externalRequests.delete(request);
      reject(error);
    });
  });
}

/** Opens a query tab with a ready query on a table or view. */
export async function openQueryTemplate(
  conn: ConnId,
  database: string,
  name: string,
  objectKind: ObjectKind,
  kind: QueryKind,
) {
  const connection = connectionOf(useConnections.getState().list, conn);
  if (!connection) return;
  try {
    const info = await loadStructure(conn, database, name, objectKind);
    const text = await toolsApi.queryTemplate(
      connection.session.driver,
      database,
      name,
      info.structure.columns,
      info.primaryKey,
      kind,
    );
    useTabs.getState().openQuery(conn, database, text);
  } catch (error) {
    showError(error);
  }
}

/** Formats the selection of a query editor, or all of it. */
export async function formatQuery(id: string) {
  const queries = useQueries.getState();
  const tab = queries.tabs[id];
  if (!tab) return;
  const { from, to } = tab.selection;
  const whole = from === to;
  const part = whole ? tab.text : tab.text.slice(from, to);
  try {
    const driver = connectionOf(useConnections.getState().list, tab.conn)?.session.driver ?? null;
    const formatted = await toolsApi.format(part, driver);
    const now = useQueries.getState().tabs[id];
    // Typed while formatting: the newer text stays.
    if (!now || now.text !== tab.text || formatted === part) return;
    queries.setText(id, whole ? formatted : tab.text.slice(0, from) + formatted + tab.text.slice(to));
  } catch (error) {
    showError(error);
  }
}
