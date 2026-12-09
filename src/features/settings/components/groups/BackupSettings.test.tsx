// @vitest-environment happy-dom
import { act, useState } from "react";
import { createRoot } from "react-dom/client";
import { expect, test } from "vitest";
import { translations, type TranslationKey } from "../../../../locales";
import { BackupSettings, RestoreConfirmation } from "./BackupSettings";

const t = (key: string) => translations.en[key as TranslationKey];

test.each(["export", "inspect"] as const)("the %s button disables both actions during selection and reports a missing native dialog", async operation => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  try {
    const Page = () => {
      const [status, setStatus] = useState("");
      return <><BackupSettings t={t} pushToast={setStatus}/><output>{status}</output></>;
    };
    act(() => root.render(<Page />));
    const buttons = host.querySelectorAll("button");
    act(() => buttons[operation === "export" ? 0 : 1].click());
    expect([...buttons].every(b => b.disabled)).toBe(true);
    expect(host.querySelector("[role=status]")?.textContent).toBe(t("backup_working_" + operation));
    await act(async () => {});
    expect([...buttons].every(b => !b.disabled)).toBe(true);
    expect(host.querySelector("output")?.textContent).toBe(t(operation === "export" ? "backup_export_failed" : "backup_invalid"));
    expect(document.querySelector('[aria-modal="true"]')).toBeNull();
  } finally {
    act(() => root.unmount());
    host.remove();
    Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: false });
  }
});

test.each(["cancel", "restore"])("the replacement dialog shows the safety copy and requires an explicit choice to %s", choice => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const info = { safetyCopy: "/Volumes/Test/$&", manifest: { history: { text: 6, image: 3 }, favorites: { file: 2 }, skippedEncrypted: 0 } };
  try {
    const Page = () => {
      const [outcome, setOutcome] = useState("");
      return <><RestoreConfirmation info={outcome ? null : info} t={t}
        onCancel={() => setOutcome("cancel")} onRestore={() => setOutcome("restore")}/><output>{outcome}</output></>;
    };
    act(() => root.render(<Page />));
    const dialog = document.querySelector('[aria-modal="true"]')!;
    expect(dialog.textContent).toContain(info.safetyCopy);
    expect(dialog.textContent).toContain("9 history items and 2 favorites");
    expect(host.querySelector("output")?.textContent).toBe("");
    act(() => dialog.querySelectorAll("button")[choice === "cancel" ? 0 : 1].click());
    expect(host.querySelector("output")?.textContent).toBe(choice);
    expect(document.querySelector('[aria-modal="true"]')).toBeNull();
  } finally {
    act(() => root.unmount());
    host.remove();
    Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: false });
  }
});
