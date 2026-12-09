// @vitest-environment happy-dom
import { readFile } from "node:fs/promises";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, test } from "vitest";
import { useSubmission } from "./useSubmission";

test("overlapping submissions run once and an unsuccessful submission can be retried", async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  const host = document.createElement("div");
  const root = createRoot(host);
  const attempts: Promise<void>[] = [];
  let reads = 0;
  let path = "package.json";
  const Form = () => {
    const { submitting, submit } = useSubmission();
    return <button disabled={submitting} onClick={() => attempts.push(submit(async () => {
      reads++;
      await readFile(path);
    }))}>Save</button>;
  };
  try {
    act(() => root.render(<Form />));
    const button = host.querySelector("button")!;
    act(() => {
      button.click();
      button.click();
    });
    expect(reads).toBe(1);
    expect(button.disabled).toBe(true);
    await act(async () => { await Promise.all(attempts); });
    expect(button.disabled).toBe(false);

    path = "package.json/missing";
    act(() => button.click());
    await act(async () => { await expect(attempts[attempts.length - 1]).rejects.toThrow(); });
    expect(button.disabled).toBe(false);
    path = "package.json";
    act(() => button.click());
    await act(async () => { await attempts[attempts.length - 1]; });
    expect(reads).toBe(3);
  } finally {
    act(() => root.unmount());
    Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: false });
  }
});
