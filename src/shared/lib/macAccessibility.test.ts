// @vitest-environment happy-dom
import { afterEach, expect, test, vi } from "vitest";

const request = "request_macos_permissions";
const settings = "open_macos_accessibility_settings";

async function setup(outcome: string | Error, opening?: Promise<void>) {
  vi.resetModules();
  const commands: string[] = [];
  vi.stubGlobal("__TAURI_INTERNALS__", {
    invoke: async (command: string) => {
      commands.push(command);
      if (command === settings) return opening;
      if (command !== request) throw new Error(`Unexpected command: ${command}`);
      if (outcome instanceof Error) throw outcome;
      return outcome;
    },
  });
  const { requestMacAccessibility } = await import("./macAccessibility");
  return { requestMacAccessibility, commands };
}

afterEach(() => {
  vi.unstubAllGlobals();
});

test("each authorization refreshes Recently Requested before opening settings on macOS 27.3", async () => {
  const { requestMacAccessibility, commands } = await setup("open_settings");
  await requestMacAccessibility();
  expect(commands).toEqual([request, settings]);
  await requestMacAccessibility();
  expect(commands).toEqual([request, settings, request, settings]);
});

test.each(["prompted", "granted", "failed"])("older systems request once after %s", async outcome => {
  const { requestMacAccessibility, commands } = await setup(outcome);
  const first = outcome === "failed" ? [request, settings] : [request];
  await requestMacAccessibility();
  expect(commands).toEqual(first);
  await requestMacAccessibility();
  expect(commands).toEqual([...first, settings]);
});

test("clicks are ignored while awaiting the response or opening settings", async () => {
  let opened!: () => void;
  const opening = new Promise<void>(resolve => { opened = resolve; });
  const { requestMacAccessibility, commands } = await setup("open_settings", opening);
  const first = requestMacAccessibility();
  const repeated = requestMacAccessibility();
  expect(commands).toEqual([request]);
  await expect.poll(() => commands).toEqual([request, settings]);
  const whileOpening = requestMacAccessibility();
  opened();
  await Promise.all([first, repeated, whileOpening]);
  expect(commands).toEqual([request, settings]);
});

test("a rejected permission request still prevents repeating the legacy permission reset", async () => {
  const error = new Error("Permission request failed");
  const { requestMacAccessibility, commands } = await setup(error);
  await expect(requestMacAccessibility()).rejects.toBe(error);
  expect(commands).toEqual([request]);
  await requestMacAccessibility();
  expect(commands).toEqual([request, settings]);
});
