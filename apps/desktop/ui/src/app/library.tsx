import { createContext, useContext, useMemo, useState, type ReactNode } from "react";
import type { Transcript } from "../ipc/bindings";
import { invokeCommand } from "../ipc/client";

type LibraryState = {
  transcripts: Transcript[];
  hasTranscripts: boolean;
  selected: Transcript | null;
  openAt: string | null;
  addFromNames: (names: string[]) => Promise<Transcript[]>;
  addPaste: (text: string) => Promise<Transcript[]>;
  loadSample: () => Promise<Transcript[]>;
  openTranscript: (id: string, timestamp?: string) => void;
  clearTranscript: () => void;
};

const LibraryContext = createContext<LibraryState | null>(null);

export function LibraryProvider({ children }: { children: ReactNode }) {
  const [transcripts, setTranscripts] = useState<Transcript[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [openAt, setOpenAt] = useState<string | null>(null);

  const value = useMemo<LibraryState>(
    () => ({
      transcripts,
      hasTranscripts: transcripts.length > 0,
      selected: transcripts.find((item) => item.id === selectedId) ?? null,
      openAt,
      async addFromNames(names: string[]) {
        const next = await invokeCommand<Transcript[]>("import_files", { names });
        setTranscripts((current) => [...current, ...next]);
        return next;
      },
      async addPaste(text: string) {
        const next = await invokeCommand<Transcript[]>("import_paste", { text });
        setTranscripts((current) => [...current, ...next]);
        return next;
      },
      async loadSample() {
        const found = await invokeCommand<Transcript[]>("import_scan_downloads");
        await invokeCommand<Transcript[]>("import_files", {
          names: found.map((item) => item.title),
        });
        setTranscripts(found);
        return found;
      },
      openTranscript(id: string, timestamp?: string) {
        setSelectedId(id);
        setOpenAt(timestamp ?? null);
      },
      clearTranscript() {
        setSelectedId(null);
        setOpenAt(null);
      },
    }),
    [transcripts, selectedId, openAt],
  );

  return <LibraryContext.Provider value={value}>{children}</LibraryContext.Provider>;
}

export function useLibrary(): LibraryState {
  const value = useContext(LibraryContext);
  if (!value) {
    throw new Error("MuteScroll Desktop library is not ready.");
  }
  return value;
}
