import addTranscripts from "../help/el/add-transcripts.md?raw";
import citations from "../help/el/citations.md?raw";
import connectClaude from "../help/el/connect-claude.md?raw";
import connectClaudeDesktop from "../help/el/connect-claude-desktop.md?raw";
import connectCodex from "../help/el/connect-codex.md?raw";
import connectCursor from "../help/el/connect-cursor.md?raw";
import connectMore from "../help/el/connect-more.md?raw";
import connectVscode from "../help/el/connect-vscode.md?raw";
import firstChatbot from "../help/el/first-chatbot.md?raw";
import fixProblem from "../help/el/fix-problem.md?raw";
import formats from "../help/el/formats.md?raw";
import gettingStarted from "../help/el/getting-started.md?raw";
import knowledgePacks from "../help/el/knowledge-packs.md?raw";
import libraries from "../help/el/libraries.md?raw";
import movePc from "../help/el/move-pc.md?raw";
import privacy from "../help/el/privacy.md?raw";
import search from "../help/el/search.md?raw";
import shortcuts from "../help/el/shortcuts.md?raw";
import speed from "../help/el/speed.md?raw";
import timestamps from "../help/el/timestamps.md?raw";
import uninstall from "../help/el/uninstall.md?raw";
import { article, type HelpArticle } from "./help-en";

export const helpArticlesEl: HelpArticle[] = [
  article("getting-started", gettingStarted),
  article("add-transcripts", addTranscripts),
  article("formats", formats),
  article("libraries", libraries),
  article("search", search),
  article("first-chatbot", firstChatbot),
  article("timestamps", timestamps),
  article("citations", citations),
  article("speed", speed),
  article("connect-claude", connectClaude),
  article("connect-codex", connectCodex),
  article("connect-cursor", connectCursor),
  article("connect-claude-desktop", connectClaudeDesktop),
  article("connect-vscode", connectVscode),
  article("connect-more", connectMore),
  article("knowledge-packs", knowledgePacks),
  article("move-pc", movePc),
  article("privacy", privacy),
  article("shortcuts", shortcuts),
  article("fix-problem", fixProblem),
  article("uninstall", uninstall),
];
