import { useEffect, useState } from "react";
import { Button } from "@astryxdesign/core/Button";
import { EmptyState } from "@astryxdesign/core/EmptyState";
import { Heading } from "@astryxdesign/core/Heading";
import { HStack, VStack } from "@astryxdesign/core/Stack";
import { StatusDot } from "@astryxdesign/core/StatusDot";
import { Switch } from "@astryxdesign/core/Switch";
import { Table } from "@astryxdesign/core/Table";
import { Text } from "@astryxdesign/core/Text";
import { copy } from "../../copy/en";
import type { Library } from "../../ipc/bindings";
import { invokeCommand } from "../../ipc/client";
import { useLibrary } from "../library";

type LibraryRow = Record<string, unknown> & {
  id: string;
  title: string;
  language: string;
  status: string;
};

type LibrariesProps = {
  onOpen: (id: string) => void;
};

export function Libraries({ onOpen }: LibrariesProps) {
  const { transcripts, hasTranscripts } = useLibrary();
  const [libraries, setLibraries] = useState<Library[]>([]);
  const [exported, setExported] = useState(false);
  const [backedUp, setBackedUp] = useState(false);
  const [restored, setRestored] = useState(false);

  useEffect(() => {
    void invokeCommand<Library[]>("library_list").then(setLibraries);
  }, []);

  const shared = libraries[0]?.shared ?? true;
  const rows: LibraryRow[] = transcripts.map((item) => ({
    id: item.id,
    title: item.title,
    language: item.language ?? "—",
    status: copy.addReady,
  }));

  return (
    <VStack gap={5}>
      <Heading level={1}>{copy.librariesTitle}</Heading>
      <Text as="p" color="secondary">
        {copy.librariesBody}
      </Text>
      {hasTranscripts ? (
        <VStack gap={2}>
          <Button
            label={copy.librariesExport}
            variant="secondary"
            size="lg"
            className="ms-copy-action"
            onClick={() => {
              void invokeCommand("pack_export").then(() => setExported(true));
            }}
          />
          <Text as="p" color="secondary">
            {copy.librariesExportWarn}
          </Text>
          {exported ? <Text as="p">{copy.librariesExported}</Text> : null}
        </VStack>
      ) : null}
      <HStack gap={3} wrap="wrap">
        <Button
          label={copy.librariesBackup}
          variant="secondary"
          size="lg"
          onClick={() => {
            void invokeCommand("backup_create").then(() => setBackedUp(true));
          }}
        />
        <Button
          label={copy.librariesRestore}
          variant="secondary"
          size="lg"
          onClick={() => {
            void invokeCommand("backup_restore").then(() => setRestored(true));
          }}
        />
      </HStack>
      {backedUp ? <Text as="p">{copy.librariesBackupDone}</Text> : null}
      {restored ? <Text as="p">{copy.librariesRestoreDone}</Text> : null}
      <Switch
        label={copy.librariesShare}
        value={shared}
        onChange={(checked) => {
          const current = libraries[0];
          if (!current) {
            return;
          }
          void invokeCommand<Library>("library_set_shared", {
            id: current.id,
            shared: checked,
          }).then((next) => {
            setLibraries([{ ...current, ...next, shared: checked }]);
          });
        }}
      />
      {hasTranscripts ? (
        <Table
          data={rows}
          columns={[
            {
              key: "title",
              header: copy.librariesName,
              renderCell: (row: LibraryRow) => (
                <Button
                  label={row.title}
                  variant="secondary"
                  size="lg"
                  onClick={() => onOpen(row.id)}
                />
              ),
            },
            { key: "language", header: "Language" },
            {
              key: "status",
              header: copy.librariesStatus,
              renderCell: (row: LibraryRow) => (
                <HStack gap={2} vAlign="center">
                  <StatusDot variant="success" label={row.status} />
                  <Text>{row.status}</Text>
                </HStack>
              ),
            },
          ]}
        />
      ) : (
        <EmptyState title={copy.librariesEmpty} description={copy.addFootnote} headingLevel={2} />
      )}
    </VStack>
  );
}
