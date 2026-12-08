import type { Viewer } from "../caller.js";
import type { Job } from "./types.js";

/**
 * Account-owned jobs are visible to the person who created them, and to everyone currently in the
 * team that paid for them (the shared library). Anonymous jobs are capability-by-job_id: anyone
 * holding the id can read them (PRD 12, the job_id is a random UUID).
 */
export function canView(job: Pick<Job, "ownerUserId"> & Partial<Pick<Job, "teamOwnerId">>, viewer: Viewer): boolean {
  if (job.ownerUserId === null || job.ownerUserId === viewer.userId) return true;
  return inTeamOf(job, viewer);
}

/**
 * Who may delete a job they can see: the person who created it, and the owner of the team it belongs
 * to. A teammate can read a shared transcription but not delete it.
 */
export function canDelete(job: Pick<Job, "ownerUserId"> & Partial<Pick<Job, "teamOwnerId">>, viewer: Viewer): boolean {
  if (job.ownerUserId === null || job.ownerUserId === viewer.userId) return true;
  return inTeamOf(job, viewer) && viewer.userId === job.teamOwnerId;
}

function inTeamOf(job: Partial<Pick<Job, "teamOwnerId">>, viewer: Viewer): boolean {
  const team = job.teamOwnerId ?? null;
  return team !== null && viewer.userId !== null && (viewer.teamOwnerId ?? null) === team;
}
