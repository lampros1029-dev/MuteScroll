import { useState } from "react";
import { Button } from "@astryxdesign/core/Button";
import { CheckboxList, CheckboxListItem } from "@astryxdesign/core/CheckboxList";
import { Dialog, DialogHeader } from "@astryxdesign/core/Dialog";
import { EmptyState } from "@astryxdesign/core/EmptyState";
import { Heading } from "@astryxdesign/core/Heading";
import { Layout, LayoutContent, LayoutFooter } from "@astryxdesign/core/Layout";
import { MoreMenu } from "@astryxdesign/core/MoreMenu";
import { Selector } from "@astryxdesign/core/Selector";
import { HStack, VStack } from "@astryxdesign/core/Stack";
import { StatusDot } from "@astryxdesign/core/StatusDot";
import { Switch } from "@astryxdesign/core/Switch";
import { pixel, proportional, Table } from "@astryxdesign/core/Table";
import { Text } from "@astryxdesign/core/Text";
import { TextInput } from "@astryxdesign/core/TextInput";
import { fill, languageOf, localeOf, plural, useCopy, useLanguage, type Copy } from "../../copy";
import type { Library, RestoreOutcome, Transcript } from "../../ipc/bindings";
import { toLibrary, toOk, toPathResult, toRestoreOutcome } from "../../ipc/adapters";
import { errorText, invokeCommand, invokeOptional } from "../../ipc/client";
import { languageLabel } from "../../languages";
import { membersOf, useLibrary } from "../library";
import { formatStamp } from "../time";

type LibraryRow = Record<string, unknown> & {
  id: string;
  title: string;
  language: string;
  duration: string;
  status: Transcript["status"];
  progress: number | null;
};

type LibraryTableRow = Record<string, unknown> & {
  id: string;
  name: string;
  count: string;
  hours: string;
  languages: string;
  shared: boolean;
};

type LibrariesProps = {
  onOpen: (id: string) => void;
  /** "Search this library": opens Search on that library (null = every library). */
  onSearch?: (libraryId: string | null) => void;
  /** "Chat with this library": opens Ask on that library (null = every library). */
  onAsk?: (libraryId: string | null) => void;
};

const ALL = "all";

export function statusText(status: Transcript["status"], progress: number | null, copy: Copy): string {
  switch (status) {
    case "embedding":
      return progress != null ? fill(copy.statusEmbeddingPercent, { percent: progress }) : copy.statusEmbedding;
    case "needs_title":
      return copy.statusNeedsTitle;
    case "failed":
      return copy.statusFailed;
    default:
      return copy.addReady;
  }
}

export function hoursText(ms: number | null | undefined, copy: Copy): string {
  if (!ms) {
    return "—";
  }
  const hours = ms / 3_600_000;
  if (hours < 1) {
    return fill(copy.librariesMinutes, { minutes: Math.max(1, Math.round(ms / 60_000)) });
  }
  const oneDecimal = new Intl.NumberFormat(localeOf(languageOf(copy)), { minimumFractionDigits: 1, maximumFractionDigits: 1 });
  return fill(copy.librariesHours, { hours: oneDecimal.format(hours) });
}

/**
 * Count, total length and languages of a library. The core sends the count; length and
 * languages come from the member transcripts (the core's `Library` has no such fields).
 */
export function librarySummary(
  library: Library,
  transcripts: Transcript[],
): { count: number; totalMs: number | null; languages: string[] } {
  const members = membersOf(library, transcripts);
  const totalMs = library.total_ms ?? members.reduce((sum, item) => sum + (item.duration_ms ?? 0), 0);
  const languages =
    library.languages && library.languages.length > 0
      ? library.languages
      : [...new Set(members.map((item) => item.language).filter((code): code is string => Boolean(code)))];
  return { count: library.transcript_count ?? members.length, totalMs: totalMs || null, languages };
}

