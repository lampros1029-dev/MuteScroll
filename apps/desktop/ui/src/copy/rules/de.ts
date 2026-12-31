import type { LanguageRules } from "./types";

export const de: LanguageRules = {
  sameCopy: [
    "librariesStatus",
    "themeSystem",
    "chatbotName",
    "chatbotVoiceNeutral",
    "chatbotVoiceCoach",
    "chatbotLengthNormal",
    "updTitle",
  ],
  sameShell: ["statusFooter", "obStepStart", "obStartTitle", "setProxy"],
  banned: [
    /\b(beliebige|irgendein)[a-z]* (öffentliche[a-z]* )?(Link|Video|Audio|KI|Assistent|Modell|Chatbot|LLM)/i,
    /\bjede[nrsm]? (öffentliche[a-z]* )?(Link|Videolink|Video-Link|Video|KI|LLM)\b/i,
    /\b(preisgekrönt|ausgezeichnet|Auszeichnung)/i,
    /\b(anmelden|einloggen|melde dich an|melden Sie sich an)\b/i,
  ],
  prices: [/\b(Preise?n?|Rabatte?|Abo|Abos|Abonnements?|Testphase|Testversion|Probezeit|Tarife?)\b/i],
  publicLink: /öffentliche[a-z]* Video-?link/i,
};
