// @vitest-environment happy-dom
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { expect, test } from "vitest";
import { ConfirmDialog } from "../../shared/components/Overlays";
import { releaseBlurGuard } from "../../shared/lib/focus";
import { useOverlays } from "./useOverlays";
import { useItemRemoval, type RequestItemRemoval } from "./useItemRemoval";

function renderConfirmation(onBlurGuardResult: () => Promise<void>) {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const Controls = () => {
    const { confirmDialog, openConfirm, closeConfirm } = useOverlays((key) => key);
    const open = () => openConfirm({
      title: "Delete", message: "Delete favorite?", onConfirm: closeConfirm, onBlurGuardResult,
    });
    return <>
      <button onClick={open}>Delete</button>
      <ConfirmDialog state={confirmDialog} confirmLabel="Delete" cancelLabel="Cancel" onClose={closeConfirm} />
    </>;
  };
  flushSync(() => root.render(<Controls />));
  flushSync(() => host.querySelector("button")!.click());
  return {
    cancel: () => flushSync(() => document.querySelector<HTMLButtonElement>('[role="dialog"] button')!.click()),
    dispose: () => { root.unmount(); host.remove(); },
  };
}

test("closing immediately still delivers the pending menu handoff", async () => {
  const openAtDelivery: boolean[] = [];
  const dialog = renderConfirmation(async () => {
    openAtDelivery.push(document.querySelector('[role="dialog"]') !== null);
  });
  try {
    dialog.cancel();
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(openAtDelivery).toEqual([false]);
  } finally {
    dialog.dispose();
  }
});

test("closing the confirmation retries a rejected menu guard release", async () => {
  const openAtRelease: boolean[] = [];
  const dialog = renderConfirmation(async () => {
    openAtRelease.push(document.querySelector('[role="dialog"]') !== null);
    // 在没有原生桥接的 DOM 环境中，实际调用会被拒绝。
    await releaseBlurGuard("native-menu:modal-handoff");
  });
  try {
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(openAtRelease).toEqual([true]);
    dialog.cancel();
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(openAtRelease).toEqual([true, false]);
  } finally {
    dialog.dispose();
  }
});

test.each(["history", "pinned", "favorite"] as const)("deletion of %s uses the matching confirmation policy", kind => {
  const host = document.createElement("div");
  const row = document.createElement("article");
  document.body.append(host, row);
  const root = createRoot(host);
  const t = (key: string) => key;
  const Controls = () => {
    const { confirmDialog, openConfirm, closeConfirm } = useOverlays(t);
    const request: RequestItemRemoval = useItemRemoval(t, openConfirm, closeConfirm);
    return <><button onClick={() => request(kind, () => row.remove())}>Delete</button>
      <ConfirmDialog state={confirmDialog} confirmLabel="Delete" cancelLabel="Cancel" onClose={closeConfirm} /></>;
  };
  try {
    flushSync(() => root.render(<Controls />));
    const click = (button: HTMLButtonElement) => flushSync(() => button.click());
    click(host.querySelector("button")!);
    if (kind !== "history") {
      expect(row.isConnected).toBe(true);
      const dialog = () => document.querySelector('[aria-modal="true"]')!;
      expect(dialog().textContent).toContain(kind === "pinned" ? "confirm_delete_pinned" : "confirm_delete_favorite");
      click(dialog().querySelector("button")!);
      expect(row.isConnected).toBe(true);
      click(host.querySelector("button")!);
      click(dialog().querySelector(".is-danger")!);
    }
    expect(row.isConnected).toBe(false);
  } finally {
    root.unmount();
    host.remove();
    row.remove();
  }
});
