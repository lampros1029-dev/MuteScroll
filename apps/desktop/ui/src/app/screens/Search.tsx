import { useEffect, useRef, useState } from "react";
import { Banner } from "@astryxdesign/core/Banner";
import { Button } from "@astryxdesign/core/Button";
import { EmptyState } from "@astryxdesign/core/EmptyState";
import { Heading } from "@astryxdesign/core/Heading";
import { List, ListItem } from "@astryxdesign/core/List";
import { Selector } from "@astryxdesign/core/Selector";
import { HStack, VStack } from "@astryxdesign/core/Stack";
import { Switch } from "@astryxdesign/core/Switch";
import { Text } from "@astryxdesign/core/Text";
import { TextInput } from "@astryxdesign/core/TextInput";
import { plural, useCopy, type Copy } from "../../copy";
import type { SearchHit, SearchResponse } from "../../ipc/bindings";
import { sourceLink, toSearchResponse } from "../../ipc/adapters";
import { invokeCommand } from "../../ipc/client";
import { useLibrary } from "../library";
import { citedPassage, CopyButton, OpenSourceButton } from "./Reader";

type SearchProps = {
  onOpen: (id: string, timestamp?: string) => void;
  /** Library to search when the screen opens ("Search this library"). */
  initialLibrary?: string | null;
  /** Words to search when the screen opens ("Search instead" from Ask). */
  initialQuery?: string;
};

const ALL = "all";

export function hitLine(hit: SearchHit, copy: Copy, title: string): string {
  const parts = [title, hit.speaker ?? null].filter(Boolean);
  return parts.join(" · ") || copy.readerTitle;
}

export function labDetails(hit: SearchHit, copy: Copy): string {
  const parts: string[] = [];
  if (hit.bm25_rank != null) {
    parts.push(`${copy.labKeyword} #${hit.bm25_rank}`);
  }
  if (hit.dense_rank != null) {
    parts.push(`${copy.labMeaning} #${hit.dense_rank}`);
  }
  if (hit.rerank_score != null) {
    parts.push(`${copy.labRerank} ${hit.rerank_score.toFixed(2)}`);
  }
  if (hit.score != null) {
    parts.push(`${copy.labScore} ${hit.score.toFixed(3)}`);
  }
  return parts.join(" · ");
}

export function modeLabel(mode: string, copy: Copy): string {
  if (/hybrid/i.test(mode)) {
    return copy.searchModeHybrid;
  }
  if (/dense|meaning|vector/i.test(mode)) {
    return copy.searchModeMeaning;
  }
  return copy.searchModeKeyword;
}

/** Creators named in the library, for the creator filter (sorted, each once). */
export function creatorsOf(transcripts: Array<{ creator?: string | null }>): string[] {
  return [...new Set(transcripts.map((item) => item.creator?.trim() ?? "").filter(Boolean))].sort((a, b) =>
    a.localeCompare(b),
  );
}

export function confidenceLabel(confidence: string, copy: Copy): string {
  switch (confidence) {
    case "high":
      return copy.confidenceHigh;
    case "medium":
      return copy.confidenceMedium;
    case "low":
      return copy.confidenceLow;
    default:
      return copy.confidenceNone;
  }
}

