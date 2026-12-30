import type { WorkerTranscript } from "../../src/worker/transcript-schema.js";
import type { MediaWorker, WorkerRequest } from "../../src/worker/types.js";
import { partialFixture, transcriptFixture } from "./fixtures.js";

export type WorkerBehaviour = (request: WorkerRequest, call: number) => Promise<WorkerTranscript>;

/** Records every request and answers with a scripted behaviour. Never spawns Python. */
export class FakeWorker implements MediaWorker {
  readonly requests: WorkerRequest[] = [];

  constructor(private behaviour: WorkerBehaviour = async () => transcriptFixture()) {}

  setBehaviour(behaviour: WorkerBehaviour): void {
    this.behaviour = behaviour;
  }

  transcribe(request: WorkerRequest): Promise<WorkerTranscript> {
    this.requests.push(request);
    return this.behaviour(request, this.requests.length - 1);
  }
}

/** Answers like the real worker for a recording of this length: all of it, or its start up to the run's limit. */
export function recordingOf(totalSeconds: number, waitMs = 0): WorkerBehaviour {
  return async (request) => {
    if (waitMs > 0) await delay(waitMs, undefined);
    return totalSeconds > request.maxSeconds + 1
      ? { ...partialFixture(request.maxSeconds, totalSeconds), transcript_text: `first ${request.maxSeconds}` }
      : { ...transcriptFixture(totalSeconds), transcribed_seconds: null };
  };
}

export function delay<T>(ms: number, value: T): Promise<T> {
  return new Promise((resolve) => setTimeout(() => resolve(value), ms));
}
