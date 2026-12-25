/**
 * Onboarding (ULTRAPLAN 1.3 and 6.3): Welcome + This PC with the hardware card
 * and Start (click 1), Add transcripts (click 2), then Ask your library. Every
 * step but the language can be skipped, the step survives a restart, and the
 * downloads never block: they keep running while people add and search.
 */
import { useEffect, useMemo, useRef, useState } from "react";
import { Banner } from "@astryxdesign/core/Banner";
import { Button } from "@astryxdesign/core/Button";
import { Card } from "@astryxdesign/core/Card";
import { Dialog, DialogHeader } from "@astryxdesign/core/Dialog";
import { FileInput } from "@astryxdesign/core/FileInput";
import { Link } from "@astryxdesign/core/Link";
import { List, ListItem } from "@astryxdesign/core/List";
import { ProgressBar } from "@astryxdesign/core/ProgressBar";
import { RadioList, RadioListItem } from "@astryxdesign/core/RadioList";
import { SegmentedControl, SegmentedControlItem } from "@astryxdesign/core/SegmentedControl";
import { Skeleton } from "@astryxdesign/core/Skeleton";
import { HStack, StackItem, VStack } from "@astryxdesign/core/Stack";
import { Step, Stepper } from "@astryxdesign/core/Stepper";
import { Heading, Text } from "@astryxdesign/core/Text";
import { TextInput } from "@astryxdesign/core/TextInput";
import { toSearchResponse, toSegments } from "../../ipc/adapters";
import type { SearchResponse, Transcript } from "../../ipc/bindings";
import { inTauri, invokeCommand } from "../../ipc/client";
import { MeteredPrompt } from "./Components";
import { useLibrary } from "../library";
import { setupStarted } from "../shell/components-model";
import { useComponents } from "../shell/components-store";
import { formatBytes } from "../shell/format";
import {
  defaultChoice,
  hardwareCard,
  setupPlans,
  toHardwareProbe,
  type HardwareProbe,
  type SetupChoice,
} from "../shell/hardware";
import { MuteScrollMark } from "../shell/icons";
import { PaperSheet, StageScreen } from "../shell/stage";
import { fill, useShellStrings, type ShellStrings } from "../shell/strings";
import { suggestedSearches } from "../shell/suggest";
import { saveLanguage, useUiLanguage, type UiLanguage } from "../theme";

/** Where onboarding hands over: Search, Home, or the Reader at a found line. */
export type OnboardingExit = "search" | "home" | "reader";

/** How many recent transcripts feed the suggested searches, and how much of each. */
const SUGGEST_TRANSCRIPTS = 6;
const SUGGEST_SEGMENTS = 400;
const FIRST_RESULTS = 5;

/** Text of the most recent transcripts, for the suggested searches. */
async function recentTexts(transcripts: Transcript[]): Promise<string[]> {
  const recent = transcripts.slice(-SUGGEST_TRANSCRIPTS);
  const texts = await Promise.all(
    recent.map(async (item) => {
      try {
        const raw = await invokeCommand<unknown>("transcript_read", { id: item.id, to_idx: SUGGEST_SEGMENTS });
        return toSegments(raw)
          .map((segment) => segment.text)
          .join("\n");
      } catch {
        return "";
      }
    }),
  );
  return texts.filter(Boolean);
}

/** "Open at 00:04", or "Show line" for an untimed passage (3.13). */
export function openLabel(timestamp: string, startMs: number | null | undefined, s: ShellStrings): string {
  const timed = startMs != null || /^\d/.test(timestamp);
  return timed ? fill(s.obAskOpenAt, { time: timestamp }) : s.obAskShowLine;
}

type AskStepProps = {
  onOpen: (transcriptId: string, timestamp: string) => void;
};

/**
 * "Ask your library": a focused search box, three suggested searches from the
 * library's own words, and the first timestamped passages (1.3 step 6).
 */
