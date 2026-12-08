import type { Caller } from "../caller.js";
import type { AppContext } from "../context.js";
import type { Job } from "../jobs/types.js";
import { offersUpload, type ToolErrorCode } from "./messages.js";
import { completedOutput, failureOutput, processingOutput } from "./output.js";
import type { ToolOutput } from "./schemas.js";

/** Maps a stored job to the tool response for its current state. `caller` is who is asking, for the length limit. */
export function jobOutput(ctx: AppContext, job: Job, quotaRemaining?: number, caller?: Caller): ToolOutput {
  const plansUrl = ctx.config.plansUrl;
  switch (job.status) {
    case "queued":
    case "running":
      return processingOutput(job.id);
    case "succeeded":
      return (
        completedOutput(job, quotaRemaining) ?? failureOutput("worker_failed", { jobId: job.id, plansUrl })
      );
    case "failed": {
      const code: ToolErrorCode = job.failure ?? "worker_failed";
      const uploadUrl = offersUpload(code) ? uploadUrlFor(ctx, job.id) : undefined;
      const limitSeconds = code === "too_long" ? lengthLimitFor(ctx, caller, job) : undefined;
      return failureOutput(code, { jobId: job.id, plansUrl, uploadUrl, ...(limitSeconds === undefined ? {} : { limitSeconds }) });
    }
    default: {
      const unreachable: never = job.status;
      throw new Error(`Unhandled job status: ${String(unreachable)}`);
    }
  }
}

/**
 * The length limit of whoever is asking, when they own the job. A job row stores only its failure
 * code, so the limit is read from the caller's plan. Unknown when someone else holds the id.
 */
export function lengthLimitFor(ctx: AppContext, caller: Caller | undefined, job: Job): number | undefined {
  if (caller === undefined) return undefined;
  const callerUserId = caller.kind === "account" ? caller.userId : null;
  return job.ownerUserId === callerUserId ? ctx.service.maxVideoSecondsFor(caller) : undefined;
}

export function uploadUrlFor(ctx: AppContext, jobId: string): string {
  return `${ctx.config.publicBaseUrl}/upload/${ctx.service.issueUploadToken(jobId)}`;
}
