import { useRef, useState } from "react";
import { Banner } from "@astryxdesign/core/Banner";
import { Button } from "@astryxdesign/core/Button";
import { Card } from "@astryxdesign/core/Card";
import { EmptyState } from "@astryxdesign/core/EmptyState";
import { FileInput } from "@astryxdesign/core/FileInput";
import { Heading } from "@astryxdesign/core/Heading";
import { Link } from "@astryxdesign/core/Link";
import { List, ListItem } from "@astryxdesign/core/List";
import { ProgressBar } from "@astryxdesign/core/ProgressBar";
import { HStack, VStack } from "@astryxdesign/core/Stack";
import { StatusDot } from "@astryxdesign/core/StatusDot";
import { Text } from "@astryxdesign/core/Text";
import { TextArea } from "@astryxdesign/core/TextArea";
import { fill, plural, useCopy } from "../../copy";
import { fileName, inTauri, invokeCommand } from "../../ipc/client";
import { passagesText, useLibrary } from "../library";
import { answeredCounts, importRow, NearDuplicates } from "../NearDuplicates";

const ACCEPT = ".txt,.md,.srt,.vtt,.json,.docx";
const MORE_TRANSCRIPTS_URL = "https://mutescroll.xyz/try";

type ScanState = { kind: "idle" } | { kind: "scanning" } | { kind: "found"; paths: string[] } | { kind: "none" };

