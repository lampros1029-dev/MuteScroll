import { useEffect, useState } from "react";
import { Heading } from "@astryxdesign/core/Heading";
import { Selector } from "@astryxdesign/core/Selector";
import { VStack } from "@astryxdesign/core/Stack";
import { Text } from "@astryxdesign/core/Text";
import { copy } from "../../copy/en";
import type { Settings } from "../../ipc/bindings";
import { invokeCommand } from "../../ipc/client";

const MODEL_OPTIONS = [
  { value: "starter", label: copy.modelStarter },
  { value: "larger", label: copy.modelLarger },
];

export function Advanced() {
  const [model, setModel] = useState<string>("starter");

  useEffect(() => {
    void invokeCommand<Settings>("settings_get").then((settings) => {
      setModel(settings.model);
    });
  }, []);

  return (
    <VStack gap={5}>
      <Heading level={1}>{copy.advancedTitle}</Heading>
      <Text as="p" color="secondary">
        {copy.advancedBody}
      </Text>
      <Selector
        label={copy.modelLabel}
        description={copy.modelDescription}
        options={MODEL_OPTIONS}
        value={model}
        width="100%"
        onChange={(value) => {
          if (value !== "starter" && value !== "larger") {
            return;
          }
          setModel(value);
          void invokeCommand<Settings>("settings_set", { model: value });
        }}
      />
    </VStack>
  );
}
