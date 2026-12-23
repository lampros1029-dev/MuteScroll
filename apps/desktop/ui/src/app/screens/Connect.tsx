import { useEffect, useState } from "react";
import { Button } from "@astryxdesign/core/Button";
import { Dialog, DialogHeader } from "@astryxdesign/core/Dialog";
import { Heading } from "@astryxdesign/core/Heading";
import { Layout, LayoutContent, LayoutFooter } from "@astryxdesign/core/Layout";
import { HStack, VStack } from "@astryxdesign/core/Stack";
import { StatusDot } from "@astryxdesign/core/StatusDot";
import { Tab, TabList } from "@astryxdesign/core/TabList";
import { Text } from "@astryxdesign/core/Text";
import { copy } from "../../copy/en";
import type { DetectedClient } from "../../ipc/bindings";
import { invokeCommand } from "../../ipc/client";

const ASSISTANTS = [
  { id: "claude", label: copy.connectClaude },
  { id: "codex", label: copy.connectCodex },
  { id: "cursor", label: copy.connectCursor },
  { id: "vscode", label: copy.connectVsCode },
] as const;

export function Connect() {
  const [selected, setSelected] = useState<(typeof ASSISTANTS)[number]["id"]>("claude");
  const [consentOpen, setConsentOpen] = useState(false);
  const [copied, setCopied] = useState(false);
  const [selfTest, setSelfTest] = useState<string | null>(null);
  const [found, setFound] = useState<Record<string, boolean>>({
    claude: false,
    codex: false,
    cursor: false,
    vscode: false,
  });
  const current = ASSISTANTS.find((item) => item.id === selected) ?? ASSISTANTS[0];
  const currentFound = found[current.id] ?? false;

  useEffect(() => {
    void invokeCommand<DetectedClient[]>("connect_detect").then((items) => {
      const next: Record<string, boolean> = {};
      for (const item of items) {
        next[item.id] = item.found;
      }
      setFound((currentFoundMap) => ({ ...currentFoundMap, ...next }));
    });
  }, []);

  return (
    <VStack gap={5}>
      <Heading level={1}>{copy.connectTitle}</Heading>
      <Text as="p" color="secondary">
        {copy.connectBody}
      </Text>
      <TabList
        value={selected}
        onChange={(value) => {
          if (ASSISTANTS.some((item) => item.id === value)) {
            setSelected(value as (typeof ASSISTANTS)[number]["id"]);
          }
        }}
      >
        {ASSISTANTS.map((item) => (
          <Tab key={item.id} value={item.id} label={item.label} />
        ))}
      </TabList>
      <HStack gap={2} vAlign="center">
        <StatusDot
          variant={currentFound ? "success" : "neutral"}
          label={currentFound ? copy.connectFound : copy.connectMissing}
        />
        <Text>{currentFound ? copy.connectFound : copy.connectMissing}</Text>
      </HStack>
      <VStack gap={2}>
        <Text as="p">1. {copy.connectStep1}</Text>
        <Text as="p">2. {copy.connectStep2}</Text>
        <Text as="p">3. {copy.connectStep3}</Text>
      </VStack>
      <Button
        label={copy.connectStep1}
        variant="primary"
        size="lg"
        onClick={() => setConsentOpen(true)}
      />
      <Text as="p" color="secondary">
        {copy.connectTryLabel}: {copy.connectTry}
      </Text>
      <Text as="p" color="secondary">
        {copy.connectGuide}: {current.label}
      </Text>
      <Button
        label={copied ? copy.helpCopied : copy.connectCopyPrompt}
        variant="secondary"
        size="lg"
        className="ms-copy-action"
        onClick={() => {
          void navigator.clipboard.writeText(copy.connectTry).then(() => {
            setCopied(true);
          });
        }}
      />
      <Button
        label={copy.connectSelfTest}
        variant="secondary"
        size="lg"
        onClick={() => {
          void invokeCommand<{ ok?: boolean } | boolean | unknown[]>("connect_selftest").then((result) => {
            const ok =
              result === true ||
              (typeof result === "object" && result !== null && "ok" in result && result.ok === true);
            setSelfTest(ok ? copy.connectSelfTestOk : copy.connectSelfTestWait);
          });
        }}
      />
      {selfTest ? <Text as="p">{selfTest}</Text> : null}
      <Text as="p" color="secondary">
        {copy.connectWrong} {copy.connectWrongBody}
      </Text>
      <Dialog isOpen={consentOpen} onOpenChange={setConsentOpen} purpose="form">
        <Layout
          header={
            <DialogHeader title={copy.connectConfirm} onOpenChange={setConsentOpen} />
          }
          content={
            <LayoutContent>
              <Text as="p">{copy.connectConsent}</Text>
            </LayoutContent>
          }
          footer={
            <LayoutFooter>
              <HStack gap={3}>
                <Button
                  label={copy.connectConfirm}
                  variant="primary"
                  size="lg"
                  onClick={() => {
                    void invokeCommand("connect_apply", { client: current.id });
                    setConsentOpen(false);
                  }}
                />
                <Button
                  label={copy.connectCancel}
                  variant="secondary"
                  size="lg"
                  onClick={() => setConsentOpen(false)}
                />
              </HStack>
            </LayoutFooter>
          }
        />
      </Dialog>
    </VStack>
  );
}
