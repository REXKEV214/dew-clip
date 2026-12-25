import { expect, test } from "vitest";
import { needsPermissionRequest } from "./macAccessibility";

test.each([null, "open_settings"] as const)("request permission when the previous outcome is %s", outcome => {
  expect(needsPermissionRequest(outcome)).toBe(true);
});

test.each(["prompted", "granted", "failed"] as const)("skip another system request after %s", outcome => {
  expect(needsPermissionRequest(outcome)).toBe(false);
});
