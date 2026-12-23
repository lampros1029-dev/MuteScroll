import { Button } from "@astryxdesign/core/Button";
import { EmptyState } from "@astryxdesign/core/EmptyState";
import { Heading } from "@astryxdesign/core/Heading";
import { List, ListItem } from "@astryxdesign/core/List";
import { HStack, VStack } from "@astryxdesign/core/Stack";
import { Text } from "@astryxdesign/core/Text";
import { copy } from "../../copy/en";
import { useLibrary } from "../library";

type HomeProps = {
  onAdd: () => void;
  onSearch: () => void;
  onAsk: () => void;
  onOpen: (id: string) => void;
};

export function Home({ onAdd, onSearch, onAsk, onOpen }: HomeProps) {
  const { transcripts, hasTranscripts, loadSample } = useLibrary();

  return (
    <VStack gap={5}>
      <Heading level={1}>{copy.homeTitle}</Heading>
      <Text as="p">{copy.promise}</Text>
      <Text as="p" color="secondary">
        {copy.homeBody} {copy.privacy} {copy.paletteHint}
      </Text>
      <HStack gap={3} wrap="wrap">
        <Button label={copy.homeStart} variant="primary" size="lg" onClick={onAdd} />
        <Button
          label={copy.addSample}
          variant="secondary"
          size="lg"
          onClick={() => {
            void loadSample();
          }}
        />
      </HStack>
      {hasTranscripts ? (
        <VStack gap={4}>
          <List header={copy.homeRecent} hasDividers>
            {transcripts.map((item) => (
              <ListItem
                key={item.id}
                label={item.title}
                description={copy.addReady}
                onClick={() => onOpen(item.id)}
              />
            ))}
          </List>
          <HStack gap={3} wrap="wrap">
            <Button label={copy.homeSearch} variant="secondary" size="lg" onClick={onSearch} />
            <Button label={copy.homeAsk} variant="secondary" size="lg" onClick={onAsk} />
          </HStack>
        </VStack>
      ) : (
        <EmptyState title={copy.homeEmpty} description={copy.addFootnote} headingLevel={2} />
      )}
    </VStack>
  );
}