/** What a restore brought back, one sentence per count the core reported. */
export function restoreSummary(outcome: RestoreOutcome | null, copy: Copy): string[] {
  if (!outcome || outcome.cancelled) {
    return [];
  }
  const lines: string[] = [];
  if (outcome.libraries != null) {
    lines.push(plural(outcome.libraries, copy.restoreLibrariesOne, copy.restoreLibrariesOther));
  }
  if (outcome.transcripts != null) {
    lines.push(plural(outcome.transcripts, copy.restoreTranscriptsOne, copy.restoreTranscriptsOther));
  }
  if (outcome.titles) {
    lines.push(plural(outcome.titles, copy.restoreTitlesOne, copy.restoreTitlesOther));
  }
  const failed = outcome.failed?.length ?? 0;
  if (failed > 0) {
    lines.push(fill(copy.restoreFailedFiles, { count: failed }));
  }
  return lines;
}

/** The library a toolbar or menu action applies to: null for "All transcripts" (every library). */
export function actionScope(library: Library | null): string | null {
  return library && !library.is_default ? library.id : null;
}

type Dialogs =
  | { kind: "none" }
  | { kind: "create" }
  | { kind: "rename"; library: Library }
  | { kind: "delete"; library: Library }
  | { kind: "members"; library: Library }
  | { kind: "pack" };

export const PACK_TARGETS = ["chatgpt_project", "claude_project", "gemini", "notebooklm"] as const;

export function packTargetLabel(target: string, copy: Copy): string {
  switch (target) {
    case "claude_project":
      return copy.packClaude;
    case "gemini":
      return copy.packGemini;
    case "notebooklm":
      return copy.packNotebook;
    default:
      return copy.packChatGpt;
  }
}

