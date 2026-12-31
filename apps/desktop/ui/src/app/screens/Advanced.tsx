/**
 * Advanced model selection (D7 amendment, D36): local models first. Shown in
 * Settings behind the Advanced toggle, never on the main path.
 */
import { useEffect, useMemo, useState } from "react";
import { Selector } from "@astryxdesign/core/Selector";
import { VStack } from "@astryxdesign/core/Stack";
import { Heading, Text } from "@astryxdesign/core/Text";
import { invokeCommand } from "../../ipc/client";
import { useComponents } from "../shell/components-store";
import { isUnusable, type ComponentRow } from "../shell/components-model";
import { fill, useShellStrings, type ShellStrings } from "../shell/strings";

export type ModelOption = { value: string; label: string };

/**
 * "starter" and "larger" are the values the settings command stores today.
 * When the components list names more than one answer model, each one is
 * offered by id, with its model name (D11) and whether it is on this PC.
 */
export function modelOptions(rows: ComponentRow[], s: ShellStrings): ModelOption[] {
  const chat = rows.filter((row) => row.role === "chat" && !isUnusable(row));
  if (chat.length <= 1) {
    // Only answer models the manifest really lists: no "larger" until one ships.
    const starter = chat[0];
    const starterLabel = starter?.modelName ? `${s.advStarter} · ${starter.modelName}` : s.advStarter;
    return [{ value: "starter", label: starterLabel }];
  }
  return chat.map((row, index) => {
    const base = index === 0 ? s.advStarter : (row.modelName ?? row.name ?? s.advLarger);
    const named = index === 0 && row.modelName ? `${base} · ${row.modelName}` : base;
    return {
      value: index === 0 ? "starter" : row.id,
      label: row.status === "ready" ? named : fill(s.advNotDownloaded, { name: named }),
    };
  });
}

type AdvancedProps = {
  /** Inside Settings the heading is a section heading. */
  headingLevel?: 1 | 2 | 3;
  /** Inside Settings' Advanced section, which already has the heading and the explanation. */
  isEmbedded?: boolean;
};

export function Advanced({ headingLevel = 1, isEmbedded = false }: AdvancedProps) {
  const s = useShellStrings();
  const { rows, summary } = useComponents();
  const [model, setModel] = useState<string>("starter");
  const [saved, setSaved] = useState(false);
  const options = useMemo(() => modelOptions(rows, s), [rows, s]);

  useEffect(() => {
    void invokeCommand<{ model?: unknown } | null>("settings_get")
      .then((settings) => {
        if (settings && typeof settings.model === "string" && settings.model) {
          setModel(settings.model);
        }
      })
      .catch(() => undefined);
  }, []);

  const value = options.some((option) => option.value === model) ? model : (options[0]?.value ?? "starter");

  return (
    <VStack gap={4}>
      {isEmbedded ? null : (
        <>
          <Heading level={headingLevel}>{s.advTitle}</Heading>
          <Text as="p" color="secondary">
            {s.setAdvancedBody}
          </Text>
        </>
      )}
      {summary.answersPossible ? (
        <Selector
          label={s.advModel}
          description={s.advModelHint}
          options={options}
          value={value}
          width="100%"
          isDisabled={options.length < 2}
          onChange={(next) => {
            if (typeof next !== "string" || !next) {
              return;
            }
            setModel(next);
            setSaved(false);
            void invokeCommand("settings_set", { model: next })
              .then(() => setSaved(true))
              .catch(() => undefined);
          }}
        />
      ) : (
        <Text as="p">{s.homeChatbotSmallPc}</Text>
      )}
      {saved ? (
        <Text type="supporting" color="secondary" aria-live="polite">
          {s.advSaved}
        </Text>
      ) : null}
    </VStack>
  );
}
