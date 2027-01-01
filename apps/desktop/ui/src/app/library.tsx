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
import { Button } from "@astryxdesign/core/Button";
import { Dialog, DialogHeader } from "@astryxdesign/core/Dialog";
import { Layout, LayoutContent, LayoutFooter } from "@astryxdesign/core/Layout";
import { List, ListItem } from "@astryxdesign/core/List";
import { HStack, VStack } from "@astryxdesign/core/Stack";
import { StatusDot } from "@astryxdesign/core/StatusDot";
import { Text } from "@astryxdesign/core/Text";
import { catalogs, fill, languageOf, pluralForm, useCopy, type Copy } from "../copy";
import { kindText } from "../copy/kinds";
import type { ImportItem, ImportReport, Library, Transcript } from "../ipc/bindings";
import {
  importedTranscripts,
  toDownloadsScan,
  toImportReport,
  toLibraries,
  toLibrary,
  toTranscripts,
} from "../ipc/adapters";
import { EVENTS } from "../ipc/bindings";
import { stampFromMs } from "../ipc/adapters";
import {
  fileName,
  inTauri,
  invokeCommand,
  invokeOptional,
  listenEvent,
  onFileDrop,
  pickTranscriptFiles,
} from "../ipc/client";
import { answeredCounts, importRow, NearDuplicates, type DuplicateAnswer } from "./NearDuplicates";
import sampleEn from "../../../resources/samples/en/sample-interview.txt?raw";
import sampleEl from "../../../resources/samples/el/sample-talk.txt?raw";

/** Where an import started. Drops and clipboard pastes outside a screen get the summary dialog. */
export type ImportSource = "files" | "drop" | "paste" | "clipboard" | "sample" | "downloads";

function needsDialog(source: ImportSource): boolean {
  return source === "drop" || source === "clipboard";
}

/** A question scope handed from the Reader to Ask ("Ask about this transcript", "Summarize"). */
export type AskScope = { transcriptId: string; title: string; summary: boolean };

type LibraryState = {
  libraries: Library[];
  transcripts: Transcript[];
  hasTranscripts: boolean;
  selected: Transcript | null;
  openAt: string | null;
  busy: boolean;
  dragging: boolean;
  lastReport: ImportReport | null;
  lastSource: ImportSource | null;
  /** Answers to "Looks like the same transcript", by the new transcript's id (both screens). */
  duplicateAnswers: Readonly<Record<string, DuplicateAnswer>>;
  answerDuplicate: (id: string, answer: DuplicateAnswer) => void;
  refresh: () => Promise<void>;
  /** Browser preview: file names. Tauri: file paths. Kept for older callers. */
  addFromNames: (names: string[]) => Promise<Transcript[]>;
  addPaths: (paths: string[], source?: ImportSource, library?: string | null) => Promise<ImportReport>;
  /** Tauri: the core's file dialog (`import_choose`). `null` when no native chooser is available. */
  chooseFiles: (title: string, filterName: string) => Promise<ImportReport | null>;
  importProgress: { done: number; total: number; file: string } | null;
  addPaste: (text: string, title?: string, source?: ImportSource) => Promise<Transcript[]>;
  loadSample: () => Promise<Transcript[]>;
  scanDownloads: () => Promise<string[]>;
  removeSample: () => Promise<void>;
  openTranscript: (id: string, timestamp?: string) => void;
  clearTranscript: () => void;
  titleOf: (id: string) => string;
  askScope: AskScope | null;
  setAskScope: (scope: AskScope | null) => void;
  /**
   * Bumped when a `mutescroll-desktop://open?transcript=…&t=…` link arrives (`app://navigate`).
   * `selected` and `openAt` already point at that line; the shell shows the Reader when it changes.
   */
  openRequest: number;
};

const LibraryContext = createContext<LibraryState | null>(null);

