import type { LanguageRules } from "./types";

export const fr: LanguageRules = {
  sameCopy: [
    "searchMode",
    "componentsPause",
    "chatbotDescription",
    "chatbotVoiceCoach",
    "chatbotInstructions",
    "labScore",
    "librariesActions",
  ],
  sameShell: ["acPause", "setProxy"],
  banned: [
    /n[’']importe quel(le)?s? (lien|vid[eé]o|audio|IA|assistant|mod[eè]le|chatbot|LLM)/i,
    /\btout(e)? (lien|vid[eé]o|IA|assistant|LLM)/i,
    /\b(primé|récompens)/i,
    /\b(connectez-vous|connecte-toi|identifiez-vous|se connecter à (votre|ton) compte)/i,
  ],
  prices: [/\b(prix|tarifs?|remises?|r[eé]ductions?|abonnements?|essai gratuit|p[eé]riode d[’']essai|forfaits?)\b/i],
  publicLink: /lien (vid[eé]o public|public (de|vers une) vid[eé]o)/i,
};
