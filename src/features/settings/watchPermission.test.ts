// @vitest-environment happy-dom
import { access, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { expect, test } from "vitest";
import { watchPermission } from "./watchPermission";
import type { MacPermission } from "../../shared/lib/macAccessibility";

test("granted and hidden settings stop checking, and focus refreshes a revoked permission", async () => {
  const dir = await mkdtemp(join(tmpdir(), "dewclip-permission-"));
  const file = join(dir, "readable");
  const show = new AbortController();
  let checks = 0;
  const values: MacPermission["scope"][] = [];
  let updated: (() => void) | undefined;
  await writeFile(file, "");
  const stop = watchPermission(show.signal, async () => {
    checks++;
    const readable = await access(file).then(() => true, () => false);
    return { page: "accessibility", scope: readable ? "all" : "none" };
  }, (value) => { values.push(value.scope); updated?.(); });
  try {
    await new Promise<void>((resolve) => { updated = resolve; });
    await new Promise((resolve) => setTimeout(resolve, 3100));
    expect(checks).toBe(1);
    await rm(file);
    const focused = new Promise<void>((resolve) => { updated = resolve; });
    window.dispatchEvent(new Event("focus"));
    await focused;
    expect(values).toEqual(["all", "none"]);
    show.abort();
    window.dispatchEvent(new Event("focus"));
    await new Promise((resolve) => setTimeout(resolve, 3100));
    expect(checks).toBe(2);
  } finally {
    stop();
    await rm(dir, { recursive: true });
  }
}, 10_000);
