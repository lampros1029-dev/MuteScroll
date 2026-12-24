// @vitest-environment node
import { afterEach, describe, expect, it, vi } from "vitest";

import { GET } from "./route";

const NOT_FOUND = { digest: "NEXT_HTTP_ERROR_FALLBACK;404" };

afterEach(() => {
  vi.unstubAllEnvs();
});

describe("/desktop/latest.json", () => {
  it("is a 404 while both flags are off", () => {
    vi.stubEnv("DESKTOP_PUBLIC", "");
    vi.stubEnv("DESKTOP_BETA", "");
    expect(() => GET()).toThrow(expect.objectContaining(NOT_FOUND));
  });

  it("answers 204 for beta testers while no signed build exists", () => {
    vi.stubEnv("DESKTOP_BETA", "true");
    const response = GET();
    expect(response.status).toBe(204);
    expect(response.headers.get("Cache-Control")).toBe("public, max-age=300");
  });

  it("answers 204 on the public page too until a signed build exists", () => {
    vi.stubEnv("DESKTOP_PUBLIC", "true");
    expect(GET().status).toBe(204);
  });
});
