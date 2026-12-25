// @vitest-environment happy-dom
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { expect, test } from "vitest";
import RecordingPauseBanner, { recordingPauseMessage } from "./RecordingPauseBanner";
import { translations, type TranslationKey } from "../../locales";

const t = (key: string) => translations.en[key as TranslationKey];

test("the pause message shows manual, timed and under-one-minute states", () => {
  expect(recordingPauseMessage(t, null, 0)).toBe("Clipboard recording paused");
  expect(recordingPauseMessage(t, 120_000, 0)).toBe("Recording paused · ~2 min left");
  expect(recordingPauseMessage(t, 120_000, 61_000)).toBe("Recording paused · <1 min left");
});

test("the banner exposes a working Resume button", () => {
  const container = document.createElement("div");
  const root = createRoot(container);
  let resumed = false;
  const render = (paused: boolean, saveFailed: boolean, translate = t) => flushSync(() => root.render(
    <RecordingPauseBanner t={translate} status={{ paused, resumeAt: null, saveFailed }} onResume={() => { resumed = true; }} />
  ));
  render(true, false);
  try {
    expect(container.querySelector("span")?.textContent).toBe("Clipboard recording paused");
    const button = container.querySelector("button");
    expect(button?.textContent).toBe("Resume");
    button?.click();
    expect(resumed).toBe(true);
    render(true, true);
    expect(container.querySelector("span")?.textContent).toBe("Clipboard recording paused. Couldn’t save the pause. Recording may resume after restart.");
    render(true, true, key => translations.zh[key as TranslationKey]);
    expect(container.querySelector("span")?.textContent).toBe("已暂停记录剪贴板。无法保存暂停状态，重启后可能继续记录。");
    expect(container.querySelector("button")).not.toBeNull();
    render(false, true);
    expect(container.textContent).toBe(t("recording_resume_not_saved"));
    expect(container.querySelector("button")).toBeNull();
  } finally {
    flushSync(() => root.unmount());
  }
});