export function Libraries({ onOpen, onSearch, onAsk }: LibrariesProps) {
  const copy = useCopy();
  const uiLanguage = useLanguage();
  const { transcripts, hasTranscripts, libraries, refresh } = useLibrary();
  const [view, setView] = useState<string>(ALL);
  const [dialog, setDialog] = useState<Dialogs>({ kind: "none" });
  const [name, setName] = useState("");
  const [typed, setTyped] = useState("");
  const [members, setMembers] = useState<string[]>([]);
  const [notice, setNotice] = useState<string | null>(null);
  const [exported, setExported] = useState(false);
  const [backedUp, setBackedUp] = useState(false);
  const [restored, setRestored] = useState<string[] | null>(null);
  const [packTarget, setPackTarget] = useState<string>(PACK_TARGETS[0]);

  const selectedLibrary = libraries.find((item) => item.id === view) ?? null;
  const shown = selectedLibrary ? membersOf(selectedLibrary, transcripts) : transcripts;

  const rows: LibraryRow[] = shown.map((item) => ({
    id: item.id,
    title: item.title,
    language: item.language ? languageLabel(item.language, uiLanguage) : "—",
    duration: item.duration_ms ? formatStamp(item.duration_ms) : "—",
    status: item.status ?? "ready",
    progress: item.status_progress ?? null,
  }));

  const libraryRows: LibraryTableRow[] = libraries.map((library) => {
    const summary = librarySummary(library, transcripts);
    return {
      id: library.id,
      name: library.name,
      count: String(summary.count),
      hours: hoursText(summary.totalMs, copy),
      languages: summary.languages.map((code) => languageLabel(code, uiLanguage)).join(", ") || "—",
      shared: library.shared,
    };
  });

  async function act(call: () => Promise<unknown>, done?: string) {
    try {
      await call();
      await refresh();
      if (done) {
        setNotice(done);
      }
    } catch (error) {
      setNotice(errorText(error) || copy.librariesFailed);
    }
  }

  function close() {
    setDialog({ kind: "none" });
    setName("");
    setTyped("");
  }

  return (
    <VStack gap={5}>
      <Heading level={1}>{copy.librariesTitle}</Heading>
      <Text as="p" color="secondary">
        {copy.librariesBody}
      </Text>
      <HStack gap={3} wrap="wrap">
        <Button label={copy.librariesNew} variant="primary" size="lg" onClick={() => setDialog({ kind: "create" })} />
        {hasTranscripts ? (
          <Button
            label={copy.librariesExport}
            variant="secondary"
            size="lg"
            className="ms-copy-action"
            onClick={() => setDialog({ kind: "pack" })}
          />
        ) : null}
        <Button
          label={copy.librariesBackup}
          variant="secondary"
          size="lg"
          onClick={() => {
            setNotice(null);
            void invokeCommand<unknown>("backup_create")
              .then((raw) => {
                const ok = toOk(raw);
                setBackedUp(ok);
                const path = toPathResult(raw);
                if (ok && path) {
                  setNotice(fill(copy.savedTo, { path }));
                }
              })
              .catch((error) => setNotice(errorText(error) || copy.librariesFailed));
          }}
        />
        <Button
          label={copy.librariesRestore}
          variant="secondary"
          size="lg"
          onClick={() => {
            setNotice(null);
            setRestored(null);
            void invokeCommand<unknown>("backup_restore")
              .then((raw) => {
                if (toOk(raw)) {
                  setRestored(restoreSummary(toRestoreOutcome(raw), copy));
                }
                void refresh();
              })
              .catch((error) => setNotice(errorText(error) || copy.librariesFailed));
          }}
        />
      </HStack>
      {hasTranscripts ? (
        <Text as="p" color="secondary">
          {copy.librariesExportWarn}
        </Text>
      ) : null}
      {exported ? <Text as="p">{copy.librariesExported}</Text> : null}
      {backedUp ? <Text as="p">{copy.librariesBackupDone}</Text> : null}
      {restored ? (
        <VStack gap={1} role="status">
          <Text as="p">{copy.librariesRestoreDone}</Text>
          {restored.map((line) => (
            <Text key={line} as="p" color="secondary">
              {line}
            </Text>
          ))}
        </VStack>
      ) : null}
      {notice ? <Text as="p">{notice}</Text> : null}
      {libraries.length > 0 ? (
        <Table
          data={libraryRows}
          // Room by need: equal columns broke long names ("Beispielbibliothek") inside a word.
          columns={[
            { key: "name", header: copy.librariesName, width: proportional(1.6) },
            { key: "count", header: copy.librariesCount, width: proportional(1.1) },
            { key: "hours", header: copy.librariesLength, width: proportional(0.8, { minWidth: 80 }) },
            { key: "languages", header: copy.readerLanguage, width: proportional(1.05) },
            {
              key: "shared",
              header: copy.librariesShare,
              width: proportional(1.2),
              renderCell: (row: LibraryTableRow) => (
                <Switch
                  label={fill(copy.librariesShareOne, { name: row.name })}
                  isLabelHidden
                  value={row.shared}
                  onChange={(checked) => {
                    void act(() => invokeCommand("library_set_shared", { id: row.id, shared: checked }));
                  }}
                />
              ),
            },
            {
              key: "actions",
              header: copy.librariesActions,
              width: pixel(116),
              renderCell: (row: LibraryTableRow) => {
                const library = libraries.find((item) => item.id === row.id);
                if (!library) {
                  return null;
                }
                const scoped = [
                  ...(onSearch ? [{ label: copy.librariesSearchThis, onClick: () => onSearch(actionScope(library)) }] : []),
                  ...(onAsk ? [{ label: copy.librariesChatThis, onClick: () => onAsk(actionScope(library)) }] : []),
                ];
                if (library.is_default) {
                  return scoped.length > 0 ? (
                    <MoreMenu label={fill(copy.librariesActionsFor, { name: library.name })} items={scoped} />
                  ) : null;
                }
                return (
                  <MoreMenu
                    label={fill(copy.librariesActionsFor, { name: library.name })}
                    items={[
                      ...scoped,
                      {
                        label: copy.librariesManage,
                        onClick: () => {
                          setMembers(membersOf(library, transcripts).map((item) => item.id));
                          setDialog({ kind: "members", library });
                        },
                      },
                      {
                        label: copy.librariesRename,
                        onClick: () => {
                          setName(library.name);
                          setDialog({ kind: "rename", library });
                        },
                      },
                      { label: copy.librariesDelete, onClick: () => setDialog({ kind: "delete", library }) },
                    ]}
                  />
                );
              },
            },
          ]}
        />
      ) : null}
      <Selector
        label={copy.librariesShow}
        options={[
          { value: ALL, label: copy.librariesAllTranscripts },
          ...libraries.filter((item) => !item.is_default).map((item) => ({ value: item.id, label: item.name })),
        ]}
        value={view}
        onChange={(value) => setView(typeof value === "string" ? value : ALL)}
      />
      {selectedLibrary && hasTranscripts && (onSearch || onAsk) ? (
        <HStack gap={3} wrap="wrap">
          {onSearch ? (
            <Button
              label={copy.librariesSearchThis}
              variant="secondary"
              size="lg"
              onClick={() => onSearch(actionScope(selectedLibrary))}
            />
          ) : null}
          {onAsk ? (
            <Button
              label={copy.librariesChatThis}
              variant="secondary"
              size="lg"
              onClick={() => onAsk(actionScope(selectedLibrary))}
            />
          ) : null}
        </HStack>
      ) : null}
      {rows.length > 0 ? (
        <Table
          data={rows}
          columns={[
            {
              key: "title",
              header: copy.librariesTitleColumn,
              renderCell: (row: LibraryRow) => (
                <Button label={row.title} variant="secondary" size="lg" onClick={() => onOpen(row.id)} />
              ),
            },
            { key: "language", header: copy.readerLanguage },
            { key: "duration", header: copy.readerDuration },
            {
              key: "status",
              header: copy.librariesStatus,
              renderCell: (row: LibraryRow) => {
                const label = statusText(row.status, row.progress, copy);
                return (
                  <HStack gap={2} vAlign="center">
                    <StatusDot
                      variant={row.status === "failed" ? "error" : row.status === "ready" ? "success" : "warning"}
                      label={label}
                    />
                    <Text>{label}</Text>
                  </HStack>
                );
              },
            },
          ]}
        />
      ) : (
        <EmptyState
          title={hasTranscripts ? copy.librariesEmpty : copy.addEmpty}
          description={copy.addFootnote}
          headingLevel={2}
        />
      )}
      <Dialog
        isOpen={dialog.kind === "create" || dialog.kind === "rename"}
        onOpenChange={(open) => (open ? null : close())}
        purpose="form"
      >
        <Layout
          header={
            <DialogHeader
              title={dialog.kind === "rename" ? copy.librariesRename : copy.librariesNew}
              onOpenChange={(open) => (open ? null : close())}
            />
          }
          content={
            <LayoutContent>
              <TextInput label={copy.librariesNameLabel} value={name} width="100%" onChange={setName} />
            </LayoutContent>
          }
          footer={
            <LayoutFooter>
              <HStack gap={3}>
                <Button
                  label={dialog.kind === "rename" ? copy.librariesRename : copy.librariesCreate}
                  variant="primary"
                  size="lg"
                  isDisabled={!name.trim()}
                  onClick={() => {
                    const trimmed = name.trim();
                    if (dialog.kind === "rename") {
                      const id = dialog.library.id;
                      void act(() => invokeCommand("library_rename", { id, name: trimmed }));
                    } else {
                      void act(async () => {
                        const created = toLibrary(await invokeCommand<unknown>("library_create", { name: trimmed }));
                        if (created) {
                          setView(created.id);
                        }
                      });
                    }
                    close();
                  }}
                />
                <Button label={copy.connectCancel} variant="secondary" size="lg" onClick={close} />
              </HStack>
            </LayoutFooter>
          }
        />
      </Dialog>
      <Dialog isOpen={dialog.kind === "members"} onOpenChange={(open) => (open ? null : close())} purpose="form">
        <Layout
          header={
            <DialogHeader
              title={dialog.kind === "members" ? fill(copy.librariesMembersTitle, { name: dialog.library.name }) : ""}
              onOpenChange={(open) => (open ? null : close())}
            />
          }
          content={
            <LayoutContent>
              {transcripts.length > 0 ? (
                <CheckboxList label={copy.librariesMembersLabel} value={members} onChange={setMembers}>
                  {transcripts.map((item) => (
                    <CheckboxListItem key={item.id} value={item.id} label={item.title} />
                  ))}
                </CheckboxList>
              ) : (
                <Text as="p">{copy.addEmpty}</Text>
              )}
            </LayoutContent>
          }
          footer={
            <LayoutFooter>
              <HStack gap={3}>
                <Button
                  label={copy.librariesMembersSave}
                  variant="primary"
                  size="lg"
                  onClick={() => {
                    if (dialog.kind !== "members") {
                      return;
                    }
                    const library = dialog.library;
                    const before = membersOf(library, transcripts).map((item) => item.id);
                    const added = members.filter((id) => !before.includes(id));
                    const removed = before.filter((id) => !members.includes(id));
                    void act(async () => {
                      if (added.length > 0) {
                        const result = await invokeOptional("library_add_transcripts", {
                          id: library.id,
                          transcript_ids: added,
                        });
                        if (result === undefined) {
                          throw new Error(copy.librariesMembersUnavailable);
                        }
                      }
                      if (removed.length > 0) {
                        await invokeOptional("library_add_transcripts", {
                          id: library.id,
                          transcript_ids: removed,
                          remove: true,
                        });
                      }
                    });
                    close();
                  }}
                />
                <Button label={copy.connectCancel} variant="secondary" size="lg" onClick={close} />
              </HStack>
            </LayoutFooter>
          }
        />
      </Dialog>
      <Dialog isOpen={dialog.kind === "delete"} onOpenChange={(open) => (open ? null : close())} purpose="form">
        <Layout
          header={
            <DialogHeader
              title={dialog.kind === "delete" ? fill(copy.librariesDeleteTitle, { name: dialog.library.name }) : ""}
              onOpenChange={(open) => (open ? null : close())}
            />
          }
          content={
            <LayoutContent>
              <VStack gap={3}>
                <Text as="p">{copy.librariesDeleteBody}</Text>
                <TextInput
                  label={dialog.kind === "delete" ? fill(copy.librariesDeleteType, { name: dialog.library.name }) : ""}
                  value={typed}
                  width="100%"
                  onChange={setTyped}
                />
              </VStack>
            </LayoutContent>
          }
          footer={
            <LayoutFooter>
              <HStack gap={3}>
                <Button
                  label={copy.librariesDelete}
                  variant="destructive"
                  size="lg"
                  isDisabled={dialog.kind !== "delete" || typed.trim() !== dialog.library.name}
                  onClick={() => {
                    if (dialog.kind !== "delete") {
                      return;
                    }
                    const id = dialog.library.id;
                    if (view === id) {
                      setView(ALL);
                    }
                    void act(() => invokeCommand("library_delete", { id }));
                    close();
                  }}
                />
                <Button label={copy.connectCancel} variant="secondary" size="lg" onClick={close} />
              </HStack>
            </LayoutFooter>
          }
        />
      </Dialog>
      <Dialog isOpen={dialog.kind === "pack"} onOpenChange={(open) => (open ? null : close())} purpose="form">
        <Layout
          header={<DialogHeader title={copy.librariesExport} onOpenChange={(open) => (open ? null : close())} />}
          content={
            <LayoutContent>
              <VStack gap={3}>
                <Text as="p">{selectedLibrary ? fill(copy.packScopeOne, { name: selectedLibrary.name }) : copy.packScopeAll}</Text>
                <Selector
                  label={copy.packTarget}
                  options={PACK_TARGETS.map((target) => ({ value: target, label: packTargetLabel(target, copy) }))}
                  value={packTarget}
                  width="100%"
                  onChange={(value) => setPackTarget(typeof value === "string" ? value : PACK_TARGETS[0])}
                />
                <Text as="p" color="secondary">
                  {copy.librariesExportWarn} {copy.packSnapshot}
                </Text>
              </VStack>
            </LayoutContent>
          }
          footer={
            <LayoutFooter>
              <HStack gap={3}>
                <Button
                  label={copy.packChooseFolder}
                  variant="primary"
                  size="lg"
                  className="ms-copy-action"
                  onClick={() => {
                    close();
                    setNotice(null);
                    void invokeCommand<unknown>("pack_export", {
                      target: packTarget,
                      library: selectedLibrary?.id ?? null,
                      library_name: selectedLibrary?.name ?? null,
                    })
                      .then((raw) => {
                        const ok = toOk(raw);
                        setExported(ok);
                        const folder = toPathResult(raw);
                        const files =
                          raw && typeof raw === "object" && Array.isArray((raw as { files?: unknown }).files)
                            ? ((raw as { files: unknown[] }).files.length)
                            : null;
                        if (ok && folder) {
                          setNotice(
                            files != null
                              ? plural(files, copy.packSavedFilesOne, copy.packSavedFiles, { path: folder })
                              : fill(copy.savedTo, { path: folder }),
                          );
                        }
                      })
                      .catch((error) => setNotice(errorText(error) || copy.librariesFailed));
                  }}
                />
                <Button label={copy.connectCancel} variant="secondary" size="lg" onClick={close} />
              </HStack>
            </LayoutFooter>
          }
        />
      </Dialog>
    </VStack>
  );
}