/** True when the text looks like a MuteScroll export (timestamped lines or a Markdown transcript). */
export function looksLikeTranscript(text: string): boolean {
  const lines = text
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean);
  if (lines.length < 2) {
    return false;
  }
  const stamped = lines.filter((line) => /^(\*\*)?\[?\d{1,2}:\d{2}(:\d{2})?\]?/.test(line)).length;
  return stamped >= 2 || (stamped >= 1 && /^#\s/.test(lines[0]));
}

/** "1 passage · ready to search", "12 passages · ready to search". */
export function passagesText(count: number, copy: Copy): string {
  const one = pluralForm(count, languageOf(copy)) === "one";
  return `${count} ${one ? copy.importPassageReadyOne : copy.importPassagesReady}`;
}

export function outcomeLabel(item: ImportItem, copy: Copy): string {
  switch (item.outcome) {
    case "added":
      return item.passages != null
        ? passagesText(item.passages, copy)
        : copy.addReady;
    case "updated":
      return item.upgraded ? copy.qaUpgraded : copy.importUpdated;
    case "duplicate":
      return copy.importDuplicate;
    default:
      // The UI's own sentence for the core's kind; the core's English only in the English UI.
      return (
        kindText(copy, "importReason", item.reason_kind) ??
        (copy === catalogs.en ? item.reason : null) ??
        copy.importRejected
      );
  }
}

export function reportCounts(report: ImportReport) {
  const counts = { added: 0, updated: 0, duplicate: 0, rejected: 0 };
  for (const item of report.items) {
    counts[item.outcome] += 1;
  }
  return counts;
}

function mergeTranscripts(current: Transcript[], next: Transcript[]): Transcript[] {
  const byId = new Map(current.map((item) => [item.id, item]));
  for (const item of next) {
    byId.set(item.id, { ...byId.get(item.id), ...item });
  }
  return [...byId.values()];
}

/**
 * The sample library as this PC knows it. The core imports the two sample files like any other
 * file (no sample flag), so the UI remembers their ids and the library it made for them.
 */
export type SampleRecord = { transcripts: string[]; library: string | null };

const SAMPLE_KEY = "ms_desktop_sample";

export function loadSampleRecord(): SampleRecord {
  try {
    const raw = window.localStorage.getItem(SAMPLE_KEY);
    const parsed = raw ? (JSON.parse(raw) as Partial<SampleRecord>) : {};
    return {
      transcripts: Array.isArray(parsed.transcripts) ? parsed.transcripts.filter((id): id is string => typeof id === "string") : [],
      library: typeof parsed.library === "string" ? parsed.library : null,
    };
  } catch {
    return { transcripts: [], library: null };
  }
}

function saveSampleRecord(record: SampleRecord) {
  try {
    if (record.transcripts.length === 0 && !record.library) {
      window.localStorage.removeItem(SAMPLE_KEY);
    } else {
      window.localStorage.setItem(SAMPLE_KEY, JSON.stringify(record));
    }
  } catch {
    // The in-memory record still marks the sample for this session.
  }
}

/** Marks the sample transcripts and the sample library from the record. */
export function markSamples(
  transcripts: Transcript[],
  libraries: Library[],
  record: SampleRecord,
): { transcripts: Transcript[]; libraries: Library[] } {
  const ids = new Set(record.transcripts);
  return {
    transcripts: transcripts.map((item) => (ids.has(item.id) && !item.is_sample ? { ...item, is_sample: true } : item)),
    libraries: libraries.map((item) =>
      record.library && item.id === record.library && !item.is_sample ? { ...item, is_sample: true } : item,
    ),
  };
}

/**
 * The built-in library's name comes from the core in English ("All transcripts"); while the
 * person has not renamed it, every screen shows the catalog's name in the UI language.
 */
export const CORE_DEFAULT_LIBRARY_NAME = "All transcripts";

export function localizeDefaultLibrary(libraries: Library[], copy: Copy): Library[] {
  return libraries.map((item) =>
    item.is_default && (item.name === CORE_DEFAULT_LIBRARY_NAME || !item.name)
      ? { ...item, name: copy.librariesAllTranscripts }
      : item,
  );
}

