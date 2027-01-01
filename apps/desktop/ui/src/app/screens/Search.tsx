import { useEffect, useRef, useState } from "react";
import { Banner } from "@astryxdesign/core/Banner";
import { Button } from "@astryxdesign/core/Button";
import { EmptyState } from "@astryxdesign/core/EmptyState";
import { Heading } from "@astryxdesign/core/Heading";
import { List, ListItem } from "@astryxdesign/core/List";
import { Selector } from "@astryxdesign/core/Selector";
import { Spinner } from "@astryxdesign/core/Spinner";
import { HStack, VStack } from "@astryxdesign/core/Stack";
import { Switch } from "@astryxdesign/core/Switch";
import { Text } from "@astryxdesign/core/Text";
import { TextInput } from "@astryxdesign/core/TextInput";
import { plural, useCopy, useLanguage, type Copy } from "../../copy";
import type { SearchHit, SearchResponse } from "../../ipc/bindings";
import { sourceLink, toSearchResponse } from "../../ipc/adapters";
import { invokeCommand } from "../../ipc/client";
import { languageLabel } from "../../languages";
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

/** Search while typing. */
const SEARCH_AFTER_MS = 120;
/** A search still running this long after typing says so (most take a tenth of a second). */
const SAY_SEARCHING_AFTER_MS = 500;
/** Once typing stops, let the reranker (a second or two on a processor) improve the order. */
const REFINE_AFTER_MS = 700;
/** How long to go without asking for a reranker after the app said it has none (it may still be starting). */
const NO_RERANKER_REST_MS = 60_000;

/** The search model was too busy (a slow PC reading new transcripts), or it is not here yet. */
const byWordsOnly = (response: SearchResponse) => response.search_mode === "keyword_only";

/**
 * The results to show when the second reading arrives: it replaces the quick ones when the
 * reranker really ran, or when it searched by meaning and they went by words alone, and never
 * under the hands of someone already using the list.
 */
