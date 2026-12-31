/**
 * Copy for /desktop. Value equation in page order (plan 8.1): the outcome (find the moment, get
 * an answer that proves it), the proof (quoted lines and the second), the time (search right
 * away, answers after one download), the effort (no account, no setup, no graphics card).
 * No prices, no scarcity, no testimonials, no award claims, no video-platform names.
 */
import { CONTACT_EMAIL } from "../../lib/site";
import {
  componentsTotalBytes,
  DESKTOP_COMPONENTS,
  DESKTOP_IMPORT_FORMATS_LABEL,
  formatBytes,
} from "../../lib/desktop-release";

const TOTAL = formatBytes(componentsTotalBytes());
const embed = DESKTOP_COMPONENTS.find((component) => component.id === "embed");
const EMBED_SIZE = embed === undefined ? TOTAL : formatBytes(embed.sizeBytes);

export const HERO = {
  slate: "MuteScroll Desktop · Free for Windows",
  lines: ["Ask your transcripts.", "Get the exact line, on your PC."],
  lede:
    "For people who make transcripts with MuteScroll. Keep them in a private library on this PC, search them by meaning or by the exact words, in six languages, and ask questions. Every answer quotes the lines it used and, when the transcript has timestamps, the second they were said.",
  effort: "No account. No setup. No graphics card needed.",
} as const;

export const HERO_LABEL = HERO.lines.join(" ");

export const METADATA_DESCRIPTION =
  "MuteScroll Desktop keeps your MuteScroll transcripts in a private library on your Windows PC. Search them by meaning or by the exact words, and ask questions with answers that quote the line and the second.";

export interface StackItem {
  readonly title: string;
  readonly body: string;
}

export const STACK: readonly StackItem[] = [
  {
    title: "A private library on your PC",
    body: "Your MuteScroll transcripts in one place, searchable by meaning and by the exact words, in English, Greek, Spanish, German, French and Portuguese.",
  },
  {
    title: "Answers that show their proof",
    body: "Ask a question. The answer quotes the lines it used, with the second they were said when the transcript has timestamps. When your transcripts do not cover the question, the app says so instead of guessing.",
  },
  {
    title: "Summaries of a whole transcript",
    body: "The answer model on your PC writes the summary, and the app labels it as an AI summary.",
  },
  {
    title: "One connection for your assistant",
    body: "Connect Claude, Claude Code, Cursor, Codex or VS Code from the app. The assistant searches only the libraries you share with it, and it reaches the chatbots you build in the app through the same connection.",
  },
  {
    title: "Knowledge packs",
    body: "Export a library as files for a ChatGPT or Claude project, with the timestamps kept.",
  },
  {
    title: "Works offline after setup",
    body: "After the one-time download, search and answers run without an internet connection.",
  },
];

export const STEPS: readonly StackItem[] = [
  {
    title: "Download and open",
    body: `Install MuteScroll Desktop. It checks this PC and downloads what it needs, about ${TOTAL} in all, from GitHub and Hugging Face.`,
  },
  {
    title: "Add your transcripts",
    body: `Drop in the files you exported from MuteScroll: ${DESKTOP_IMPORT_FORMATS_LABEL}. Exact-word search works as soon as they are in. Meaning search follows its ${EMBED_SIZE} download.`,
  },
  {
    title: "Ask",
    body: "Ask in one of the six languages. Each answer cites the transcript and the second. Select a citation to read the passage around it.",
  },
];

export const PRIVACY_BOX = {
  title: "Stays on your PC",
  lines: [
    "Stays on your PC unless you connect an assistant; it receives the excerpts it asks for.",
    "No account and no telemetry. The update check sends only the app version. Diagnostics stay on your PC.",
  ],
} as const;

export type AssistantId = "claude" | "claude-code" | "cursor" | "codex" | "vscode" | "chatgpt";

export interface AssistantGuide {
  readonly id: AssistantId;
  readonly label: string;
  readonly steps: readonly string[];
  /** What the app changes in that assistant, shown before the change is made. */
  readonly changes: string;
  readonly undo: string;
}

export const FIRST_PROMPT = "Search my MuteScroll library for what was said about the budget. Quote the lines with their timestamps.";

const OPEN_CONNECT = "Open MuteScroll Desktop and select Connect.";
const UNDO = (label: string) => `Connect → ${label} → Disconnect removes only that entry. The uninstaller removes it too.`;

