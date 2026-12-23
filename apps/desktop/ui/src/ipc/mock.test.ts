import { describe, expect, it } from "vitest";
import { COMMANDS } from "./bindings";
import { mockInvoke, mockedCommands } from "./mock";

describe("mocked IPC", () => {
  it("covers every frozen command", async () => {
    expect(mockedCommands()).toEqual(COMMANDS);
    for (const command of COMMANDS) {
      await expect(mockInvoke(command)).resolves.toBeDefined();
    }
  });

  it("returns cited mock answers and D34 summaries", async () => {
    const asked = await mockInvoke<Array<{ kind: string; text: string | null }>>("chat_ask", {
      question: "Where was it said?",
    });
    expect(asked.some((event) => event.kind === "citation")).toBe(true);
    const summary = await mockInvoke<Array<{ kind: string; text: string | null }>>("chat_ask", {
      question: "Please summarize this transcript",
    });
    const answer = summary.find((event) => event.kind === "answer")?.text ?? "";
    expect(answer).toContain("sample interview");
  });

  it("saves the chat profile on this PC", async () => {
    const saved = await mockInvoke<{ name: string; starters: string[] }>("chatbot_save", {
      name: "Ask my transcripts",
      starters: ["Where was it said?"],
    });
    expect(saved.name).toBe("Ask my transcripts");
    const listed = await mockInvoke<Array<{ starters: string[] }>>("chatbot_list");
    expect(listed[0]?.starters).toEqual(["Where was it said?"]);
    const created = await mockInvoke<{ id: string; name: string }>("chatbot_save", {
      id: "chatbot-2",
      name: "New chat profile",
    });
    expect(created.name).toBe("New chat profile");
    const profiles = await mockInvoke<Array<{ id: string }>>("chatbot_list");
    expect(profiles.some((item) => item.id === "chatbot-2")).toBe(true);
  });

  it("advances component download progress on this PC", async () => {
    const started = await mockInvoke<{ status: string }>("components_start", { id: "answers" });
    expect(started.status).toBe("downloading");
    const listed = await mockInvoke<Array<{ id: string; status: string; progress?: number | null }>>(
      "components_list",
    );
    const answers = listed.find((item) => item.id === "answers");
    expect(answers?.progress ?? 0).toBeGreaterThan(0);
  });

  it("keeps recent questions on this PC", async () => {
    await mockInvoke("chat_ask", { question: "Where was it said?" });
    const listed = await mockInvoke<Array<{ question: string }>>("chat_list");
    expect(listed.some((turn) => turn.question === "Where was it said?")).toBe(true);
    if (typeof window !== "undefined") {
      const stored = window.localStorage.getItem("ms_desktop_chats") ?? "";
      expect(stored).toContain("Where was it said?");
    }
  });
});
