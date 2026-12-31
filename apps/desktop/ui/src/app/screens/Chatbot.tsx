import { useEffect, useRef, useState } from "react";
import { AlertDialog } from "@astryxdesign/core/AlertDialog";
import { Button } from "@astryxdesign/core/Button";
import { CheckboxList, CheckboxListItem } from "@astryxdesign/core/CheckboxList";
import { Heading } from "@astryxdesign/core/Heading";
import { Selector } from "@astryxdesign/core/Selector";
import { List, ListItem } from "@astryxdesign/core/List";
import { HStack, VStack } from "@astryxdesign/core/Stack";
import { Text } from "@astryxdesign/core/Text";
import { TextArea } from "@astryxdesign/core/TextArea";
import { TextInput } from "@astryxdesign/core/TextInput";
import { copyFor, currentLanguage, fill, useCopy, useLanguage, type Copy } from "../../copy";
import { copy as englishCopy } from "../../copy/en";
import type { ChatbotProfile } from "../../ipc/bindings";
import { toChatbot, toChatbots } from "../../ipc/adapters";
import { errorText, invokeCommand } from "../../ipc/client";
import { isLanguage, LANGUAGE_CODES, languageLabel } from "../../languages";
import { useLibrary } from "../library";

export const DEFAULT_CHATBOT_ID = "ask-my-transcripts";
export const MAX_INSTRUCTIONS = 600;
export const MAX_STARTERS = 4;
/** Above this length the instructions start to crowd out quoted lines on small models. */
export const LONG_INSTRUCTIONS = 400;

/** The default profile exactly as the core creates it (`msd-index` catalog.rs), in English. */
export const CORE_DEFAULT_NAME = "Ask my transcripts";
export const CORE_DEFAULT_DESCRIPTION = "Answers from the transcripts on this PC.";
export const CORE_DEFAULT_STARTERS = ["Where was it said?", "What did they say about pricing?"];

export const DEFAULT_CHATBOT: ChatbotProfile = {
  id: DEFAULT_CHATBOT_ID,
  name: englishCopy.chatbotDefaultName,
  description: englishCopy.chatbotDefaultDescription,
  voice: "neutral",
  instructions: "",
  language: "auto",
  length: "normal",
  strictness: "balanced",
  starters: CORE_DEFAULT_STARTERS,
  libraries: [],
};

function sameList(a: readonly string[], b: readonly string[]): boolean {
  return a.length === b.length && a.every((item, index) => item === b[index]);
}

/** Titles for starters: the newest of the person's own transcripts first, then the sample. */
export function starterTitles(transcripts: readonly { title: string; is_sample?: boolean }[]): string[] {
  const own = transcripts.filter((item) => !item.is_sample).map((item) => item.title);
  const sample = transcripts.filter((item) => item.is_sample).map((item) => item.title);
  return [...own.reverse(), ...sample];
}

/** Up to three starters from transcript titles (plan 1.3 step 7), else two plain ones. */
export function startersFor(titles: readonly string[], copy: Copy): string[] {
  const out: string[] = [];
  for (const title of titles) {
    const clean = title.replace(/\s+/g, " ").trim().slice(0, 80);
    const question = clean ? fill(copy.chatbotStarterFromTitle, { title: clean }) : "";
    if (question && !out.includes(question)) {
      out.push(question);
    }
    if (out.length === 3) {
      break;
    }
  }
  return out.length > 0 ? out : [copy.chatbotDefaultStarter1, copy.chatbotDefaultStarter2];
}

/**
 * While the person has not edited the default profile, show its name, description and starters
 * in the UI language (the core stores them in English), with starters from transcript titles.
 * Edited fields and every other profile are shown as they are.
 */
