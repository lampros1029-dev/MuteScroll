import type { LanguageRules } from "./types";

export const pt: LanguageRules = {
  sameCopy: ["librariesStatus", "chatbotVoiceCoach", "chatbotLengthNormal", "librariesHours", "librariesMinutes"],
  sameShell: ["statusFooter", "setProxy"],
  banned: [
    /\bqualquer (link|v[ií]deo|[aá]udio|IA|assistente|modelo|chatbot|LLM)/i,
    /\b(pr[eê]mio|premiad)/i,
    /\b(fa(ça|zer) login|entr(e|ar) na (sua )?conta|iniciar sess[aã]o)/i,
    // Brazilian words, not European ones.
    /\b(ficheiro|ecr[aã]|partilh|utilizador|aceder|telem[oó]vel)/i,
  ],
  prices: [/\b(preços?|descontos?|assinatura (mensal|anual|paga)|teste gr[aá]tis|per[ií]odo de teste|planos? pagos?)\b/i],
  publicLink: /link (público de v[ií]deo|de v[ií]deo público)/i,
};
