import { useState } from "react";
import { Button } from "@astryxdesign/core/Button";
import { Heading } from "@astryxdesign/core/Heading";
import { List, ListItem } from "@astryxdesign/core/List";
import { VStack } from "@astryxdesign/core/Stack";
import { Text } from "@astryxdesign/core/Text";
import { copy } from "../../copy/en";
import { invokeCommand } from "../../ipc/client";

const ACTIONS = [
  { command: "repair_verify", labelKey: "repairVerify" },
  { command: "repair_rebuild_index", labelKey: "repairRebuild" },
  { command: "repair_restore_backup", labelKey: "repairRestore" },
  { command: "repair_reset_settings", labelKey: "repairReset" },
  { command: "repair_safe_mode", labelKey: "repairSafe" },
] as const;

export function Repair() {
  const [done, setDone] = useState<string | null>(null);

  return (
    <VStack gap={5}>
      <Heading level={1}>{copy.repairTitle}</Heading>
      <Text as="p" color="secondary">
        {copy.repairBody}
      </Text>
      <List hasDividers>
        {ACTIONS.map((action) => (
          <ListItem
            key={action.command}
            label={copy[action.labelKey]}
            endContent={
              <Button
                label={copy.repairRun}
                variant="secondary"
                size="lg"
                onClick={() => {
                  void invokeCommand(action.command).then(() => {
                    setDone(copy[action.labelKey]);
                  });
                }}
              />
            }
          />
        ))}
      </List>
      {done ? (
        <Text as="p">
          {done}. {copy.repairDone}
        </Text>
      ) : null}
    </VStack>
  );
}