export function Search({ onOpen, initialLibrary = null, initialQuery = "" }: SearchProps) {
  const copy = useCopy();
  const { hasTranscripts, libraries, transcripts, titleOf } = useLibrary();
  const [query, setQuery] = useState(initialQuery);
  const [library, setLibrary] = useState<string>(initialLibrary ?? ALL);
  const [language, setLanguage] = useState<string>(ALL);
  const [creator, setCreator] = useState<string>(ALL);
  const [lab, setLab] = useState(false);
  const [response, setResponse] = useState<SearchResponse | null>(null);
  const [failed, setFailed] = useState(false);
  const sequence = useRef(0);

  const languages = [...new Set(transcripts.map((item) => item.language).filter((value): value is string => Boolean(value)))];
  const creators = creatorsOf(transcripts);
  const filtered = library !== ALL || language !== ALL || creator !== ALL;

  async function runSearch(next: string, nextLibrary = library, nextLanguage = language, nextCreator = creator) {
    const ticket = ++sequence.current;
    if (!next.trim()) {
      setResponse(null);
      setFailed(false);
      return;
    }
    try {
      const raw = await invokeCommand<unknown>("search_query", {
        query: next,
        library: nextLibrary === ALL ? null : nextLibrary,
        language: nextLanguage === ALL ? null : nextLanguage,
        creator: nextCreator === ALL ? null : nextCreator,
        limit: 20,
      });
      if (ticket === sequence.current) {
        setResponse(toSearchResponse(raw));
        setFailed(false);
      }
    } catch {
      if (ticket === sequence.current) {
        setFailed(true);
      }
    }
  }

  useEffect(() => {
    const timer = setTimeout(() => {
      void runSearch(query);
    }, 120);
    return () => clearTimeout(timer);
    // runSearch reads the latest filters through its arguments.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [query, library, language, creator]);

  const libraryOptions = [
    { value: ALL, label: copy.searchAllLibraries },
    ...libraries.filter((item) => !item.is_default).map((item) => ({ value: item.id, label: item.name })),
  ];
  const languageOptions = [
    { value: ALL, label: copy.searchAllLanguages },
    ...languages.map((code) => ({
      value: code,
      label: code === "el" ? copy.onboardingGreek : code === "en" ? copy.onboardingEnglish : code,
    })),
  ];

  return (
    <VStack gap={5}>
      <Heading level={1}>{copy.searchTitle}</Heading>
      <Text as="p" color="secondary">
        {copy.searchBody}
      </Text>
      <TextInput
        label={copy.searchLabel}
        type="search"
        value={query}
        placeholder={copy.searchLabel}
        startIcon="search"
        width="100%"
        hasAutoFocus
        onChange={setQuery}
      />
      <HStack gap={3} wrap="wrap">
        <Selector
          label={copy.searchLibrary}
          options={libraryOptions}
          value={library}
          onChange={(value) => setLibrary(typeof value === "string" ? value : ALL)}
        />
        <Selector
          label={copy.searchLanguage}
          options={languageOptions}
          value={language}
          onChange={(value) => setLanguage(typeof value === "string" ? value : ALL)}
        />
        {creators.length > 1 ? (
          <Selector
            label={copy.searchCreator}
            options={[{ value: ALL, label: copy.searchAllCreators }, ...creators.map((name) => ({ value: name, label: name }))]}
            value={creator}
            onChange={(value) => setCreator(typeof value === "string" ? value : ALL)}
          />
        ) : null}
        <Switch label={copy.searchLab} value={lab} onChange={setLab} />
      </HStack>
      {failed ? <Banner status="error" title={copy.searchFailed} /> : null}
      {!hasTranscripts ? (
        <EmptyState title={copy.searchIdle} description={copy.addFootnote} headingLevel={2} />
      ) : response === null ? (
        <EmptyState title={copy.searchIdle} description={copy.searchBody} headingLevel={2} />
      ) : response.results.length === 0 ? (
        <EmptyState
          title={copy.searchEmpty}
          description={copy.searchEmptyHint}
          headingLevel={2}
          actions={
            filtered ? (
              <Button
                label={copy.searchAll}
                variant="secondary"
                size="lg"
                onClick={() => {
                  setLibrary(ALL);
                  setLanguage(ALL);
                  setCreator(ALL);
                }}
              />
            ) : undefined
          }
        />
      ) : (
        <VStack gap={3}>
          {response.confidence === "low" ? <Banner status="warning" title={copy.askLow} /> : null}
          <Text as="p" color="secondary">
            {plural(response.results.length, copy.searchSummaryOne, copy.searchSummary, {
              mode: modeLabel(response.search_mode, copy),
              confidence: confidenceLabel(response.confidence, copy),
            })}
          </Text>
          <List hasDividers>
            {response.results.map((hit) => {
              const title = hit.title ?? titleOf(hit.transcript_id);
              const link = sourceLink(hit);
              const timed = hit.start_ms != null || /^\d/.test(hit.timestamp);
              return (
                <ListItem
                  key={hit.id}
                  label={<Text>{hit.text}</Text>}
                  description={lab ? `${hitLine(hit, copy, title)} · ${labDetails(hit, copy)}` : hitLine(hit, copy, title)}
                  endContent={
                    <HStack gap={2} wrap="wrap">
                      <Button
                        label={timed ? `${copy.openAt} ${hit.timestamp}` : copy.readerShowLine}
                        variant="secondary"
                        onClick={() => onOpen(hit.transcript_id, hit.timestamp)}
                      />
                      <CopyButton label={copy.copyPassage} text={citedPassage(hit, title, copy)} />
                      {link ? <OpenSourceButton label={copy.openSource} url={link} /> : null}
                    </HStack>
                  }
                />
              );
            })}
          </List>
        </VStack>
      )}
    </VStack>
  );
}