export function refineResults(
  quick: SearchResponse | null,
  refined: SearchResponse,
  inUse: boolean,
): SearchResponse | null {
  if (quick === null) {
    return refined;
  }
  const better = refined.rerank_mode === "on" || (byWordsOnly(quick) && !byWordsOnly(refined));
  return better && !inUse ? refined : quick;
}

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
  const uiLanguage = useLanguage();
  const { hasTranscripts, libraries, transcripts, titleOf } = useLibrary();
  const [query, setQuery] = useState(initialQuery);
  const [library, setLibrary] = useState<string>(initialLibrary ?? ALL);
  const [language, setLanguage] = useState<string>(ALL);
  const [creator, setCreator] = useState<string>(ALL);
  const [lab, setLab] = useState(false);
  const [response, setResponse] = useState<SearchResponse | null>(null);
  const [failed, setFailed] = useState(false);
  /** The search for what is typed now takes long enough to say so. */
  const [searching, setSearching] = useState(false);
  const turn = useRef(0);
  /** The pointer moved over the results, or the keyboard is in them, since they were shown. */
  const listInUse = useRef(false);
  /** The app said it has no reranker: do not ask again before this time. */
  const refineAgainAt = useRef(0);

  const languages = [...new Set(transcripts.map((item) => item.language).filter((value): value is string => Boolean(value)))];
  const creators = creatorsOf(transcripts);
  const filtered = library !== ALL || language !== ALL || creator !== ALL;

  useEffect(() => {
    // Answers to an earlier query or filter are dropped.
    const mine = ++turn.current;
    const search = async (rerank: boolean) =>
      toSearchResponse(
        await invokeCommand<unknown>("search_query", {
          query,
          library: library === ALL ? null : library,
          language: language === ALL ? null : language,
          creator: creator === ALL ? null : creator,
          limit: 20,
          rerank,
        }),
      );
    let refined = false;
    /** The results on screen are this search's, not an earlier one's. */
    let shown = false;
    /** The second reading was asked for, typing has stopped, and the first one went by words alone. */
    let asked = false;
    let settled = false;
    let byWords = false;
    const refine = () => {
      if (asked) {
        return;
      }
      asked = true;
      search(true).then(
        (better) => {
          if (better.rerank_mode === "none" && better.results.length > 0) {
            refineAgainAt.current = Date.now() + NO_RERANKER_REST_MS;
          }
          if (mine === turn.current && (better.rerank_mode === "on" || !byWordsOnly(better))) {
            refined = true;
            answered();
            if (shown) {
              setResponse((quick) => refineResults(quick, better, listInUse.current));
            } else {
              listInUse.current = false;
              setResponse(better);
            }
            setFailed(false);
          }
        },
        // The quick results stay.
        () => undefined,
      );
    };
    const searchingTimer = setTimeout(() => setSearching(Boolean(query.trim())), SAY_SEARCHING_AFTER_MS);
    const answered = () => {
      clearTimeout(searchingTimer);
      setSearching(false);
    };
    const quickTimer = setTimeout(() => {
      if (!query.trim()) {
        answered();
        setResponse(null);
        setFailed(false);
        return;
      }
      search(false).then(
        (quick) => {
          if (mine === turn.current) {
            answered();
          }
          if (mine === turn.current && !refined) {
            listInUse.current = false;
            shown = true;
            setResponse(quick);
            setFailed(false);
          }
          byWords = byWordsOnly(quick);
          if (mine === turn.current && byWords && settled) {
            refine();
          }
        },
        () => {
          if (mine === turn.current) {
            answered();
          }
          if (mine === turn.current && !refined) {
            setFailed(true);
          }
        },
      );
    }, SEARCH_AFTER_MS);
    const refineTimer = setTimeout(() => {
      settled = true;
      if (query.trim() && (byWords || Date.now() >= refineAgainAt.current)) {
        refine();
      }
    }, REFINE_AFTER_MS);
    return () => {
      clearTimeout(searchingTimer);
      clearTimeout(quickTimer);
      clearTimeout(refineTimer);
    };
  }, [query, library, language, creator]);

  // Results never change under someone already using a list, the closest passages included.
  const markInUse = () => {
    listInUse.current = true;
  };
  const hitList = (hits: SearchHit[]) => (
    <List hasDividers>
      {hits.map((hit) => {
        const title = hit.title ?? titleOf(hit.transcript_id);
        const link = sourceLink(hit);
        const timed = hit.start_ms != null || /^\d/.test(hit.timestamp);
        return (
          <ListItem
            key={hit.id}
            label={<Text>{hit.text}</Text>}
            // An element, not a string: Astryx cuts a string description after one line.
            description={<>{lab ? `${hitLine(hit, copy, title)} · ${labDetails(hit, copy)}` : hitLine(hit, copy, title)}</>}
            endContent={
              // Capped, so long button labels take a second row and not the passage's room.
              <HStack gap={2} wrap="wrap" hAlign="end" maxWidth="24rem">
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
  );

  const libraryOptions = [
    { value: ALL, label: copy.searchAllLibraries },
    ...libraries.filter((item) => !item.is_default).map((item) => ({ value: item.id, label: item.name })),
  ];
  const languageOptions = [
    { value: ALL, label: copy.searchAllLanguages },
    ...languages.map((code) => ({ value: code, label: languageLabel(code, uiLanguage) })),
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
      {searching && hasTranscripts ? <Spinner label={copy.searchRunning} aria-label={copy.searchRunning} /> : null}
      {!hasTranscripts ? (
        <EmptyState title={copy.searchIdle} description={copy.addFootnote} headingLevel={2} />
      ) : response === null && searching ? null : response === null ? (
        <EmptyState title={copy.searchIdle} description={copy.searchBody} headingLevel={2} />
      ) : response.results.length === 0 ? (
        <VStack gap={4}>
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
          {response.closest?.length ? (
            <VStack gap={2} onPointerMove={markInUse} onFocus={markInUse}>
              <Text as="p" color="secondary">
                {copy.askClosest}
              </Text>
              {hitList(response.closest)}
            </VStack>
          ) : null}
        </VStack>
      ) : (
        <VStack gap={3} onPointerMove={markInUse} onFocus={markInUse}>
          {response.confidence === "low" ? <Banner status="warning" title={copy.askLow} /> : null}
          <Text as="p" color="secondary">
            {plural(response.results.length, copy.searchSummaryOne, copy.searchSummary, {
              mode: modeLabel(response.search_mode, copy),
              confidence: confidenceLabel(response.confidence, copy),
            })}
          </Text>
          {hitList(response.results)}
        </VStack>
      )}
    </VStack>
  );
}
