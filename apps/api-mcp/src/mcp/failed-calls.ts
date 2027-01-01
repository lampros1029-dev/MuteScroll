import type { McpServer } from "@modelcontextprotocol/sdk/server/mcp.js";
import { z } from "zod";

import { getTranscriptionInputShape, transcribeInputShape } from "./schemas.js";

const INPUTS = new Map<string, z.ZodType>([
  ["transcribe_video", z.object(transcribeInputShape)],
  ["get_transcription", z.object(getTranscriptionInputShape)],
]);

interface CallHandler {
  (request: unknown, extra: unknown): Promise<unknown> | unknown;
}

/**
 * Reports the reason of every tool call this server answers with a failure. It wraps the SDK's own handler,
 * because the SDK refuses some calls before a tool runs, for example a link over the length limit.
 * A reason is always one of our own words, never text from the call.
 */
export function watchFailedCalls(server: McpServer, report: (reason: string) => void): void {
  const handlers = (server.server as unknown as { _requestHandlers: Map<string, CallHandler> })._requestHandlers;
  const current = handlers.get("tools/call");
  if (current === undefined) return;
  handlers.set("tools/call", async (request, extra) => {
    try {
      const result = await current(request, extra);
      const reason = failureReason(request, result);
      if (reason !== undefined) report(reason);
      return result;
    } catch (error) {
      report("rejected");
      throw error;
    }
  });
}

function failureReason(request: unknown, result: unknown): string | undefined {
  if (!isRecord(result) || result["isError"] !== true) return undefined;
  const output = result["structuredContent"];
  const error = isRecord(output) ? output["error"] : undefined;
  if (isRecord(error) && typeof error["code"] === "string") return error["code"];
  return inputProblem(request) ?? "internal_error";
}

/** Which of our fields was wrong and how, for example `arguments_url_too_big`. */
function inputProblem(request: unknown): string | undefined {
  const params = isRecord(request) && isRecord(request["params"]) ? request["params"] : {};
  const schema = INPUTS.get(String(params["name"]));
  if (schema === undefined) return "unknown_tool";
  const issue = schema.safeParse(params["arguments"] ?? {}).error?.issues[0];
  if (issue === undefined) return undefined;
  return ["arguments", ...issue.path.slice(0, 1).map(String), issue.code].join("_");
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object";
}