/** Transcripts of one library: every transcript for "All transcripts", members for the rest. */
export function membersOf(library: Library, transcripts: Transcript[]): Transcript[] {
  if (library.is_default) {
    return transcripts;
  }
  return transcripts.filter(
    (item) => item.libraries?.includes(library.id) || library.transcript_ids?.includes(item.id),
  );
}

function editableTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) {
    return false;
  }
  return Boolean(target.closest("input, textarea, select, [contenteditable=''], [contenteditable='true']"));
}

export function LibraryProvider({ children }: { children: ReactNode }) {
  const copy = useCopy();
  const [libraries, setLibraries] = useState<Library[]>([]);
  const [transcripts, setTranscripts] = useState<Transcript[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [openAt, setOpenAt] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [dragging, setDragging] = useState(false);
  const [lastReport, setLastReport] = useState<ImportReport | null>(null);
  const [lastSource, setLastSource] = useState<ImportSource | null>(null);
  const [duplicateAnswers, setDuplicateAnswers] = useState<Record<string, DuplicateAnswer>>({});
  const answerDuplicate = useCallback((id: string, answer: DuplicateAnswer) => {
    setDuplicateAnswers((current) => ({ ...current, [id]: answer }));
  }, []);
  const [summaryOpen, setSummaryOpen] = useState(false);
  const [pasteDraft, setPasteDraft] = useState<string | null>(null);
  const [askScope, setAskScope] = useState<AskScope | null>(null);
  const [openRequest, setOpenRequest] = useState(0);
  const [importProgress, setImportProgress] = useState<{ done: number; total: number; file: string } | null>(null);
  const [sampleRecord, setSampleRecord] = useState<SampleRecord>(loadSampleRecord);
  const transcriptsRef = useRef<Transcript[]>([]);
  transcriptsRef.current = transcripts;
  const librariesRef = useRef<Library[]>([]);
  librariesRef.current = libraries;
  const listSupported = useRef(true);

  const refresh = useCallback(async () => {
    try {
      setLibraries(toLibraries(await invokeCommand("library_list")));
    } catch {
      // Libraries stay as they were; the next refresh tries again.
    }
    if (!listSupported.current) {
      return;
    }
    try {
      const listed = await invokeOptional("transcript_list");
      if (listed === undefined) {
        listSupported.current = false;
        return;
      }
      setTranscripts(toTranscripts(listed));
    } catch {
      // Keep the transcripts this session already knows about.
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  // Deep links from the shell: open the Reader at that second.
  useEffect(() => {
    let stop: (() => void) | null = null;
    let cancelled = false;
    void listenEvent<{ transcript?: string; t?: number }>(EVENTS.appNavigate, (payload) => {
      if (typeof payload?.transcript !== "string" || !payload.transcript) {
        return;
      }
      setSelectedId(payload.transcript);
      setOpenAt(typeof payload.t === "number" && payload.t > 0 ? stampFromMs(payload.t * 1000) : null);
      setOpenRequest((current) => current + 1);
    }).then((unlisten) => {
      if (cancelled) {
        unlisten();
      } else {
        stop = unlisten;
      }
    });
    return () => {
      cancelled = true;
      stop?.();
    };
  }, []);

  // `import://progress` from the core: one event per file, `done` of `total`.
  useEffect(() => {
    let stop: (() => void) | null = null;
    let cancelled = false;
    void listenEvent<{ done?: number; total?: number; file?: string }>(EVENTS.importProgress, (payload) => {
      if (typeof payload?.done === "number" && typeof payload.total === "number" && payload.total > 1) {
        if (payload.done >= payload.total) {
          // The last file is in: show the new transcripts even when the import was not started
          // from this page (the progress line clears itself).
          setImportProgress(null);
          void refresh();
        } else {
          setImportProgress({ done: payload.done, total: payload.total, file: payload.file ?? "" });
        }
      }
    }).then((unlisten) => {
      if (cancelled) {
        unlisten();
      } else {
        stop = unlisten;
      }
    });
    return () => {
      cancelled = true;
      stop?.();
    };
  }, [refresh]);

  const finishImport = useCallback(
    async (raw: unknown, files: string[], source: ImportSource): Promise<ImportReport> => {
      const known = new Set(transcriptsRef.current.map((item) => item.id));
      const report = toImportReport(raw, files, known);
      setTranscripts((current) => mergeTranscripts(current, importedTranscripts(report)));
      setLastReport(report);
      setLastSource(source);
      if (needsDialog(source)) {
        setSummaryOpen(true);
      }
      await refresh();
      return report;
    },
    [refresh],
  );

  const runImport = useCallback(
    async (source: ImportSource, files: string[], call: () => Promise<unknown>): Promise<ImportReport> => {
      setBusy(true);
      try {
        return await finishImport(await call(), files, source);
      } catch (cause) {
        const report: ImportReport = {
          items: (files.length > 0 ? files : [""]).map((file) => ({
            file,
            outcome: "rejected",
            transcript: null,
            reason: typeof cause === "string" ? cause : copy.importFailed,
            passages: null,
          })),
        };
        setLastReport(report);
        setLastSource(source);
        if (needsDialog(source)) {
          setSummaryOpen(true);
        }
        return report;
      } finally {
        setBusy(false);
        setImportProgress(null);
      }
    },
    [copy.importFailed, finishImport],
  );

  const addPaths = useCallback(
    (paths: string[], source: ImportSource = "files", library: string | null = null) => {
      const names = paths.map(fileName);
      return runImport(source, names, () =>
        invokeCommand("import_files", { paths, names: paths, library }),
      );
    },
    [runImport],
  );

  const chooseFiles = useCallback(
    async (title: string, filterName: string): Promise<ImportReport | null> => {
      if (!inTauri()) {
        return null;
      }
      setBusy(true);
      let raw: unknown;
      try {
        raw = await invokeOptional("import_choose", { library: null });
      } catch {
        raw = undefined;
      } finally {
        setBusy(false);
      }
      if (raw !== undefined) {
        return finishImport(raw, [], "files");
      }
      const picked = await pickTranscriptFiles(title, filterName);
      if (picked === null) {
        return null;
      }
      return picked.length > 0 ? addPaths(picked, "files") : { items: [] };
    },
    [addPaths, finishImport],
  );

  const addPaste = useCallback(
    async (text: string, title?: string, source: ImportSource = "paste") => {
      const report = await runImport(source, [title ?? copy.importPastedName], () =>
        invokeCommand("import_paste", { text, title: title ?? null }),
      );
      return importedTranscripts(report);
    },
    [copy.importPastedName, runImport],
  );

  const loadSample = useCallback(async () => {
    const report = await runImport("sample", ["sample-interview.txt", "sample-talk.txt"], async () => {
      const result = await invokeOptional("import_sample");
      if (result !== undefined) {
        return result;
      }
      const en = await invokeCommand("import_paste", {
        text: sampleEn,
        title: "Sample interview",
        name: "sample-interview.txt",
      });
      const el = await invokeCommand("import_paste", {
        text: sampleEl,
        title: "Sample talk",
        name: "sample-talk.txt",
      });
      const rows = [en, el].flatMap((item) => toImportReport(item, []).items);
      return { items: rows };
    });
    const imported = importedTranscripts(report);
    if (imported.length === 0) {
      return imported;
    }
    // Keep the two sample transcripts together in a "Sample library", so they can be searched on
    // their own and removed in one step after the first real import.
    const record = loadSampleRecord();
    const ids = imported.map((item) => item.id);
    let libraryId = record.library;
    try {
      const current = toLibraries(await invokeCommand("library_list"));
      if (!libraryId || !current.some((item) => item.id === libraryId)) {
        libraryId =
          current.find((item) => !item.is_default && item.name === copy.sampleLibraryName)?.id ??
          toLibrary(await invokeCommand("library_create", { name: copy.sampleLibraryName }))?.id ??
          null;
      }
      if (libraryId) {
        await invokeOptional("library_add_transcripts", { id: libraryId, transcript_ids: ids });
      }
    } catch {
      // The transcripts are imported; only the grouping failed.
    }
    const next: SampleRecord = { transcripts: [...new Set([...record.transcripts, ...ids])], library: libraryId };
    saveSampleRecord(next);
    setSampleRecord(next);
    await refresh();
    return imported.map((item) => ({ ...item, is_sample: true }));
  }, [copy.sampleLibraryName, refresh, runImport]);

  const scanDownloads = useCallback(async () => {
    const raw = await invokeCommand("import_scan_downloads");
    const found = toDownloadsScan(raw);
    if (found.length === 0 && Array.isArray(raw)) {
      // Phase 1 core imported the files itself and returned transcripts.
      await finishImport(raw, [], "downloads");
    }
    return found;
  }, [finishImport]);

  const removeSample = useCallback(async () => {
    const record = loadSampleRecord();
    const sampleIds = [
      ...new Set([
        ...record.transcripts,
        ...transcriptsRef.current.filter((item) => item.is_sample).map((item) => item.id),
      ]),
    ];
    // Deletes are by id: only the two sample transcripts, never what the user added to that library.
    for (const id of sampleIds) {
      await invokeCommand("transcript_delete", { id }).catch(() => undefined);
    }
    const libraryIds = new Set([
      ...(record.library ? [record.library] : []),
      ...librariesRef.current.filter((item) => item.is_sample && !item.is_default).map((item) => item.id),
    ]);
    for (const id of libraryIds) {
      await invokeCommand("library_delete", { id }).catch(() => undefined);
    }
    const cleared: SampleRecord = { transcripts: [], library: null };
    saveSampleRecord(cleared);
    setSampleRecord(cleared);
    setTranscripts((current) => current.filter((item) => !sampleIds.includes(item.id)));
    await refresh();
  }, [refresh]);

  // Drag and drop works anywhere in the window (Tauri passes file paths).
  useEffect(() => {
    let stop: (() => void) | null = null;
    let cancelled = false;
    void onFileDrop((event) => {
      if (event.type === "enter") {
        setDragging(true);
      } else if (event.type === "leave") {
        setDragging(false);
      } else if (event.type === "drop") {
        setDragging(false);
        if (event.paths.length > 0) {
          // Files, folders and .zip archives: the core reads them and rejects the rest with a reason.
          void addPaths(event.paths, "drop");
        }
      }
    }).then((unlisten) => {
      if (cancelled) {
        unlisten();
      } else {
        stop = unlisten;
      }
    });
    return () => {
      cancelled = true;
      stop?.();
    };
  }, [addPaths]);

  // Ctrl+V anywhere outside a text field offers to import a copied transcript.
  useEffect(() => {
    function onPaste(event: ClipboardEvent) {
      if (editableTarget(event.target)) {
        return;
      }
      const text = event.clipboardData?.getData("text/plain") ?? "";
      if (!looksLikeTranscript(text)) {
        return;
      }
      event.preventDefault();
      setPasteDraft(text);
    }
    window.addEventListener("paste", onPaste);
    return () => window.removeEventListener("paste", onPaste);
  }, []);

  const addFromNames = useCallback(
    async (names: string[]) => importedTranscripts(await addPaths(names, "files")),
    [addPaths],
  );

  const value = useMemo<LibraryState>(() => {
    const marked = markSamples(transcripts, localizeDefaultLibrary(libraries, copy), sampleRecord);
    const found = marked.transcripts.find((item) => item.id === selectedId) ?? null;
    return {
      libraries: marked.libraries,
      transcripts: marked.transcripts,
      hasTranscripts: transcripts.length > 0,
      selected: found ?? (selectedId ? { id: selectedId, title: "", language: null } : null),
      openAt,
      busy,
      dragging,
      lastReport,
      lastSource,
      duplicateAnswers,
      answerDuplicate,
      refresh,
      addFromNames,
      addPaths,
      chooseFiles,
      importProgress,
      addPaste,
      loadSample,
      scanDownloads,
      removeSample,
      openTranscript(id: string, timestamp?: string) {
        setSelectedId(id);
        setOpenAt(timestamp ?? null);
      },
      clearTranscript() {
        setSelectedId(null);
        setOpenAt(null);
      },
      titleOf(id: string) {
        return transcripts.find((item) => item.id === id)?.title ?? id;
      },
      askScope,
      setAskScope,
      openRequest,
    };
  }, [
    libraries,
    copy,
    transcripts,
    sampleRecord,
    selectedId,
    openAt,
    busy,
    dragging,
    lastReport,
    lastSource,
    duplicateAnswers,
    answerDuplicate,
    refresh,
    addFromNames,
    addPaths,
    chooseFiles,
    importProgress,
    addPaste,
    loadSample,
    scanDownloads,
    removeSample,
    askScope,
    openRequest,
  ]);

  const counts = lastReport ? answeredCounts(lastReport, duplicateAnswers) : null;
  const preview = pasteDraft
    ? pasteDraft
        .split(/\r?\n/)
        .map((line) => line.trim())
        .filter(Boolean)
        .slice(0, 4)
    : [];

  return (
    <LibraryContext.Provider value={value}>
      {children}
      <Dialog isOpen={summaryOpen && lastReport !== null} onOpenChange={setSummaryOpen} purpose="form">
        <Layout
          header={<DialogHeader title={copy.importSummaryTitle} onOpenChange={setSummaryOpen} />}
          content={
            <LayoutContent>
              <VStack gap={3}>
                {counts ? (
                  <Text as="p">
                    {fill(copy.importSummaryLine, {
                      added: counts.added,
                      updated: counts.updated,
                      duplicate: counts.duplicate,
                      rejected: counts.rejected,
                    })}
                  </Text>
                ) : null}
                {/* Drops and Ctrl+V get the near-duplicate question here too (UX3-01). */}
                {lastReport ? <NearDuplicates items={lastReport.items} /> : null}
                <List hasDividers>
                  {(lastReport?.items ?? []).map((item, index) => {
                    const row = importRow(item, copy, duplicateAnswers);
                    return (
                      <ListItem
                        key={`${item.file}-${index}`}
                        label={item.transcript?.title ?? item.file}
                        // An element, not a string: Astryx cuts a string description after one line.
                        description={<>{row.description}</>}
                        startContent={<StatusDot variant={row.variant} label={row.label} />}
                      />
                    );
                  })}
                </List>
              </VStack>
            </LayoutContent>
          }
          footer={
            <LayoutFooter>
              <Button label={copy.importClose} variant="primary" size="lg" onClick={() => setSummaryOpen(false)} />
            </LayoutFooter>
          }
        />
      </Dialog>
      <Dialog isOpen={pasteDraft !== null} onOpenChange={(open) => (open ? null : setPasteDraft(null))} purpose="form">
        <Layout
          header={<DialogHeader title={copy.importPasteTitle} onOpenChange={() => setPasteDraft(null)} />}
          content={
            <LayoutContent>
              <VStack gap={3}>
                <Text as="p" color="secondary">
                  {copy.importPasteBody}
                </Text>
                <List hasDividers>
                  {preview.map((line, index) => (
                    <ListItem key={`${index}-${line}`} label={line} />
                  ))}
                </List>
              </VStack>
            </LayoutContent>
          }
          footer={
            <LayoutFooter>
              <HStack gap={3}>
                <Button
                  label={copy.addPasteAction}
                  variant="primary"
                  size="lg"
                  isLoading={busy}
                  onClick={() => {
                    const text = pasteDraft ?? "";
                    setPasteDraft(null);
                    void addPaste(text, undefined, "clipboard");
                  }}
                />
                <Button label={copy.connectCancel} variant="secondary" size="lg" onClick={() => setPasteDraft(null)} />
              </HStack>
            </LayoutFooter>
          }
        />
      </Dialog>
    </LibraryContext.Provider>
  );
}

export function useLibrary(): LibraryState {
  const value = useContext(LibraryContext);
  if (!value) {
    throw new Error("MuteScroll Desktop library is not ready.");
  }
  return value;
}