export function localizeChatbot(profile: ChatbotProfile, copy: Copy, titles: readonly string[]): ChatbotProfile {
  if (profile.id !== DEFAULT_CHATBOT_ID) {
    return profile;
  }
  const name = profile.name === CORE_DEFAULT_NAME || !profile.name.trim() ? copy.chatbotDefaultName : profile.name;
  const description =
    profile.description === CORE_DEFAULT_DESCRIPTION || !profile.description.trim()
      ? copy.chatbotDefaultDescription
      : profile.description;
  const starters =
    sameList(profile.starters ?? [], CORE_DEFAULT_STARTERS) || (profile.starters ?? []).length === 0
      ? startersFor(titles, copy)
      : profile.starters;
  return { ...profile, name, description, starters };
}

function padStarters(starters: string[]): string[] {
  const next = starters.slice(0, MAX_STARTERS);
  while (next.length < MAX_STARTERS) {
    next.push("");
  }
  return next;
}

/** The profile as the core expects it: trimmed starters, instructions capped at 600 characters. */
export function profileForSave(profile: ChatbotProfile, starters: string[]): ChatbotProfile {
  return {
    ...profile,
    name: profile.name.trim() || copyFor(currentLanguage()).chatbotNewName,
    instructions: profile.instructions.slice(0, MAX_INSTRUCTIONS),
    starters: starters
      .map((item) => item.trim())
      .filter(Boolean)
      .slice(0, MAX_STARTERS),
    libraries: profile.libraries ?? [],
  };
}

/**
 * What Save stores for the default profile: the core's own English text wherever the person left
 * the default as the editor showed it (`shown`), so those fields go on following the app language
 * and the transcripts. Every other profile is stored as it is.
 */
export function keepCoreDefaults(profile: ChatbotProfile, shown: ChatbotProfile): ChatbotProfile {
  if (profile.id !== DEFAULT_CHATBOT_ID) {
    return profile;
  }
  return {
    ...profile,
    name: profile.name === shown.name ? CORE_DEFAULT_NAME : profile.name,
    description: profile.description === shown.description ? CORE_DEFAULT_DESCRIPTION : profile.description,
    starters: sameList(profile.starters, shown.starters) ? CORE_DEFAULT_STARTERS : profile.starters,
  };
}

export function newChatbotId(existing: ChatbotProfile[]): string {
  let index = existing.length + 1;
  while (existing.some((item) => item.id === `chatbot-${index}`)) {
    index += 1;
  }
  return `chatbot-${index}`;
}

