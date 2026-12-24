/**
 * One shared view of the downloadable components for the whole app: the
 * Components panel, onboarding, Home and the status footer read it.
 *
 * In the app, rows come from `components_list` and live updates from the
 * `components://progress` event (lane L2). In the browser preview the mock
 * IPC answers `components_list` and the store polls while something moves.
 */
import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import type { CommandName } from "../../ipc/bindings";
import { EVENTS } from "../../ipc/bindings";
import { errorText, inTauri, invokeCommand, invokeOptional, listenEvent } from "../../ipc/client";
import {
  applyProgress,
  isBusy,
  summarize,
  ThroughputMeter,
  toComponentRows,
  toProgressEvent,
  type ComponentRow,
  type PanelSummary,
} from "./components-model";

export type ComponentCommand =
  | "components_start"
  | "components_pause"
  | "components_resume"
  | "components_cancel"
  | "components_verify"
  | "components_remove";

type ComponentsState = {
  rows: ComponentRow[];
  summary: PanelSummary;
  loaded: boolean;
  error: string | null;
  refresh: () => Promise<void>;
  run: (command: ComponentCommand, id: string) => Promise<boolean>;
  startMany: (ids: string[]) => Promise<void>;
  pauseAll: () => Promise<void>;
  resumeAll: () => Promise<void>;
  /**
   * Moves every component. With `path` null the core opens its own folder
   * dialog (the window has no dialog JavaScript API). Resolves to the new
   * folder, or null when nothing moved (cancelled or failed).
   */
  moveTo: (path: string | null) => Promise<string | null>;
  /** Uses a model file from disk; with `path` null the core opens its own file dialog. */
  importFile: (id: string, path: string | null) => Promise<boolean>;
  clearError: () => void;
  /** "Wait for Wi-Fi" on a metered connection: remembered until the app closes (UX3-10). */
  meteredDeferred: boolean;
  deferMetered: () => void;
  /** "Download now" on a metered connection: every held row starts (`components_allow_metered`). */
  allowMetered: () => Promise<void>;
};

const ComponentsContext = createContext<ComponentsState | null>(null);

const POLL_MS = 700;

