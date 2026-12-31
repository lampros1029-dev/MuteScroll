import { useState } from "react";
import { Button } from "@astryxdesign/core/Button";
import { CheckboxInput } from "@astryxdesign/core/CheckboxInput";
import { Heading } from "@astryxdesign/core/Heading";
import { Kbd } from "@astryxdesign/core/Kbd";
import { List, ListItem } from "@astryxdesign/core/List";
import { Markdown } from "@astryxdesign/core/Markdown";
import { HStack, VStack } from "@astryxdesign/core/Stack";
import { Text } from "@astryxdesign/core/Text";
import { TextInput } from "@astryxdesign/core/TextInput";
import { useCopy, useLanguage, type Copy, type Language } from "../../copy";
import { helpArticles, type HelpArticle } from "../../copy/help";
import type { DiagReport } from "../../ipc/bindings";
import { errorText, invokeCommand } from "../../ipc/client";
import { CopyButton } from "./Reader";

const DIAG_PATH = "%LOCALAPPDATA%\\MuteScrollDesktop\\diagnostics";

type HelpProps = {
  onRepair: () => void;
};

/** The articles in the UI language; one that is missing there is shown in English. */
export function articlesFor(language: Language): HelpArticle[] {
  return helpArticles.en.map(
    (article) => helpArticles[language].find((item) => item.id === article.id) ?? article,
  );
}

export function filterArticles(articles: HelpArticle[], query: string): HelpArticle[] {
  const needle = query.trim().toLowerCase();
  if (!needle) {
    return articles;
  }
  return articles.filter((article) => article.markdown.toLowerCase().includes(needle));
}

export function shortcuts(copy: Copy): Array<{ keys: string; label: string }> {
  return [
    { keys: "Ctrl+K", label: copy.shortcutPalette },
    { keys: "Ctrl+V", label: copy.shortcutPaste },
    { keys: "Enter", label: copy.shortcutAsk },
    { keys: "Shift+Enter", label: copy.shortcutNewLine },
    { keys: "Esc", label: copy.shortcutStop },
  ];
}

export function Help({ onRepair }: HelpProps) {
  const copy = useCopy();
  const language = useLanguage();
  const [notes, setNotes] = useState<string[] | null>(null);
  const [folderNote, setFolderNote] = useState<string | null>(null);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  /** "Include crash files": off by default; a crash file may hold text from transcripts (D20). */
  const [withDumps, setWithDumps] = useState(false);
  const articles = articlesFor(language);
  const shown = filterArticles(articles, query);
  const selected = articles.find((article) => article.id === selectedId) ?? null;

  return (
    <VStack gap={5}>
      <Heading level={1}>{copy.helpTitle}</Heading>
      <Text as="p" color="secondary">
        {copy.helpBody} {copy.privacy}
      </Text>
      {selected ? (
        <VStack gap={4}>
          <Button label={copy.helpBack} variant="secondary" size="lg" onClick={() => setSelectedId(null)} />
          <Markdown headingLevelStart={2}>{selected.markdown}</Markdown>
        </VStack>
      ) : (
        <VStack gap={4}>
          <TextInput label={copy.helpSearch} type="search" value={query} width="100%" onChange={setQuery} />
          <List header={copy.helpStart} hasDividers>
            {shown.map((article) => (
              <ListItem
                key={article.id}
                label={article.title}
                // An element, not a string: Astryx cuts a string description after one line.
                description={<>{article.body}</>}
                onClick={() => setSelectedId(article.id)}
              />
            ))}
            <ListItem label={copy.helpRepair} description={<>{copy.repairBody}</>} onClick={onRepair} />
          </List>
          {shown.length === 0 ? <Text as="p">{copy.helpNoMatch}</Text> : null}
          <List header={copy.shortcutsTitle} hasDividers>
            {shortcuts(copy).map((item) => (
              <ListItem key={item.keys} label={item.label} endContent={<Kbd keys={item.keys} />} />
            ))}
          </List>
        </VStack>
      )}
      <Text as="p">{copy.aboutLicense}</Text>
      <CheckboxInput
        label={copy.diagIncludeDumps}
        description={copy.diagIncludeDumpsBody}
        value={withDumps}
        onChange={(checked) => setWithDumps(checked)}
      />
      <HStack gap={3} wrap="wrap">
        <Button
          label={copy.helpDiag}
          variant="primary"
          size="lg"
          onClick={() => {
            void invokeCommand<DiagReport>("diag_create", { include_crash_dumps: withDumps })
              .then((report) => setNotes(Array.isArray(report?.notes) ? report.notes : []))
              .catch((error) => setNotes([errorText(error) || copy.helpDiagFailed]));
          }}
        />
        <Button
          label={copy.helpOpenFolder}
          variant="secondary"
          size="lg"
          onClick={() => {
            void invokeCommand("open_external", { url: null, folder: "diagnostics" })
              .then(() => setFolderNote(null))
              .catch(() => setFolderNote(`${copy.helpPrivacyBody} ${DIAG_PATH}`));
          }}
        />
        <CopyButton label={copy.helpCopyPath} text={DIAG_PATH} size="lg" />
      </HStack>
      {folderNote ? <Text as="p">{folderNote}</Text> : null}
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
