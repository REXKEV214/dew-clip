// @vitest-environment happy-dom
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { expect, test } from "vitest";
import { HotkeyField } from "./controls";

test("shows the default wake shortcut on first load and after settings reset", () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  const show = (value: string) => flushSync(() => root.render(
    <HotkeyField label="Wake Shortcut" value={value} t={key => key} onRecorded={async () => {}} />
  ));
  try {
    show("Ctrl+Z");
    expect(host.textContent).toBe("⌃Z");
    show("Alt+Z");
    expect(host.textContent).toBe("⌥Z");
    show("Ctrl+Z");
    expect(host.textContent).toBe("⌃Z");
  } finally {
    root.unmount();
  }
});
