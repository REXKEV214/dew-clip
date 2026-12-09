import { expect, test } from "vitest";
import { toastDuration } from "./useOverlays";

test("short confirmations, errors and long messages have distinct reading times", () => {
  expect(toastDuration("已复制")).toBe(1200);
  expect(toastDuration("保存失败", 3000)).toBe(3000);
  expect(toastDuration("字".repeat(80))).toBe(5600);
  expect(toastDuration("字".repeat(200))).toBe(8000);
});
