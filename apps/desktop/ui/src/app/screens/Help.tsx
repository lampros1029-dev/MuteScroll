import { useState } from "react";
import { Button } from "@astryxdesign/core/Button";
import { Heading } from "@astryxdesign/core/Heading";
import { List, ListItem } from "@astryxdesign/core/List";
import { Markdown } from "@astryxdesign/core/Markdown";
import { HStack, VStack } from "@astryxdesign/core/Stack";
import { Text } from "@astryxdesign/core/Text";
import { copy } from "../../copy/en";
import { helpArticlesEl } from "../../copy/help-el";
import { helpArticles } from "../../copy/help-en";
import type { DiagReport } from "../../ipc/bindings";
import { invokeCommand } from "../../ipc/client";

const DIAG_PATH = "MuteScrollDesktop\\exports\\diagnostics.zip";

type HelpProps = {
  onRepair: () => void;
};

export function Help({ onRepair }: HelpProps) {
  const [notes, setNotes] = useState<string[] | null>(null);
  const [copied, setCopied] = useState(false);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const language = (() => {
    try {
      return window.localStorage.getItem("ms_desktop_language") ?? "en";
    } catch {
      return "en";
    }
  })();
  const articles = language === "el" ? helpArticlesEl : helpArticles;
  const selected = articles.find((article) => article.id === selectedId) ?? null;

  return (
    <VStack gap={5}>
      <Heading level={1}>{copy.helpTitle}</Heading>
      <Text as="p" color="secondary">
        {copy.helpBody} {copy.privacy}
      </Text>
      {selected ? (
        <VStack gap={4}>
          <Button
            label={copy.helpBack}
            variant="secondary"
            size="lg"
            onClick={() => setSelectedId(null)}
          />
          <Markdown headingLevelStart={2}>{selected.markdown}</Markdown>
        </VStack>
      ) : (
        <List header={copy.helpStart} hasDividers>
          {articles.map((article) => (
            <ListItem
              key={article.id}
              label={article.title}
              description={article.body}
              onClick={() => setSelectedId(article.id)}
            />
          ))}
          <ListItem label={copy.helpRepair} description={copy.repairBody} onClick={onRepair} />
        </List>
      )}
      <Text as="p">{copy.aboutLicense}</Text>
      <HStack gap={3} wrap="wrap">
        <Button
          label={copy.helpDiag}
          variant="primary"
          size="lg"
          onClick={() => {
            void invokeCommand<DiagReport>("diag_create").then((report) => {
              setNotes(report.notes);
            });
          }}
        />
        <Button
          label={copy.helpOpenFolder}
          variant="secondary"
          size="lg"
          onClick={() => {
            setNotes((current) => current ?? [copy.helpPrivacyBody, DIAG_PATH]);
          }}
        />
        <Button
          label={copied ? copy.helpCopied : copy.helpCopyPath}
          variant="secondary"
          size="lg"
          className="ms-copy-action"
          onClick={() => {
            void navigator.clipboard.writeText(DIAG_PATH).then(() => {
              setCopied(true);
            });
          }}
        />
      </HStack>
      {notes ? (
        <VStack gap={2}>
          <Text as="p">
            {copy.helpDiagDone} {copy.helpPreview}
          </Text>
          <List hasDividers>
            {notes.map((note) => (
              <ListItem key={note} label={note} />
            ))}
          </List>
        </VStack>
      ) : null}
    </VStack>
  );
}
