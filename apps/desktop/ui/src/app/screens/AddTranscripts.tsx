import { useState } from "react";
import { Button } from "@astryxdesign/core/Button";
import { EmptyState } from "@astryxdesign/core/EmptyState";
import { FileInput } from "@astryxdesign/core/FileInput";
import { Heading } from "@astryxdesign/core/Heading";
import { List, ListItem } from "@astryxdesign/core/List";
import { VStack } from "@astryxdesign/core/Stack";
import { Text } from "@astryxdesign/core/Text";
import { TextArea } from "@astryxdesign/core/TextArea";
import { copy } from "../../copy/en";
import { useLibrary } from "../library";

export function AddTranscripts() {
  const { transcripts, addFromNames, addPaste, loadSample } = useLibrary();
  const [files, setFiles] = useState<File[]>([]);
  const [paste, setPaste] = useState("");

  return (
    <VStack gap={5}>
      <Heading level={1}>{copy.addTitle}</Heading>
      <Text as="p" color="secondary">
        {copy.addBody} {copy.privacy}
      </Text>
      <FileInput
        label={copy.addChoose}
        mode="dropzone"
        isMultiple
        accept=".txt,.md,.srt,.vtt,.json,.docx"
        value={files}
        placeholder={copy.addChoose}
        onChange={(next) => {
          const list = Array.isArray(next) ? next : next ? [next] : [];
          setFiles(list);
          void addFromNames(list.map((file) => file.name));
        }}
      />
      <TextArea
        label={copy.addPaste}
        value={paste}
        placeholder={copy.addPaste}
        rows={4}
        width="100%"
        onChange={setPaste}
      />
      <Button
        label={copy.addPasteAction}
        variant="secondary"
        size="lg"
        isDisabled={!paste.trim()}
        onClick={() => {
          void addPaste(paste).then(() => setPaste(""));
        }}
      />
      <Button
        label={copy.addSample}
        variant="secondary"
        size="lg"
        onClick={() => {
          void loadSample();
        }}
      />
      {transcripts.length > 0 ? (
        <List header={copy.addReady} hasDividers>
          {transcripts.map((item) => (
            <ListItem key={item.id} label={item.title} description={copy.addReady} />
          ))}
        </List>
      ) : (
        <EmptyState title={copy.addEmpty} description={copy.addFootnote} headingLevel={2} />
      )}
    </VStack>
  );
}