export function ComponentsProvider({ children }: { children: ReactNode }) {
  const [rows, setRows] = useState<ComponentRow[]>([]);
  const [loaded, setLoaded] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // Whether the last `components_list` answer had something moving. The
  // preview polls on this, not on event-driven rows, so a progress event
  // never starts a poll that would overwrite it.
  const [listBusy, setListBusy] = useState(false);
  const [meteredDeferred, setMeteredDeferred] = useState(false);
  const meter = useRef(new ThroughputMeter());
  const rowsRef = useRef<ComponentRow[]>([]);

  const commit = useCallback((next: ComponentRow[]) => {
    const measured = meter.current.observe(next, Date.now());
    rowsRef.current = measured;
    setRows(measured);
  }, []);

  const refresh = useCallback(async () => {
    try {
      const raw = await invokeCommand<unknown>("components_list");
      const next = toComponentRows(raw);
      setListBusy(next.some((row) => isBusy(row.status)));
      commit(next);
      setLoaded(true);
    } catch (problem) {
      setError(errorText(problem) || null);
      setLoaded(true);
    }
  }, [commit]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  // Live progress from the Rust manager.
  useEffect(() => {
    let stop: (() => void) | null = null;
    let disposed = false;
    void listenEvent<unknown>(EVENTS.componentsProgress, (payload) => {
      const event = toProgressEvent(payload);
      if (!event) {
        return;
      }
      const current = rowsRef.current;
      const known = current.find((row) => row.id === event.id);
      if (!known) {
        void refresh();
        return;
      }
      commit(applyProgress(current, event));
      if (
        inTauri() &&
        known.status !== event.status &&
        (event.status === "ready" || event.status === "failed")
      ) {
        // Ready rows gain their folder and size; failed rows their message.
        void refresh();
      }
    }).then((unlisten) => {
      if (disposed) {
        unlisten();
      } else {
        stop = unlisten;
      }
    });
    return () => {
      disposed = true;
      stop?.();
    };
  }, [commit, refresh]);

  // The browser preview has no event source: poll while something moves.
  useEffect(() => {
    if (inTauri() || !listBusy) {
      return;
    }
    const timer = window.setInterval(() => {
      void refresh();
    }, POLL_MS);
    return () => window.clearInterval(timer);
  }, [listBusy, refresh]);

  const run = useCallback(
    async (command: ComponentCommand, id: string) => {
      try {
        await invokeCommand(command as CommandName, { id });
        await refresh();
        return true;
      } catch (problem) {
        setError(errorText(problem) || command);
        await refresh();
        return false;
      }
    },
    [refresh],
  );

  const startMany = useCallback(
    async (ids: string[]) => {
      for (const id of ids) {
        const row = rowsRef.current.find((item) => item.id === id);
        if (!row || row.status === "ready" || isBusy(row.status)) {
          continue;
        }
        const command: ComponentCommand =
          row.status === "paused" || (row.status === "queued" && row.received > 0)
            ? "components_resume"
            : "components_start";
        try {
          await invokeCommand(command, { id });
        } catch (problem) {
          setError(errorText(problem) || command);
        }
      }
      await refresh();
    },
    [refresh],
  );

  const pauseAll = useCallback(async () => {
    for (const row of rowsRef.current) {
      if (row.status === "downloading" || row.status === "waiting") {
        try {
          await invokeCommand("components_pause", { id: row.id });
        } catch (problem) {
          setError(errorText(problem) || "components_pause");
        }
      }
    }
    await refresh();
  }, [refresh]);

  const resumeAll = useCallback(async () => {
    await startMany(
      rowsRef.current
        .filter((row) => row.status === "paused" || row.status === "failed")
        .map((row) => row.id),
    );
  }, [startMany]);

  const moveTo = useCallback(
    async (path: string | null) => {
      const before = componentsFolder(rowsRef.current);
      try {
        // Lane L2's command moves every file and keeps the folder in Settings for the next start.
        const raw = await invokeCommand<unknown>("components_move", { dir: path });
        await refresh();
        return movedFolder(before, raw, componentsFolder(rowsRef.current));
      } catch (problem) {
        setError(errorText(problem) || "components_move");
        return null;
      }
    },
    [refresh],
  );

  const importFile = useCallback(
    async (id: string, path: string | null) => {
      try {
        await invokeCommand("components_import_file", { id, path });
        await refresh();
        return true;
      } catch (problem) {
        setError(errorText(problem) || "components_import_file");
        return false;
      }
    },
    [refresh],
  );

  const allowMetered = useCallback(async () => {
    setMeteredDeferred(false);
    try {
      await invokeOptional("components_allow_metered");
    } catch {
      // The rows keep waiting; the question stays.
    }
    await refresh();
  }, [refresh]);

  const value = useMemo<ComponentsState>(
    () => ({
      rows,
      summary: summarize(rows),
      loaded,
      error,
      refresh,
      run,
      startMany,
      pauseAll,
      resumeAll,
      moveTo,
      importFile,
      clearError: () => setError(null),
      meteredDeferred,
      deferMetered: () => setMeteredDeferred(true),
      allowMetered,
    }),
    [rows, loaded, error, refresh, run, startMany, pauseAll, resumeAll, moveTo, importFile, meteredDeferred, allowMetered],
  );

  return <ComponentsContext.Provider value={value}>{children}</ComponentsContext.Provider>;
}

export function useComponents(): ComponentsState {
  const value = useContext(ComponentsContext);
  if (!value) {
    throw new Error("MuteScroll Desktop components are not ready.");
  }
  return value;
}

/** The folder the components live in, from the first row that names one. */
export function componentsFolder(rows: ComponentRow[]): string | null {
  return rows.find((row) => row.folder)?.folder ?? null;
}

/**
 * The folder after a `components_move`: the returned row's folder, else the
 * listed one. Null when it did not change (the dialog was cancelled).
 */
export function movedFolder(before: string | null, raw: unknown, after: string | null): string | null {
  const returned = toComponentRows(raw)[0]?.folder ?? null;
  const folder = returned ?? after;
  if (!folder || (before && sameFolder(folder, before))) {
    return null;
  }
  return folder;
}

function sameFolder(a: string, b: string): boolean {
  const clean = (value: string) => value.replace(/[\\/]+$/, "").toLowerCase();
  return clean(a) === clean(b);
}
