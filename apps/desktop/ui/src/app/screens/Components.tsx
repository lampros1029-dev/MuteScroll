import { useEffect, useState } from "react";
import { Button } from "@astryxdesign/core/Button";
import { Heading } from "@astryxdesign/core/Heading";
import { List, ListItem } from "@astryxdesign/core/List";
import { ProgressBar } from "@astryxdesign/core/ProgressBar";
import { HStack, VStack } from "@astryxdesign/core/Stack";
import { StatusDot } from "@astryxdesign/core/StatusDot";
import { Text } from "@astryxdesign/core/Text";
import { copy } from "../../copy/en";
import type { CommandName, ComponentState } from "../../ipc/bindings";
import { invokeCommand } from "../../ipc/client";

function componentLabel(id: string): string {
  if (id === "search") {
    return copy.componentsSearch;
  }
  if (id === "embed") {
    return copy.componentsEmbed;
  }
  return copy.componentsAnswers;
}

function statusLabel(status: string): string {
  switch (status) {
    case "ready":
      return copy.componentsReady;
    case "queued":
      return copy.componentsQueued;
    case "downloading":
      return copy.componentsDownloading;
    case "verifying":
      return copy.componentsVerifying;
    case "paused":
      return copy.componentsPaused;
    case "waiting":
      return copy.componentsWaiting;
    case "failed":
      return copy.componentsFailed;
    default:
      return status;
  }
}

function statusVariant(status: string): "success" | "warning" | "error" | "neutral" {
  if (status === "ready") {
    return "success";
  }
  if (status === "failed") {
    return "error";
  }
  if (status === "paused" || status === "waiting" || status === "queued") {
    return "warning";
  }
  return "neutral";
}

export function Components() {
  const [components, setComponents] = useState<ComponentState[]>([]);

  async function refresh() {
    const next = await invokeCommand<ComponentState[]>("components_list");
    setComponents(next);
  }

  useEffect(() => {
    void refresh();
  }, []);

  useEffect(() => {
    const busy = components.some(
      (item) => item.status === "downloading" || item.status === "verifying",
    );
    if (!busy) {
      return;
    }
    const timer = window.setInterval(() => {
      void refresh();
    }, 400);
    return () => window.clearInterval(timer);
  }, [components]);

  async function run(command: CommandName, id: string) {
    await invokeCommand(command, { id });
    await refresh();
  }

  const gettingReady = components.some(
    (item) => item.id !== "search" && item.status !== "ready",
  );

  return (
    <VStack gap={5}>
      <Heading level={1}>{copy.componentsTitle}</Heading>
      <Text as="p" color="secondary">
        {copy.componentsBody}
      </Text>
      {gettingReady ? (
        <Text as="p">{copy.componentsGettingReady}</Text>
      ) : null}
      <List hasDividers>
        {components.map((item) => (
          <ListItem
            key={item.id}
            label={componentLabel(item.id)}
            description={statusLabel(item.status)}
            startContent={
              <StatusDot variant={statusVariant(item.status)} label={statusLabel(item.status)} />
            }
            endContent={
              item.id === "search" ? null : (
                <HStack gap={2} wrap="wrap">
                  {item.status === "queued" || item.status === "failed" ? (
                    <Button
                      label={copy.componentsDownload}
                      variant="primary"
                      size="lg"
                      onClick={() => {
                        void run("components_start", item.id);
                      }}
                    />
                  ) : null}
                  {item.status === "downloading" ? (
                    <Button
                      label={copy.componentsPause}
                      variant="secondary"
                      size="lg"
                      onClick={() => {
                        void run("components_pause", item.id);
                      }}
                    />
                  ) : null}
                  {item.status === "paused" || item.status === "waiting" ? (
                    <Button
                      label={copy.componentsResume}
                      variant="primary"
                      size="lg"
                      onClick={() => {
                        void run("components_resume", item.id);
                      }}
                    />
                  ) : null}
                  {item.status !== "ready" && item.status !== "queued" ? (
                    <Button
                      label={copy.componentsCancel}
                      variant="secondary"
                      size="lg"
                      onClick={() => {
                        void run("components_cancel", item.id);
                      }}
                    />
                  ) : null}
                  {item.status === "ready" ? (
                    <Button
                      label={copy.componentsVerify}
                      variant="secondary"
                      size="lg"
                      onClick={() => {
                        void run("components_verify", item.id);
                      }}
                    />
                  ) : null}
                </HStack>
              )
            }
          />
        ))}
      </List>
      {components
        .filter((item) => item.id !== "search" && item.status !== "ready")
        .map((item) => (
          <ProgressBar
            key={`${item.id}-progress`}
            label={`${componentLabel(item.id)} · ${copy.componentsProgress}`}
            value={item.progress ?? 0}
            hasValueLabel
            isIndeterminate={item.status === "verifying"}
          />
        ))}
    </VStack>
  );
}
