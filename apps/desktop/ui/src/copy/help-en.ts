import addTranscripts from "../help/en/add-transcripts.md?raw";
import citations from "../help/en/citations.md?raw";
import connectClaude from "../help/en/connect-claude.md?raw";
import connectCodex from "../help/en/connect-codex.md?raw";
import connectCursor from "../help/en/connect-cursor.md?raw";
import connectVsCode from "../help/en/connect-vscode.md?raw";
import firstChatbot from "../help/en/first-chatbot.md?raw";
import fixProblem from "../help/en/fix-problem.md?raw";
import formats from "../help/en/formats.md?raw";
import gettingStarted from "../help/en/getting-started.md?raw";
import knowledgePacks from "../help/en/knowledge-packs.md?raw";
import movePc from "../help/en/move-pc.md?raw";
import privacy from "../help/en/privacy.md?raw";
import speed from "../help/en/speed.md?raw";
import timestamps from "../help/en/timestamps.md?raw";
import uninstall from "../help/en/uninstall.md?raw";

export type HelpArticle = {
  id: string;
  title: string;
  body: string;
  markdown: string;
};

export function article(id: string, markdown: string): HelpArticle {
  const lines = markdown
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean);
  const title = (lines[0] ?? id).replace(/^#\s*/, "");
  const body = lines[1] ?? "";
  return { id, title, body, markdown };
}

export const helpArticles: HelpArticle[] = [
  article("getting-started", gettingStarted),
  article("add-transcripts", addTranscripts),
  article("formats", formats),
  article("first-chatbot", firstChatbot),
  article("move-pc", movePc),
  article("timestamps", timestamps),
  article("citations", citations),
  article("speed", speed),
  article("connect-claude", connectClaude),
  article("connect-codex", connectCodex),
  article("connect-cursor", connectCursor),
  article("connect-vscode", connectVsCode),
  article("knowledge-packs", knowledgePacks),
  article("privacy", privacy),
  article("fix-problem", fixProblem),
  article("uninstall", uninstall),
];
