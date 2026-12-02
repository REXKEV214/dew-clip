import { expect, test } from "vitest";
import { soakSkipReason, stableImageSizes } from "./historyDiagnostics";

test("a skipped show has one reason and a measurable visible list can be evaluated", () => {
  const ready = { visibilityState: "visible" as const, queryReady: true, items: 80 };
  expect(soakSkipReason(null)).toBe("no-sample");
  expect(soakSkipReason({ ...ready, visibilityState: "hidden" })).toBe("page-hidden");
  expect(soakSkipReason({ ...ready, queryReady: false })).toBe("query-pending");
  expect(soakSkipReason({ ...ready, items: null })).toBe("list-unavailable");
  expect(soakSkipReason({ ...ready, items: 0 })).toBe("empty-list");
  expect(soakSkipReason(ready)).toBeNull();
});

test("pending images and changes in first-screen image geometry restart the stability measurement", () => {
  const stable = stableImageSizes();
  expect(["landscape", "landscape", null, "portrait", "portrait", "square", "square", "square"]
    .map(stable)).toEqual([false, false, false, false, false, false, false, true]);
});
