import { useEffect } from "react";
import { Heading } from "@astryxdesign/core/Heading";
import { Spinner } from "@astryxdesign/core/Spinner";
import { VStack } from "@astryxdesign/core/Stack";
import { Text } from "@astryxdesign/core/Text";
import { copy } from "../../copy/en";
import { invokeCommand } from "../../ipc/client";

type SplashProps = {
  onReady: () => void;
};

export function Splash({ onReady }: SplashProps) {
  useEffect(() => {
    void invokeCommand("repair_verify").finally(() => {
      onReady();
    });
  }, [onReady]);

  return (
    <VStack gap={4}>
      <Heading level={1}>{copy.product}</Heading>
      <Spinner label={copy.splashChecking} />
      <Text as="p">{copy.splashChecking}</Text>
    </VStack>
  );
}
