/**
 * "Allow «X» to search your libraries?" (lane L4). The MCP server tells an assistant the user
 * has not answered for that MuteScroll Desktop is asking, and the core emits
 * `assistants://pending` with the client name. This prompt shows on every screen of the app
 * frame, one assistant at a time, and answers with `assistants_decide_client { client, allow }`.
 */
import { useCallback, useEffect, useState } from "react";
import { Button } from "@astryxdesign/core/Button";
import { Dialog, DialogHeader } from "@astryxdesign/core/Dialog";
import { Layout, LayoutContent, LayoutFooter } from "@astryxdesign/core/Layout";
import { HStack, VStack } from "@astryxdesign/core/Stack";
import { Text } from "@astryxdesign/core/Text";
import { fill, useCopy } from "../copy";
import { toAssistantsState, toPendingClient } from "../ipc/adapters";
import { EVENTS } from "../ipc/bindings";
import { invokeCommand, listenEvent, type Unlisten } from "../ipc/client";
import { useLibrary } from "./library";

/** Window event the prompt and the Connect screen send after an answer, so both lists stay current. */
export const ASSISTANTS_CHANGED = "ms-assistants-changed";

/** The assistant to ask about now: the first waiting one the user has not put off. */
export function nextPrompt(pending: readonly string[], later: readonly string[]): string | null {
  return pending.find((name) => !later.includes(name)) ?? null;
}

/** A new request from an assistant the user put off asks again; others stay put off. */
export function afterRequest(later: readonly string[], client: string): string[] {
  return later.filter((name) => name !== client);
}

export function AssistantPrompt() {
  const copy = useCopy();
  const { libraries } = useLibrary();
  const [pending, setPending] = useState<string[]>([]);
  const [later, setLater] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);

  const load = useCallback(() => {
    void invokeCommand<unknown>("assistants_decide_client")
      .then((raw) => setPending(toAssistantsState(raw).pending))
      .catch(() => undefined);
  }, []);

  useEffect(() => {
    let alive = true;
    let stop: Unlisten | null = null;
    load();
    void listenEvent<unknown>(EVENTS.assistantsPending, (payload) => {
      const client = toPendingClient(payload);
      if (!client) {
        return;
      }
      setLater((current) => afterRequest(current, client));
      setPending((current) => (current.includes(client) ? current : [...current, client]));
      // The core's list is the source of truth (the client may have been answered meanwhile).
      load();
    }).then((unlisten) => {
      if (alive) {
        stop = unlisten;
      } else {
        unlisten();
      }
    });
    window.addEventListener(ASSISTANTS_CHANGED, load);
    return () => {
      alive = false;
      stop?.();
      window.removeEventListener(ASSISTANTS_CHANGED, load);
    };
  }, [load]);

  const client = nextPrompt(pending, later);
  const shared = libraries.filter((item) => item.shared).map((item) => item.name);

  function decide(allow: boolean) {
    if (!client) {
      return;
    }
    setBusy(true);
    void invokeCommand<unknown>("assistants_decide_client", { client, allow })
      .then((raw) => {
        setPending(toAssistantsState(raw).pending);
        window.dispatchEvent(new CustomEvent(ASSISTANTS_CHANGED));
      })
      .catch(() => undefined)
      .finally(() => setBusy(false));
  }

  function putOff() {
    if (client) {
      setLater((current) => [...current, client]);
    }
  }

  const title = client ? fill(copy.connectPendingAsk, { name: client }) : "";
  return (
    <Dialog
      isOpen={client !== null}
      onOpenChange={(open) => (open ? null : putOff())}
      purpose="form"
    >
      <Layout
        header={<DialogHeader title={title} onOpenChange={(open) => (open ? null : putOff())} />}
        content={
          <LayoutContent>
            <VStack gap={3}>
              <Text as="p">{client ? fill(copy.assistantAskBody, { name: client }) : null}</Text>
              <Text as="p" color="secondary">
                {shared.length > 0 ? fill(copy.assistantAskShared, { names: shared.join(", ") }) : copy.assistantAskNoneShared}
              </Text>
            </VStack>
          </LayoutContent>
        }
        footer={
          <LayoutFooter>
            <HStack gap={3} wrap="wrap">
              <Button label={copy.connectAllowOne} variant="primary" size="lg" isLoading={busy} onClick={() => decide(true)} />
              <Button label={copy.connectDenyOne} variant="secondary" size="lg" isDisabled={busy} onClick={() => decide(false)} />
              <Button label={copy.assistantAskLater} variant="ghost" size="lg" isDisabled={busy} onClick={putOff} />
            </HStack>
          </LayoutFooter>
        }
      />
    </Dialog>
  );
}