export function Chatbot() {
  const copy = useCopy();
  const uiLanguage = useLanguage();
  const { libraries: allLibraries, transcripts } = useLibrary();
  const titles = starterTitles(transcripts);
  const libraries = allLibraries.filter((item) => !item.is_default);
  const [profiles, setProfiles] = useState<ChatbotProfile[]>(() => [localizeChatbot(DEFAULT_CHATBOT, copy, titles)]);
  const [profile, setProfile] = useState<ChatbotProfile>(() => localizeChatbot(DEFAULT_CHATBOT, copy, titles));
  const [starters, setStarters] = useState<string[]>(() =>
    padStarters(localizeChatbot(DEFAULT_CHATBOT, copy, titles).starters),
  );
  const [saved, setSaved] = useState(false);
  const [failed, setFailed] = useState<string | null>(null);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const touched = useRef(false);
  /** The untouched default profile as the editor shows it: Save stores only what differs from it. */
  const shownDefault = useRef(profile);

  const voiceOptions = [
    { value: "neutral", label: copy.chatbotVoiceNeutral },
    { value: "coach", label: copy.chatbotVoiceCoach },
    { value: "teacher", label: copy.chatbotVoiceTeacher },
    { value: "researcher", label: copy.chatbotVoiceResearcher },
  ];
  const languageOptions = [
    { value: "auto", label: copy.chatbotLanguageAuto },
    ...LANGUAGE_CODES.map((code) => ({ value: code, label: languageLabel(code, uiLanguage) })),
  ];
  const lengthOptions = [
    { value: "short", label: copy.chatbotLengthShort },
    { value: "normal", label: copy.chatbotLengthNormal },
    { value: "detailed", label: copy.chatbotLengthDetailed },
  ];
  const strictOptions = [
    { value: "strict", label: copy.chatbotStrict },
    { value: "balanced", label: copy.chatbotBalanced },
  ];
  const starterLabels = [copy.chatbotStarter1, copy.chatbotStarter2, copy.chatbotStarter3, copy.chatbotStarter4];

  function applyProfile(next: ChatbotProfile) {
    setProfile(next);
    setStarters(padStarters(next.starters ?? []));
    setSaved(false);
    setFailed(null);
  }

  function localize(item: ChatbotProfile): ChatbotProfile {
    if (item.id === DEFAULT_CHATBOT_ID) {
      shownDefault.current = localizeChatbot(DEFAULT_CHATBOT, copy, titles);
    }
    return localizeChatbot(item, copy, titles);
  }

  function reload(selectId?: string) {
    return invokeCommand<unknown>("chatbot_list").then((raw) => {
      const list = toChatbots(raw, DEFAULT_CHATBOT);
      const next = (list.length > 0 ? list : [DEFAULT_CHATBOT]).map(localize);
      setProfiles(next);
      return next.find((item) => item.id === selectId) ?? next[0] ?? DEFAULT_CHATBOT;
    });
  }

  useEffect(() => {
    void reload().then((first) => {
      if (!touched.current) {
        applyProfile(first);
      }
    });
    // Load once when the editor opens.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  function update<K extends keyof ChatbotProfile>(key: K, value: ChatbotProfile[K]) {
    touched.current = true;
    setSaved(false);
    setProfile((current) => ({ ...current, [key]: value }));
  }

  function updateStarter(index: number, value: string) {
    touched.current = true;
    setSaved(false);
    setStarters((current) => {
      const next = [...current];
      next[index] = value;
      return next;
    });
  }

  const isDefault = profile.is_default ?? profile.id === DEFAULT_CHATBOT_ID;
  const scoped = profile.libraries ?? [];

  return (
    <VStack gap={5}>
      <Heading level={1}>{copy.chatbotTitle}</Heading>
      <Text as="p" color="secondary">
        {copy.chatbotBody} {copy.chatbotConnectHint}
      </Text>
      <List header={copy.chatbotList} hasDividers>
        {profiles.map((item) => (
          <ListItem
            key={item.id}
            label={item.name}
            description={item.description}
            isSelected={item.id === profile.id}
            onClick={() => applyProfile({ ...DEFAULT_CHATBOT, ...item })}
          />
        ))}
      </List>
      <HStack gap={3} wrap="wrap">
        <Button
          label={copy.chatbotNew}
          variant="secondary"
          size="lg"
          onClick={() => {
            touched.current = true;
            const created: ChatbotProfile = {
              ...DEFAULT_CHATBOT,
              id: newChatbotId(profiles),
              name: copy.chatbotNewName,
              description: copy.chatbotDefaultDescription,
              starters: [],
            };
            setProfiles((current) => [...current, created]);
            applyProfile(created);
          }}
        />
        <Button
          label={isDefault ? copy.chatbotReset : copy.chatbotDelete}
          variant="secondary"
          size="lg"
          onClick={() => setConfirmDelete(true)}
        />
      </HStack>
      <TextInput label={copy.chatbotName} value={profile.name} width="100%" onChange={(value) => update("name", value)} />
      <TextInput
        label={copy.chatbotDescription}
        value={profile.description}
        width="100%"
        onChange={(value) => update("description", value)}
      />
      {libraries.length > 0 ? (
        <CheckboxList
          label={copy.chatbotLibraries}
          description={scoped.length === 0 ? copy.chatbotLibrariesAll : undefined}
          value={scoped}
          onChange={(values) => update("libraries", values)}
        >
          {libraries.map((library) => (
            <CheckboxListItem key={library.id} value={library.id} label={library.name} />
          ))}
        </CheckboxList>
      ) : null}
      <Selector
        label={copy.chatbotVoice}
        options={voiceOptions}
        value={profile.voice}
        width="100%"
        onChange={(value) => {
          if (value === "neutral" || value === "coach" || value === "teacher" || value === "researcher") {
            update("voice", value);
          }
        }}
      />
      <TextArea
        label={copy.chatbotInstructions}
        value={profile.instructions}
        placeholder={copy.chatbotInstructionsHint}
        maxLength={MAX_INSTRUCTIONS}
        rows={4}
        width="100%"
        onChange={(value) => update("instructions", value.slice(0, MAX_INSTRUCTIONS))}
      />
      <Text as="p" color="secondary">
        {copy.chatbotGrounding}
      </Text>
      {profile.instructions.length > LONG_INSTRUCTIONS ? (
        <Text as="p" color="secondary">
          {copy.chatbotLongInstructions}
        </Text>
      ) : null}
      <Selector
        label={copy.chatbotLanguage}
        options={languageOptions}
        value={profile.language}
        width="100%"
        onChange={(value) => {
          if (value === "auto" || isLanguage(value)) {
            update("language", value);
          }
        }}
      />
      <Selector
        label={copy.chatbotLength}
        options={lengthOptions}
        value={profile.length}
        width="100%"
        onChange={(value) => {
          if (value === "short" || value === "normal" || value === "detailed") {
            update("length", value);
          }
        }}
      />
      <Selector
        label={copy.chatbotStrictness}
        options={strictOptions}
        value={profile.strictness}
        width="100%"
        onChange={(value) => {
          if (value === "strict" || value === "balanced") {
            update("strictness", value);
          }
        }}
      />
      <Text as="p" color="secondary">
        {profile.strictness === "strict" ? copy.chatbotStrictHint : copy.chatbotBalancedHint}
      </Text>
      <VStack gap={3}>
        <Heading level={2}>{copy.chatbotStarters}</Heading>
        {starterLabels.map((label, index) => (
          <TextInput
            key={label}
            label={label}
            value={starters[index] ?? ""}
            width="100%"
            onChange={(value) => updateStarter(index, value)}
          />
        ))}
      </VStack>
      <Button
        label={copy.chatbotSave}
        variant="primary"
        size="lg"
        onClick={() => {
          touched.current = true;
          const nextProfile = keepCoreDefaults(profileForSave(profile, starters), shownDefault.current);
          void invokeCommand<unknown>("chatbot_save", { ...nextProfile, profile: nextProfile })
            .then((raw) => {
              const savedProfile = localize(toChatbot(raw, nextProfile) ?? nextProfile);
              applyProfile({ ...nextProfile, ...savedProfile });
              setProfiles((current) => {
                const exists = current.some((item) => item.id === savedProfile.id);
                return exists
                  ? current.map((item) => (item.id === savedProfile.id ? savedProfile : item))
                  : [...current, savedProfile];
              });
              setSaved(true);
            })
            .catch((error) => setFailed(errorText(error) || copy.chatbotSaveFailed));
        }}
      />
      {saved ? <Text as="p">{copy.chatbotSaved}</Text> : null}
      {saved && profile.warning ? <Text as="p">{profile.warning}</Text> : null}
      {failed ? <Text as="p">{failed}</Text> : null}
      <AlertDialog
        isOpen={confirmDelete}
        onOpenChange={setConfirmDelete}
        title={isDefault ? copy.chatbotResetTitle : fill(copy.chatbotDeleteTitle, { name: profile.name })}
        description={isDefault ? copy.chatbotResetBody : copy.chatbotDeleteBody}
        actionLabel={isDefault ? copy.chatbotReset : copy.chatbotDelete}
        actionVariant={isDefault ? "primary" : "destructive"}
        cancelLabel={copy.connectCancel}
        onAction={() => {
          void invokeCommand<unknown>("chatbot_delete", { id: profile.id })
            .then(() => reload(isDefault ? DEFAULT_CHATBOT_ID : undefined))
            .then((next) => {
              touched.current = false;
              applyProfile(next);
              setConfirmDelete(false);
            });
        }}
      />
    </VStack>
  );
}
