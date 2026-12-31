import type { LanguageRules } from "./types";

export const es: LanguageRules = {
  sameCopy: ["chatbotVoiceCoach", "chatbotLengthNormal", "librariesHours", "librariesMinutes"],
  sameShell: ["setGeneral", "setProxy"],
  banned: [
    /\bcualquier (enlace|v[ií]deo|audio|IA|asistente|modelo|chatbot|LLM)/i,
    /\b(premio|premiad|galard)/i,
    /\binicia(r)? sesi[oó]n/i,
  ],
  prices: [/\b(precios?|descuentos?|suscripci[oó]n|suscripciones|prueba gratuita|per[ií]odo de prueba|planes? de pago)\b/i],
  publicLink: /enlace (público (de|a un) v[ií]deo|de v[ií]deo público)/i,
};
