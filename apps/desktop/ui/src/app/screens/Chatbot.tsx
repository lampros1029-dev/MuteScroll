import { useEffect, useRef, useState } from "react";
import { Button } from "@astryxdesign/core/Button";
import { Heading } from "@astryxdesign/core/Heading";
import { Selector } from "@astryxdesign/core/Selector";
import { List, ListItem } from "@astryxdesign/core/List";
import { HStack, VStack } from "@astryxdesign/core/Stack";
import { Text } from "@astryxdesign/core/Text";
import { TextArea } from "@astryxdesign/core/TextArea";
import { TextInput } from "@astryxdesign/core/TextInput";
import { copy } from "../../copy/en";
import type { ChatbotProfile } from "../../ipc/bindings";
import { invokeCommand } from "../../ipc/client";

const VOICE_OPTIONS = [
  { value: "neutral", label: copy.chatbotVoiceNeutral },
  { value: "coach", label: copy.chatbotVoiceCoach },
  { value: "teacher", label: copy.chatbotVoiceTeacher },
  { value: "researcher", label: copy.chatbotVoiceResearcher },
];

const LANGUAGE_OPTIONS = [
  { value: "auto", label: copy.chatbotLanguageAuto },
  { value: "en", label: copy.onboardingEnglish },
  { value: "el", label: copy.onboardingGreek },
];

const LENGTH_OPTIONS = [
  { value: "short", label: copy.chatbotLengthShort },
  { value: "normal", label: copy.chatbotLengthNormal },
  { value: "detailed", label: copy.chatbotLengthDetailed },
];

const STRICT_OPTIONS = [
  { value: "strict", label: copy.chatbotStrict },
  { value: "balanced", label: copy.chatbotBalanced },
];

const STARTER_LABELS = [
  copy.chatbotStarter1,
  copy.chatbotStarter2,
  copy.chatbotStarter3,
  copy.chatbotStarter4,
] as const;

export const DEFAULT_CHATBOT: ChatbotProfile = {
  id: "ask-my-transcripts",
  name: copy.chatbotDefaultName,
  description: copy.chatbotDefaultDescription,
  voice: "neutral",
  instructions: "",
  language: "auto",
  length: "normal",
  strictness: "balanced",
  starters: ["Where was it said?", "What did they say about pricing?"],
};

function padStarters(starters: string[]): string[] {
  const next = starters.slice(0, 4);
  while (next.length < 4) {
    next.push("");
  }
  return next;
}

export function Chatbot() {
  const [profiles, setProfiles] = useState<ChatbotProfile[]>([DEFAULT_CHATBOT]);
  const [profile, setProfile] = useState<ChatbotProfile>(DEFAULT_CHATBOT);
  const [starters, setStarters] = useState<string[]>(padStarters(DEFAULT_CHATBOT.starters));
  const [saved, setSaved] = useState(false);
  const touched = useRef(false);

  function applyProfile(next: ChatbotProfile) {
    setProfile(next);
    setStarters(padStarters(next.starters ?? []));
    setSaved(false);
  }

  useEffect(() => {
    void invokeCommand<ChatbotProfile[]>("chatbot_list").then((items) => {
      const list = items.length > 0 ? items.map((item) => ({ ...DEFAULT_CHATBOT, ...item })) : [DEFAULT_CHATBOT];
      setProfiles(list);
      if (!touched.current) {
        applyProfile(list[0] ?? DEFAULT_CHATBOT);
      }
    });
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
            const created: ChatbotProfile = {
              ...DEFAULT_CHATBOT,
              id: `chatbot-${profiles.length + 1}`,
              name: copy.chatbotNewName,
              description: copy.chatbotDefaultDescription,
            };
            setProfiles((current) => [...current, created]);
            applyProfile(created);
          }}
        />
        <Button
          label={copy.chatbotReset}
          variant="secondary"
          size="lg"
          onClick={() => {
            void invokeCommand<ChatbotProfile>("chatbot_delete", { id: profile.id }).then(() => {
              void invokeCommand<ChatbotProfile[]>("chatbot_list").then((items) => {
                const list =
                  items.length > 0
                    ? items.map((item) => ({ ...DEFAULT_CHATBOT, ...item }))
                    : [DEFAULT_CHATBOT];
                setProfiles(list);
                applyProfile(list[0] ?? DEFAULT_CHATBOT);
              });
            });
          }}
        />
      </HStack>
      <TextInput
        label={copy.chatbotName}
        value={profile.name}
        width="100%"
        onChange={(value) => update("name", value)}
      />
      <TextInput
        label={copy.chatbotDescription}
        value={profile.description}
        width="100%"
        onChange={(value) => update("description", value)}
      />
      <Selector
        label={copy.chatbotVoice}
        options={VOICE_OPTIONS}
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
        maxLength={600}
        rows={4}
        width="100%"
        onChange={(value) => update("instructions", value.slice(0, 600))}
      />
      <Text as="p" color="secondary">
        {profile.instructions.length}/600
      </Text>
      {profile.instructions.length > 400 ? (
        <Text as="p" color="secondary">
          {copy.chatbotLongInstructions}
        </Text>
      ) : null}
      <Selector
        label={copy.chatbotLanguage}
        options={LANGUAGE_OPTIONS}
        value={profile.language}
        width="100%"
        onChange={(value) => {
          if (value === "auto" || value === "en" || value === "el") {
            update("language", value);
          }
        }}
      />
      <Selector
        label={copy.chatbotLength}
        options={LENGTH_OPTIONS}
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
        options={STRICT_OPTIONS}
        value={profile.strictness}
        width="100%"
        onChange={(value) => {
          if (value === "strict" || value === "balanced") {
            update("strictness", value);
          }
        }}
      />
      {STARTER_LABELS.map((label, index) => (
        <TextInput
          key={label}
          label={label}
          value={starters[index] ?? ""}
          width="100%"
          onChange={(value) => updateStarter(index, value)}
        />
      ))}
      <Button
        label={copy.chatbotSave}
        variant="primary"
        size="lg"
        onClick={() => {
          touched.current = true;
          const nextProfile = {
            ...profile,
            starters: starters
              .map((item) => item.trim())
              .filter(Boolean)
              .slice(0, 4),
          };
          void invokeCommand<ChatbotProfile>("chatbot_save", nextProfile).then((next) => {
            const savedProfile = { ...DEFAULT_CHATBOT, ...next };
            setProfile(savedProfile);
            setStarters(padStarters(savedProfile.starters ?? []));
            setProfiles((current) => {
              const others = current.filter((item) => item.id !== savedProfile.id);
              return [savedProfile, ...others];
            });
            setSaved(true);
          });
        }}
      />
      {saved ? <Text as="p">{copy.chatbotSaved}</Text> : null}
    </VStack>
  );
}
