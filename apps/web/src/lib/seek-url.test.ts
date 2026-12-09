import { describe, expect, it } from "vitest";

import { seekUrl } from "./seek-url";

describe("seekUrl", () => {
  it("opens a watch link at the second, rounded down", () => {
    expect(seekUrl("https://www.youtube.com/watch?v=abc123&list=x", 47.9)).toBe("https://www.youtube.com/watch?v=abc123&t=47s");
  });

  it("turns short, shorts and live links into a watch link at the second", () => {
    expect(seekUrl("https://youtu.be/abc123?si=x", 3)).toBe("https://www.youtube.com/watch?v=abc123&t=3s");
    expect(seekUrl("https://www.youtube.com/shorts/abc123", 12)).toBe("https://www.youtube.com/watch?v=abc123&t=12s");
    expect(seekUrl("https://m.youtube.com/live/abc123", 0)).toBe("https://www.youtube.com/watch?v=abc123&t=0s");
  });

  it("uses the time fragment where the host takes one", () => {
    expect(seekUrl("https://vimeo.com/76979871", 65.2)).toBe("https://vimeo.com/76979871#t=65s");
  });

  it("returns null for hosts with no start-time form, uploads and anything unsafe", () => {
    expect(seekUrl("https://www.example.com/video/1", 10)).toBeNull();
    expect(seekUrl(null, 10)).toBeNull();
    expect(seekUrl(undefined, 10)).toBeNull();
    expect(seekUrl("javascript:alert(1)", 10)).toBeNull();
    expect(seekUrl("not a link", 10)).toBeNull();
    expect(seekUrl("https://www.youtube.com/watch", 10)).toBeNull();
    expect(seekUrl("https://www.youtube.com/watch?v=abc", Number.NaN)).toBeNull();
  });
});
