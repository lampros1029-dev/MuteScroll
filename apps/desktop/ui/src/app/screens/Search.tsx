import { useState } from "react";
import { EmptyState } from "@astryxdesign/core/EmptyState";
import { Heading } from "@astryxdesign/core/Heading";
import { List, ListItem } from "@astryxdesign/core/List";
import { VStack } from "@astryxdesign/core/Stack";
import { Text } from "@astryxdesign/core/Text";
import { TextInput } from "@astryxdesign/core/TextInput";
import { copy } from "../../copy/en";
import type { SearchResponse } from "../../ipc/bindings";
import { invokeCommand } from "../../ipc/client";
import { useLibrary } from "../library";

type SearchProps = {
  onOpen: (id: string, timestamp?: string) => void;
};

export function Search({ onOpen }: SearchProps) {
  const { hasTranscripts } = useLibrary();
  const [query, setQuery] = useState("");
  const [response, setResponse] = useState<SearchResponse | null>(null);

  async function runSearch(next: string) {
    setQuery(next);
    if (!next.trim()) {
      setResponse(null);
      return;
    }
    const result = await invokeCommand<SearchResponse>("search_query", { query: next });
    setResponse(result);
  }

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
        onChange={(value) => {
          void runSearch(value);
        }}
      />
      {!hasTranscripts ? (
        <EmptyState title={copy.searchIdle} description={copy.addFootnote} headingLevel={2} />
      ) : response === null ? (
        <EmptyState title={copy.searchIdle} description={copy.searchBody} headingLevel={2} />
      ) : response.results.length === 0 ? (
        <EmptyState title={copy.searchEmpty} headingLevel={2} />
      ) : (
        <VStack gap={3}>
          <Text as="p" color="secondary">
            {copy.searchLab}: {copy.searchMode} {response.search_mode}. {copy.searchConfidence}{" "}
            {response.confidence}.
          </Text>
          <List hasDividers>
            {response.results.map((hit) => (
              <ListItem
                key={hit.id}
                label={hit.text}
                description={`${copy.openAt} ${hit.timestamp}`}
                onClick={() => onOpen(hit.transcript_id, hit.timestamp)}
              />
            ))}
          </List>
        </VStack>
      )}
    </VStack>
  );
}
