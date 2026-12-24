// @vitest-environment happy-dom
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { expect, test } from "vitest";
import { translations, type TranslationKey } from "../../locales";
import RecordingPauseBanner from "./RecordingPauseBanner";
import { ClipboardAccessNotice } from "./ClipboardAccessBanner";

test.each(["zh", "en"] as const)("dismissing Ask never hides Deny or the pause banner in %s", (language) => {
  const t = (key: string) => translations[language][key as TranslationKey];
  const rootNode = document.createElement("div");
  const root = createRoot(rootNode);
  const show = (access: "no_notice" | "ask" | "denied") => flushSync(() => root.render(<>
    <RecordingPauseBanner status={{ paused: true, saveFailed: false, resumeAt: null }} t={t}
      onResume={() => root.render(null)} />
    <ClipboardAccessNotice access={access} t={t} onOpen={() => root.render(null)} />
  </>));
  const expectSettingsPath = () => {
    const button = rootNode.querySelector<HTMLButtonElement>(".clipboard-access-banner button")!;
    const path = rootNode.querySelector(".clipboard-access-banner small")!;
    expect(path.textContent).toBe(t("clipboard_access_path"));
    expect(button.title).toBe(path.textContent);
    expect(button.getAttribute("aria-describedby")).toBe(path.id);
  };
  try {
    show("no_notice");
    expect(rootNode.querySelector(".clipboard-access-banner")).toBeNull();
    show("ask");
    expect(rootNode.textContent).toContain(t("clipboard_access_ask"));
    expectSettingsPath();
    flushSync(() => rootNode.querySelector<HTMLButtonElement>("button[aria-label]")!.click());
    show("no_notice");
    show("ask");
    expect(rootNode.querySelector(".clipboard-access-banner")).toBeNull();
    show("denied");
    expectSettingsPath();
    expect(rootNode.textContent).toContain(t("clipboard_access_denied"));
    expect(rootNode.textContent).toContain(t("recording_paused"));
    expect(rootNode.textContent).toContain(t("permission_settings"));
    expect(rootNode.querySelector("button[aria-label]")).toBeNull();
  } finally {
    root.unmount();
  }
});
