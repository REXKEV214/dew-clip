// @vitest-environment happy-dom
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { expect, test } from "vitest";
import { ConfirmDialog } from "../../shared/components/Overlays";
import { useOverlays } from "./useOverlays";
import { useItemRemoval, type RequestItemRemoval } from "./useItemRemoval";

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