function AskStep({ onOpen }: AskStepProps) {
  const s = useShellStrings();
  const { transcripts, hasTranscripts, titleOf } = useLibrary();
  const [query, setQuery] = useState("");
  const [suggestions, setSuggestions] = useState<string[]>([]);
  const [response, setResponse] = useState<SearchResponse | null>(null);
  const [failed, setFailed] = useState(false);
  const ticket = useRef(0);
  const transcriptKey = transcripts.map((item) => item.id).join("|");

  useEffect(() => {
    if (!hasTranscripts) {
      setSuggestions([]);
      return;
    }
    let cancelled = false;
    void recentTexts(transcripts).then((texts) => {
      if (!cancelled) {
        setSuggestions(suggestedSearches(texts, 3));
      }
    });
    return () => {
      cancelled = true;
    };
    // The list identity changes on every refresh; the ids decide.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [transcriptKey, hasTranscripts]);

  useEffect(() => {
    const current = ++ticket.current;
    const text = query.trim();
    if (!text) {
      setResponse(null);
      setFailed(false);
      return;
    }
    const timer = window.setTimeout(() => {
      void invokeCommand<unknown>("search_query", { query: text, limit: FIRST_RESULTS, rerank: false })
        .then((raw) => {
          if (current === ticket.current) {
            setResponse(toSearchResponse(raw));
            setFailed(false);
          }
        })
        .catch(() => {
          if (current === ticket.current) {
            setFailed(true);
          }
        });
    }, 150);
    return () => window.clearTimeout(timer);
  }, [query]);

  if (!hasTranscripts) {
    return (
      <VStack gap={3}>
        <Heading level={2}>{s.obAskTitle}</Heading>
        <Text as="p">{s.obAskEmpty}</Text>
      </VStack>
    );
  }

  const results = response?.results.slice(0, FIRST_RESULTS) ?? [];

  return (
    <VStack gap={4}>
      <VStack gap={2}>
        <Heading level={2}>{s.obAskTitle}</Heading>
        <Text as="p">{s.obAskReady}</Text>
      </VStack>
      <TextInput
        label={s.obAskSearchLabel}
        type="search"
        value={query}
        placeholder={s.obAskSearchPlaceholder}
        startIcon="search"
        width="100%"
        hasAutoFocus
        onChange={setQuery}
      />
      {suggestions.length > 0 ? (
        <HStack gap={2} wrap="wrap" vAlign="center">
          <Text type="supporting" color="secondary">
            {s.obAskSuggested}
          </Text>
          {suggestions.map((word) => (
            <Button
              key={word}
              label={word}
              variant="secondary"
              size="sm"
              aria-label={fill(s.obAskSuggestion, { word })}
              aria-pressed={query.trim() === word}
              onClick={() => setQuery(word)}
            />
          ))}
        </HStack>
      ) : null}
      {failed ? <Banner status="error" title={s.obAskFailed} /> : null}
      {response && results.length === 0 ? (
        <Text as="p" color="secondary" aria-live="polite">
          {s.obAskNothing}
        </Text>
      ) : null}
      {results.length > 0 ? (
        <List header={s.obAskResults} hasDividers>
          {results.map((hit) => {
            const title = hit.title ?? titleOf(hit.transcript_id);
            const stamp = hit.timestamp;
            return (
              <ListItem
                key={hit.id}
                label={<Text>{hit.text}</Text>}
                description={stamp ? `${title} · ${stamp}` : title}
                endContent={
                  <Button
                    label={openLabel(stamp, hit.start_ms, s)}
                    variant="secondary"
                    onClick={() => onOpen(hit.transcript_id, stamp)}
                  />
                }
              />
            );
          })}
        </List>
      ) : null}
    </VStack>
  );
}

type OnboardingProps = {
  onDone: (exit: OnboardingExit) => void;
};

const STEP_KEY = "ms_desktop_onboarding_step";
const CHOICE_KEY = "ms_desktop_setup_choice";
const LAST_STEP = 2;
const ACCEPT = ".txt,.md,.srt,.vtt,.json,.docx";

function readStep(): number {
  try {
    const value = Number(window.localStorage.getItem(STEP_KEY));
    return Number.isInteger(value) && value >= 0 && value <= LAST_STEP ? value : 0;
  } catch {
    return 0;
  }
}

function writeStep(step: number) {
  try {
    window.localStorage.setItem(STEP_KEY, String(step));
  } catch {
    // The preview keeps the in-memory step.
  }
}

function readChoice(): SetupChoice | null {
  try {
    const value = window.localStorage.getItem(CHOICE_KEY);
    return value === "recommended" || value === "smaller" || value === "search" ? value : null;
  } catch {
    return null;
  }
}

function writeChoice(choice: SetupChoice) {
  try {
    window.localStorage.setItem(CHOICE_KEY, choice);
  } catch {
    // The preview keeps the in-memory choice.
  }
}

/** The step stored on this PC's WebView profile, or null when there is none. */
export function storedOnboardingStep(): number | null {
  try {
    const raw = window.localStorage.getItem(STEP_KEY);
    if (raw === null) {
      return null;
    }
    const value = Number(raw);
    return Number.isInteger(value) && value >= 0 && value <= LAST_STEP ? value : null;
  } catch {
    return null;
  }
}

/** Seeds the resume step from the core's settings when the WebView profile has none. */
export function restoreOnboardingStep(step: number | null) {
  if (step === null || storedOnboardingStep() !== null) {
    return;
  }
  writeStep(Math.min(Math.max(0, Math.floor(step)), LAST_STEP));
}

export function clearOnboardingProgress() {
  try {
    window.localStorage.removeItem(STEP_KEY);
  } catch {
    // Nothing stored.
  }
}

export function Onboarding({ onDone }: OnboardingProps) {
  const s = useShellStrings();
  const language = useUiLanguage();
  const { rows, summary, startMany } = useComponents();
  const { transcripts, hasTranscripts, busy, loadSample, addPaths, chooseFiles, openTranscript } = useLibrary();
  const [step, setStep] = useState(readStep);
  const [probe, setProbe] = useState<HardwareProbe | null>(null);
  const [choice, setChoice] = useState<SetupChoice | null>(readChoice);
  const [changing, setChanging] = useState(false);
  const [licenseOpen, setLicenseOpen] = useState(false);
  const [starting, setStarting] = useState(false);
  const [files, setFiles] = useState<File[]>([]);
  const [nativePicker, setNativePicker] = useState(inTauri);

  useEffect(() => {
    let cancelled = false;
    void invokeCommand<unknown>("system_probe")
      .then((raw) => {
        if (!cancelled) {
          setProbe(toHardwareProbe(raw));
        }
      })
      .catch(() => {
        if (!cancelled) {
          setProbe(toHardwareProbe(null));
        }
      });
    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    writeStep(step);
    void invokeCommand("settings_set", { onboarding_step: step }).catch(() => undefined);
  }, [step]);

  const effectiveChoice: SetupChoice = choice ?? (probe ? defaultChoice(probe) : "recommended");
  const plans = useMemo(() => setupPlans(rows), [rows]);
  const card = probe ? hardwareCard(probe, rows, effectiveChoice, s, language) : null;
  const started = setupStarted(rows);

  function chooseLanguage(value: string) {
    if (value === "en" || value === "el") {
      saveLanguage(value as UiLanguage);
      void invokeCommand("settings_set", { language: value }).catch(() => undefined);
    }
  }

  async function start() {
    setStarting(true);
    writeChoice(effectiveChoice);
    try {
      await startMany(plans[effectiveChoice].ids);
    } finally {
      setStarting(false);
      setStep(1);
    }
  }

  /** The core's own file dialog (`import_choose`); the file input only when none is available. */
  async function chooseNative() {
    const report = await chooseFiles(s.obChoose, s.obChooseLabel);
    if (report === null) {
      setNativePicker(false);
    }
  }

  function openFound(transcriptId: string, timestamp: string) {
    openTranscript(transcriptId, timestamp);
    onDone("reader");
  }

  async function chooseFromInput(next: File | File[] | null) {
    const list = Array.isArray(next) ? next : next ? [next] : [];
    setFiles(list);
    if (list.length > 0) {
      await addPaths(
        list.map((file) => file.name),
        "files",
      );
    }
  }

  const stepLabels = [s.obStepWelcome, s.obStepAdd, s.obStepAsk];

  const sizeOf = (bytes: number) => formatBytes(bytes, language);

  return (
    <StageScreen>
      <VStack gap={5}>
        <HStack gap={3} vAlign="center" wrap="wrap">
          <MuteScrollMark size={44} />
          <StackItem size="fill">
            <VStack gap={1}>
              <Heading level={1}>{s.product}</Heading>
              <Text color="secondary">{s.promise}</Text>
            </VStack>
          </StackItem>
          <SegmentedControl label={s.obLanguage} value={language} onChange={chooseLanguage}>
            <SegmentedControlItem value="en" label="English" />
            <SegmentedControlItem value="el" label="Ελληνικά" />
          </SegmentedControl>
        </HStack>

        <PaperSheet>
          <VStack gap={5}>
            <Stepper
              activeStep={step}
              orientation="horizontal"
              label={s.obProgressLabel}
              onStepClick={(index) => {
                if (index < step) {
                  setStep(index);
                }
              }}
            >
              {stepLabels.map((label, index) => (
                <Step key={label} step={index} label={label} />
              ))}
            </Stepper>

            {step === 0 ? (
              <VStack gap={5}>
                <VStack gap={2}>
                  <Heading level={2}>{s.obWelcomeTitle}</Heading>
                  <Text as="p">{s.privacy}</Text>
                </VStack>
                <Card variant="muted" padding={5}>
                  {card ? (
                    <VStack gap={2}>
                      <Text weight="semibold">{card.pcLine}</Text>
                      {card.setupLine ? <Text>{card.setupLine}</Text> : null}
                      <Text>{card.readinessLine}</Text>
                      {card.deviceLine ? <Text color="secondary">{card.deviceLine}</Text> : null}
                      {card.freeLine ? (
                        <Text type="supporting" color="secondary">
                          {card.freeLine}
                        </Text>
                      ) : null}
                      <HStack gap={4} wrap="wrap">
                        <Link isStandalone onClick={() => setChanging((open) => !open)}>
                          {s.obChange}
                        </Link>
                        {plans.smaller.bytes > 0 && plans.smaller.bytes < plans.recommended.bytes ? (
                          <Link
                            isStandalone
                            onClick={() => {
                              setChoice("smaller");
                              setChanging(true);
                            }}
                          >
                            {fill(s.obSetupSmaller, { size: sizeOf(plans.smaller.bytes) })}
                          </Link>
                        ) : null}
                        {plans.search.bytes > 0 && plans.search.bytes < plans.smaller.bytes ? (
                          <Link
                            isStandalone
                            onClick={() => {
                              setChoice("search");
                              setChanging(true);
                            }}
                          >
                            {fill(s.obSetupSearch, { size: sizeOf(plans.search.bytes) })}
                          </Link>
                        ) : null}
                      </HStack>
                    </VStack>
                  ) : (
                    <VStack gap={2}>
                      <Text color="secondary">{s.obPcChecking}</Text>
                      <Skeleton width="80%" height={16} />
                      <Skeleton width="60%" height={16} />
                    </VStack>
                  )}
                </Card>
                {changing ? (
                  <RadioList
                    label={s.obSetupLabel}
                    value={effectiveChoice}
                    onChange={(value) => {
                      if (value === "recommended" || value === "smaller" || value === "search") {
                        setChoice(value);
                      }
                    }}
                  >
                    <RadioListItem
                      value="recommended"
                      label={fill(s.obSetupRecommended, { size: sizeOf(plans.recommended.bytes) })}
                      description={s.obSetupRecommendedBody}
                    />
                    {plans.smaller.bytes < plans.recommended.bytes ? (
                      <RadioListItem
                        value="smaller"
                        label={fill(s.obSetupSmaller, { size: sizeOf(plans.smaller.bytes) })}
                        description={s.obSetupSmallerBody}
                      />
                    ) : null}
                    <RadioListItem
                      value="search"
                      label={fill(s.obSetupSearch, { size: sizeOf(plans.search.bytes) })}
                      description={s.obSetupSearchBody}
                    />
                  </RadioList>
                ) : null}
                {card?.notEnoughSpace ? (
                  <Banner status="warning" title={card.notEnoughSpace} />
                ) : null}
                <VStack gap={2}>
                  <Text color="secondary">{s.obStartBody}</Text>
                  <HStack gap={2} wrap="wrap" vAlign="center">
                    <Text type="supporting" color="secondary">
                      {s.obLicense}
                    </Text>
                    <Link isStandalone onClick={() => setLicenseOpen(true)}>
                      {s.obLicenseLink}
                    </Link>
                  </HStack>
                </VStack>
              </VStack>
            ) : null}

            {step === 1 ? (
              <VStack gap={4}>
                <VStack gap={2}>
                  <Heading level={2}>{s.obAddTitle}</Heading>
                  <Text as="p">{s.obAddBody}</Text>
                </VStack>
                {nativePicker ? (
                  <HStack gap={3} wrap="wrap">
                    <Button
                      label={s.obChoose}
                      variant="primary"
                      size="lg"
                      isLoading={busy}
                      onClick={() => {
                        void chooseNative();
                      }}
                    />
                    <Button
                      label={s.obSample}
                      variant="secondary"
                      size="lg"
                      onClick={() => {
                        void loadSample();
                      }}
                    />
                  </HStack>
                ) : (
                  <VStack gap={3}>
                    <FileInput
                      label={s.obChoose}
                      mode="dropzone"
                      isMultiple
                      accept={ACCEPT}
                      value={files}
                      placeholder={s.obChoose}
                      onChange={(next) => {
                        void chooseFromInput(next);
                      }}
                    />
                    <HStack gap={3} wrap="wrap">
                      <Button
                        label={s.obSample}
                        variant="secondary"
                        size="lg"
                        onClick={() => {
                          void loadSample();
                        }}
                      />
                    </HStack>
                  </VStack>
                )}
                {/* Downloads run while transcripts are added: a metered connection asks first (group RT). */}
                <MeteredPrompt rows={rows} />
                {hasTranscripts ? (
                  <Banner
                    status="success"
                    title={
                      transcripts.length === 1
                        ? s.obAddedOne
                        : fill(s.obAddedMany, { n: transcripts.length })
                    }
                  />
                ) : null}
                <Text type="supporting" color="secondary">
                  {s.obRetention}
                </Text>
              </VStack>
            ) : null}

            {step === 2 ? <AskStep onOpen={openFound} /> : null}

            <HStack gap={3} wrap="wrap" vAlign="center">
              {step > 0 ? (
                <Button
                  label={s.obBack}
                  variant="secondary"
                  size="lg"
                  onClick={() => setStep((current) => Math.max(0, current - 1))}
                />
              ) : null}
              <StackItem size="fill" />
              {step === 0 ? (
                <>
                  <Button
                    label={s.obLater}
                    variant="ghost"
                    size="lg"
                    onClick={() => setStep(1)}
                  />
                  <Button
                    label={s.obStartAction}
                    variant="primary"
                    size="lg"
                    isLoading={starting}
                    onClick={() => {
                      void start();
                    }}
                  />
                </>
              ) : null}
              {step === 1 ? (
                <>
                  <Button label={s.obSkip} variant="ghost" size="lg" onClick={() => onDone("home")} />
                  <Button label={s.obNext} variant="primary" size="lg" onClick={() => setStep(2)} />
                </>
              ) : null}
              {step === 2 ? (
                <>
                  <Button
                    label={s.obHomeAction}
                    variant="secondary"
                    size="lg"
                    onClick={() => onDone("home")}
                  />
                  <Button
                    label={s.obSearchAction}
                    variant="primary"
                    size="lg"
                    onClick={() => onDone("search")}
                  />
                </>
              ) : null}
            </HStack>
          </VStack>
        </PaperSheet>

        {started && summary.total > 0 && !summary.allReady ? (
          <ProgressBar
            label={fill(s.obDownloading, {
              received: sizeOf(summary.received),
              total: sizeOf(summary.total),
            })}
            value={summary.percent}
            hasValueLabel
          />
        ) : null}
      </VStack>

      <Dialog isOpen={licenseOpen} onOpenChange={setLicenseOpen} width={560}>
        <VStack gap={4}>
          <DialogHeader title={s.obLicenseTitle} onOpenChange={setLicenseOpen} />
          <Text as="p">{s.obLicenseBody}</Text>
          <HStack hAlign="end">
            <Button label={s.close} variant="primary" onClick={() => setLicenseOpen(false)} />
          </HStack>
        </VStack>
      </Dialog>
    </StageScreen>
  );
}