export const ASSISTANT_GUIDES: readonly AssistantGuide[] = [
  {
    id: "claude",
    label: "Claude",
    steps: [
      OPEN_CONNECT,
      "Choose Claude and select Show what will change.",
      "Select Connect. Claude asks you to confirm the MuteScroll Desktop extension.",
      "Start a new chat in Claude and paste the first prompt below.",
    ],
    changes: "Adds the MuteScroll Desktop extension to the Claude desktop app. Nothing else in Claude changes.",
    undo: UNDO("Claude"),
  },
  {
    id: "claude-code",
    label: "Claude Code",
    steps: [
      OPEN_CONNECT,
      "Choose Claude Code and select Show what will change.",
      "Select Connect. Start a new Claude Code session.",
      "Paste the first prompt below.",
    ],
    changes: "Adds one server for your Windows user, named mutescroll-library.",
    undo: UNDO("Claude Code"),
  },
  {
    id: "cursor",
    label: "Cursor",
    steps: [
      OPEN_CONNECT,
      "Choose Cursor and select Show what will change.",
      "Select Connect. Cursor opens and asks you to confirm.",
      "Open a chat in Cursor and paste the first prompt below.",
    ],
    changes: "Adds one entry, mutescroll-library, to Cursor's MCP settings. Your other entries stay as they are.",
    undo: UNDO("Cursor"),
  },
  {
    id: "codex",
    label: "Codex",
    steps: [
      OPEN_CONNECT,
      "Choose Codex and select Show what will change.",
      "Select Connect. Start a new Codex session.",
      "Paste the first prompt below.",
    ],
    changes: "Adds one mutescroll-library section to Codex's config.toml and keeps your comments and other settings.",
    undo: UNDO("Codex"),
  },
  {
    id: "vscode",
    label: "VS Code",
    steps: [
      OPEN_CONNECT,
      "Choose VS Code and select Show what will change.",
      "Select Connect. VS Code opens and asks you to confirm the MuteScroll Desktop server.",
      "Open the chat view in VS Code and paste the first prompt below.",
    ],
    changes: "Installs one MCP server in VS Code, named mutescroll-library.",
    undo: UNDO("VS Code"),
  },
  {
    id: "chatgpt",
    label: "ChatGPT",
    steps: [
      "ChatGPT runs on OpenAI's servers, so it cannot reach a library on your PC.",
      "In MuteScroll Desktop, open the library and select Export → Knowledge pack → ChatGPT project.",
      "Add the exported files to a project in ChatGPT, then ask your question in that project.",
    ],
    changes: "Nothing in ChatGPT changes. The pack is a snapshot: export it again after you add transcripts.",
    undo: "Delete the files from the ChatGPT project.",
  },
];

export interface FaqItem {
  readonly question: string;
  readonly answer: string;
}

export const FAQ: readonly FaqItem[] = [
  {
    question: "Is MuteScroll Desktop free?",
    answer: `Yes, for personal and other non-commercial use, under the PolyForm Noncommercial License 1.0.0. There is no account and nothing to buy. For use in a business, write to ${CONTACT_EMAIL}.`,
  },
  {
    question: "Does anything get uploaded?",
    answer:
      "No. Your transcripts, questions and answers stay on this PC, and the app has no telemetry. The update check sends only the app version. The first-run files come from GitHub and Hugging Face, which see your IP address like every download site. If you connect an assistant, it receives the excerpts it asks for and handles them under its own terms.",
  },
  {
    question: "Do I need a graphics card?",
    answer:
      "No. Answers run on the processor. A graphics card with Vulkan and 4–6 GB of memory makes them faster. Search does not use one.",
  },
  {
    question: "Which files can I add?",
    answer: `Transcripts exported from MuteScroll: ${DESKTOP_IMPORT_FORMATS_LABEL}. A plain text file without timestamps works too; answers from it cite the passage without a second.`,
  },
  {
    question: "Which languages does it understand?",
    answer: "English, Greek, Spanish, German, French and Portuguese: for the app itself, for search and for answers. The app answers in the language of the question. You can add transcripts in other languages too, but search and answers in them are not tested.",
  },
  {
    question: "Can an answer be wrong?",
    answer:
      "Yes. The answer model is small and can make mistakes. Every answer shows the lines it used and the second they were said, so you can check it. Numbers in an answer are compared with the quoted lines, and a mismatch is flagged.",
  },
  {
    question: "Does it summarize?",
    answer:
      "Yes. MuteScroll Desktop can summarize a whole transcript with the answer model on your PC, and labels the result as an AI summary. The MuteScroll website still returns transcripts only.",
  },
  {
    question: "Why does Windows warn me about the installer?",
    answer:
      "The app is not code-signed, so Windows shows “Unknown publisher”. New downloads are also often flagged until enough people have run them. Check the SHA-256 under Verify your download first. If it matches, choose Keep in the browser's download list and, if SmartScreen appears, More info and then Run anyway. If Smart App Control is on in Windows 11, it may block the app, and Windows has no exception for one app.",
  },
  {
    question: "Can ChatGPT or Claude on the web see my library?",
    answer:
      "No. They run on their own servers and cannot reach files on your PC. Export a knowledge pack for a project, or connect a desktop assistant: Claude, Claude Code, Cursor, Codex or VS Code.",
  },
  {
    question: "How much disk space does it use?",
    answer: `About ${TOTAL} for the first-run files, plus your libraries. You can move the models to another drive in Settings.`,
  },
  {
    question: "Does it update itself?",
    answer:
      "It checks mutescroll.xyz for a new version when it starts and once a day, downloads it in the background, and installs it when you close the app or select Install now. You can turn the check off in Settings.",
  },
  {
    question: "How do I uninstall it?",
    answer:
      "Use Installed apps in Windows Settings. The uninstaller removes MuteScroll Desktop and its assistant entries. It asks whether to delete your libraries and downloaded models too; that box starts unchecked.",
  },
];
