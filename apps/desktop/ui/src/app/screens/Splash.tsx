import { useEffect, useRef } from "react";
import { Center } from "@astryxdesign/core/Center";
import { Spinner } from "@astryxdesign/core/Spinner";
import { VStack } from "@astryxdesign/core/Stack";
import { Heading, Text } from "@astryxdesign/core/Text";
import { invokeCommand, invokeOptional } from "../../ipc/client";
import { MuteScrollMark } from "../shell/icons";
import { StageScreen } from "../shell/stage";
import { useShellStrings } from "../shell/strings";

export type HealthResult = {
  healthy: boolean;
  message: string | null;
  /** The core started in safe mode after a problem (no GPU, no chat autoload). */
  safeMode?: boolean;
};

/** `safe_mode: true` on `settings_get` or `runtime_status` (lane L5 / L2), if the core reports it. */
export function reportsSafeMode(...answers: unknown[]): boolean {
  return answers.some(
    (answer) => Boolean(answer) && typeof answer === "object" && (answer as { safe_mode?: unknown }).safe_mode === true,
  );
}

type SplashProps = {
  /** `healthy: false` when the quick self-test failed; the app then opens Repair. */
  onDone: (result: HealthResult) => void;
};

/** `repair_*` commands answer `true` (Rust) or `{ ok: true }` (older mocks). */
export function verifyResultHealthy(result: unknown): boolean {
  if (result === false) {
    return false;
  }
  if (result && typeof result === "object" && "ok" in result) {
    return (result as { ok?: unknown }).ok !== false;
  }
  return true;
}

/**
 * The health splash's quick self-test (< 1 s, ULTRAPLAN 6.2 and 7.7): the
 * settings store answers, and the answer engine has not reported a failure.
 * The full file check (`repair_verify` re-hashes every model) stays in Repair.
 */
export function healthFrom(settingsOk: boolean, runtime: unknown, settings: unknown = null): HealthResult {
  if (!settingsOk) {
    return { healthy: false, message: null };
  }
  if (reportsSafeMode(settings, runtime)) {
    return { healthy: false, message: null, safeMode: true };
  }
  if (runtime && typeof runtime === "object") {
    const status = runtime as { embed?: unknown; chat?: unknown; message?: unknown };
    if (status.embed === "failed" || status.chat === "failed") {
      return {
        healthy: false,
        message: typeof status.message === "string" && status.message ? status.message : null,
      };
    }
  }
  return { healthy: true, message: null };
}

async function quickSelfTest(): Promise<HealthResult> {
  let settings: unknown = null;
  const settingsOk = await invokeCommand<unknown>("settings_get")
    .then((answer) => {
      settings = answer;
      return true;
    })
    .catch(() => false);
  const runtime = await invokeOptional<unknown>("runtime_status").catch(() => undefined);
  return healthFrom(settingsOk, runtime, settings);
}

export function Splash({ onDone }: SplashProps) {
  const s = useShellStrings();
  const done = useRef(onDone);
  done.current = onDone;

  useEffect(() => {
    let cancelled = false;
    void quickSelfTest().then((result) => {
      if (!cancelled) {
        done.current(result);
      }
    });
    return () => {
      cancelled = true;
    };
  }, []);

  return (
    <StageScreen width={480}>
      <Center height="100%">
        <VStack gap={4} hAlign="center">
          <MuteScrollMark size={64} />
          <Heading level={1}>{s.product}</Heading>
          <Spinner label={s.splashChecking} />
          <Text color="secondary">{s.splashChecking}</Text>
        </VStack>
      </Center>
    </StageScreen>
  );
}
