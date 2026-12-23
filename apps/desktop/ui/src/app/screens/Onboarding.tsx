import { useState } from "react";
import { Button } from "@astryxdesign/core/Button";
import { Card } from "@astryxdesign/core/Card";
import { Heading } from "@astryxdesign/core/Heading";
import { Selector } from "@astryxdesign/core/Selector";
import { HStack, VStack } from "@astryxdesign/core/Stack";
import { Step, Stepper } from "@astryxdesign/core/Stepper";
import { Text } from "@astryxdesign/core/Text";
import { copy } from "../../copy/en";
import { applyDocumentLanguage } from "../theme";
import { useLibrary } from "../library";

const LANGUAGE_OPTIONS = [
  { value: "en", label: copy.onboardingEnglish },
  { value: "el", label: copy.onboardingGreek },
];

type OnboardingProps = {
  onDone: () => void;
};

export function Onboarding({ onDone }: OnboardingProps) {
  const { loadSample } = useLibrary();
  const [step, setStep] = useState(0);
  const [language, setLanguage] = useState("en");

  function finish() {
    window.localStorage.setItem("ms_desktop_onboarded", "1");
    window.localStorage.setItem("ms_desktop_language", language);
    applyDocumentLanguage(language === "el" ? "el" : "en");
    onDone();
  }

  return (
    <VStack gap={5}>
      <Heading level={1}>{copy.product}</Heading>
      <Text as="p">{copy.promise}</Text>
      <Card padding={5}>
        <VStack gap={5}>
          <Stepper activeStep={step}>
            <Step step={0} label={copy.onboardingWelcome} />
            <Step step={1} label={copy.onboardingPc} />
            <Step step={2} label={copy.onboardingStart} />
            <Step step={3} label={copy.navAdd} />
          </Stepper>
          {step === 0 ? (
            <VStack gap={4}>
              <Text as="p">{copy.onboardingWelcomeBody}</Text>
              <Text as="p" color="secondary">
                {copy.privacy}
              </Text>
              <Selector
                label={copy.onboardingLanguage}
                options={LANGUAGE_OPTIONS}
                value={language}
                width="100%"
                onChange={(value) => {
                  if (value === "en" || value === "el") {
                    setLanguage(value);
                  }
                }}
              />
            </VStack>
          ) : null}
          {step === 1 ? (
            <VStack gap={3}>
              <Heading level={2}>{copy.onboardingPc}</Heading>
              <Text as="p">{copy.onboardingPcBody}</Text>
              <Text as="p" color="secondary">
                {copy.statusSearch}
              </Text>
            </VStack>
          ) : null}
          {step === 2 ? (
            <VStack gap={3}>
              <Text as="p">{copy.onboardingLicense}</Text>
              <Text as="p" color="secondary">
                {copy.aboutLicense}
              </Text>
            </VStack>
          ) : null}
          {step === 3 ? (
            <VStack gap={3}>
              <Text as="p">{copy.addFootnote}</Text>
              <Button
                label={copy.addSample}
                variant="secondary"
                size="lg"
                onClick={() => {
                  void loadSample().then(finish);
                }}
              />
            </VStack>
          ) : null}
          <HStack gap={3} wrap="wrap">
            {step > 0 ? (
              <Button
                label={copy.onboardingBack}
                variant="secondary"
                size="lg"
                onClick={() => setStep((current) => current - 1)}
              />
            ) : null}
            {step < 3 ? (
              <Button
                label={step === 2 ? copy.onboardingStart : copy.onboardingNext}
                variant="primary"
                size="lg"
                onClick={() => setStep((current) => current + 1)}
              />
            ) : (
              <Button label={copy.onboardingStart} variant="primary" size="lg" onClick={finish} />
            )}
            {step > 0 ? (
              <Button label={copy.onboardingSkip} variant="secondary" size="lg" onClick={finish} />
            ) : null}
          </HStack>
        </VStack>
      </Card>
    </VStack>
  );
}