export function AddTranscripts() {
  const copy = useCopy();
  const {
    transcripts,
    libraries,
    busy,
    dragging,
    lastReport,
    lastSource,
    duplicateAnswers,
    addPaths,
    chooseFiles,
    importProgress,
    addPaste,
    loadSample,
    scanDownloads,
    removeSample,
  } = useLibrary();
  const [files, setFiles] = useState<File[]>([]);
  const [paste, setPaste] = useState("");
  const [scan, setScan] = useState<ScanState>({ kind: "idle" });
  const [nativePicker, setNativePicker] = useState(inTauri());
  const [sampleRemoved, setSampleRemoved] = useState(false);
  const pasteBox = useRef<HTMLTextAreaElement>(null);

  const hasSample = transcripts.some((item) => item.is_sample) || libraries.some((item) => item.is_sample);
  const hasOwn = transcripts.some((item) => !item.is_sample);
  const showReport = lastReport && lastSource !== "drop" && lastSource !== "clipboard" && lastReport.items.length > 0;
  const counts = lastReport ? answeredCounts(lastReport, duplicateAnswers) : null;

  async function chooseNative() {
    const report = await chooseFiles(copy.addChoose, copy.addFormatsName);
    if (report === null) {
      setNativePicker(false);
    }
  }

  async function chooseFromInput(list: File[]) {
    setFiles(list);
    if (list.length === 0) {
      return;
    }
    if (!inTauri()) {
      await addPaths(
        list.map((file) => file.name),
        "files",
      );
      return;
    }
    // Inside the app without the file dialog: read text formats here and
    // import them as pasted text. DOCX needs a path, so it goes by drag and drop.
    for (const file of list) {
      if (/\.docx$/i.test(file.name)) {
        continue;
      }
      await addPaste(await file.text(), fileName(file.name).replace(/\.[^.]+$/, ""), "files");
    }
  }

  return (
    <VStack gap={5}>
      <Heading level={1}>{copy.addTitle}</Heading>
      <Text as="p" color="secondary">
        {copy.addBody} {copy.privacy}
      </Text>
      {dragging ? <Banner status="info" title={copy.importDropHere} description={copy.addBody} /> : null}
      {nativePicker ? (
        <VStack gap={2}>
          <HStack gap={3} wrap="wrap">
            <Button
              label={copy.addChoose}
              variant="primary"
              size="lg"
              isLoading={busy}
              onClick={() => {
                void chooseNative();
              }}
            />
          </HStack>
          <Text as="p" color="secondary">
            {copy.addDropAnywhere}
          </Text>
        </VStack>
      ) : (
        <FileInput
          label={copy.addChoose}
          mode="dropzone"
          isMultiple
          accept={ACCEPT}
          value={files}
          placeholder={copy.addChoose}
          onChange={(next) => {
            const list = Array.isArray(next) ? next : next ? [next] : [];
            void chooseFromInput(list);
          }}
        />
      )}
      {importProgress ? (
        <ProgressBar
          label={fill(copy.importProgress, { done: importProgress.done, total: importProgress.total })}
          value={Math.round((importProgress.done * 100) / importProgress.total)}
        />
      ) : null}
      {lastReport ? <NearDuplicates items={lastReport.items} /> : null}
      {showReport && counts ? (
        <List
          header={fill(copy.importSummaryLine, {
            added: counts.added,
            updated: counts.updated,
            duplicate: counts.duplicate,
            rejected: counts.rejected,
          })}
          hasDividers
        >
          {lastReport.items.map((item, index) => {
            const row = importRow(item, copy, duplicateAnswers);
            return (
              <ListItem
                key={`${item.file}-${index}`}
                label={item.transcript?.title ?? item.file}
                // An element, not a string: Astryx cuts a string description after one line.
                description={<>{row.description}</>}
                startContent={<StatusDot variant={row.variant} label={row.label} />}
                endContent={
                  item.outcome === "rejected" ? (
                    // A next step for a file that was not added (UX3-11, plan 6.9).
                    <Button
                      label={copy.addPasteInstead}
                      variant="ghost"
                      size="sm"
                      onClick={() => {
                        pasteBox.current?.scrollIntoView({ block: "center" });
                        pasteBox.current?.focus();
                      }}
                    />
                  ) : undefined
                }
              />
            );
          })}
        </List>
      ) : null}
      <TextArea
        ref={pasteBox}
        label={copy.addPaste}
        value={paste}
        placeholder={copy.addPasteHint}
        rows={4}
        width="100%"
        onChange={setPaste}
      />
      <HStack gap={3} wrap="wrap">
        <Button
          label={copy.addPasteAction}
          variant="secondary"
          size="lg"
          isDisabled={!paste.trim() || busy}
          onClick={() => {
            void addPaste(paste, undefined, "paste").then(() => setPaste(""));
          }}
        />
        <Button
          label={copy.addSample}
          variant="secondary"
          size="lg"
          isDisabled={busy}
          onClick={() => {
            void loadSample();
          }}
        />
      </HStack>
      <Card padding={4}>
        <VStack gap={3}>
          <Heading level={2}>{copy.scanTitle}</Heading>
          {scan.kind === "found" ? (
            <VStack gap={3}>
              <Text as="p">{plural(scan.paths.length, copy.scanFoundOne, copy.scanFound)}</Text>
              <List hasDividers>
                {scan.paths.map((path) => (
                  <ListItem key={path} label={fileName(path)} />
                ))}
              </List>
              <HStack gap={3} wrap="wrap">
                <Button
                  label={copy.scanAdd}
                  variant="primary"
                  size="lg"
                  isLoading={busy}
                  onClick={() => {
                    const paths = scan.paths;
                    setScan({ kind: "idle" });
                    void addPaths(paths, "downloads");
                  }}
                />
                <Button label={copy.scanNotNow} variant="secondary" size="lg" onClick={() => setScan({ kind: "idle" })} />
              </HStack>
            </VStack>
          ) : (
            <VStack gap={3}>
              <Text as="p" color="secondary">
                {scan.kind === "none" ? copy.scanNone : copy.scanBody}
              </Text>
              <HStack gap={3}>
                <Button
                  label={copy.scanAction}
                  variant="secondary"
                  size="lg"
                  isLoading={scan.kind === "scanning"}
                  onClick={() => {
                    setScan({ kind: "scanning" });
                    void scanDownloads()
                      .then((paths) => setScan(paths.length > 0 ? { kind: "found", paths } : { kind: "none" }))
                      .catch(() => setScan({ kind: "none" }));
                  }}
                />
              </HStack>
            </VStack>
          )}
        </VStack>
      </Card>
      {hasSample && hasOwn && !sampleRemoved ? (
        <Banner
          status="info"
          title={copy.sampleLeaves}
          endContent={
            <Button
              label={copy.sampleRemove}
              variant="secondary"
              onClick={() => {
                void removeSample().then(() => setSampleRemoved(true));
              }}
            />
          }
        />
      ) : null}
      {transcripts.length > 0 ? (
        <List header={copy.addReady} hasDividers>
          {transcripts.map((item) => (
            <ListItem
              key={item.id}
              label={item.title}
              description={
                item.passages != null ? passagesText(item.passages, copy) : copy.addReady
              }
            />
          ))}
        </List>
      ) : (
        <EmptyState title={copy.addEmpty} description={copy.addFootnote} headingLevel={2} />
      )}
      <Text as="p" color="secondary">
        {copy.addRetention}
      </Text>
      <Text as="p" color="secondary">
        <Link
          label={copy.addMore}
          onClick={() => {
            void invokeCommand("open_external", { url: MORE_TRANSCRIPTS_URL });
          }}
        >
          {copy.addMore}
        </Link>
      </Text>
    </VStack>
  );
}
