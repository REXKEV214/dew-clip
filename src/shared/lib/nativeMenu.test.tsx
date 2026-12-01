// @vitest-environment happy-dom
import { act, StrictMode, useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import AppModal from "../components/AppModal";
import type { ModalHandoff } from "./nativeMenu";

const state = vi.hoisted(() => ({
  log: [] as string[],
  dismiss: [] as (() => void)[],
  actions: [] as (() => void)[],
  guards: new Set<string>(),
  menus: 0,
  failAcquire: (_owner: string): boolean => false,
  failRelease: (_owner: string): boolean => false,
  beforeAcquire: (_owner: string): Promise<void> => Promise.resolve(),
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: async (command: string, { owner, recheckBlur }: { owner: string; recheckBlur?: boolean }) => {
    if (command === "acquire_blur_guard") {
      state.log.push(`acquire ${owner}`);
      await state.beforeAcquire(owner);
      state.guards.add(owner);
      if (state.failAcquire(owner)) throw new Error("Guard acknowledgement failed");
    } else if (command === "release_blur_guard") {
      state.log.push(`release ${owner}`);
      if (state.failRelease(owner)) throw new Error("Guard release did not reach the backend");
      state.guards.delete(owner);
      if (recheckBlur && state.guards.size === 0) state.log.push(`recheck ${owner}`);
    } else {
      throw new Error(`Unexpected command ${command}`);
    }
  },
}));

vi.mock("@tauri-apps/api/dpi", () => ({ LogicalPosition: class {} }));

vi.mock("@tauri-apps/api/menu", () => {
  const item = { new: async () => ({}) };
  return {
    MenuItem: item,
    CheckMenuItem: item,
    PredefinedMenuItem: item,
    Submenu: item,
    Menu: {
      new: async ({ items }: { items: { action?: () => void }[] }) => {
        const id = ++state.menus;
        state.log.push(`new ${id}`);
        state.actions = items.flatMap((item) => item.action ?? []);
        return {
          popup: () => {
            state.log.push(`popup ${id}`);
            return new Promise<void>((resolve) => state.dismiss.push(resolve));
          },
          close: async () => {
            state.log.push(`close ${id}`);
          },
        };
      },
    },
  };
});

const dismiss = () => state.dismiss.shift()?.();
let showNativeMenu: typeof import("./nativeMenu").showNativeMenu;
const menu = "native-menu:1";
const handoff = `${menu}:modal-handoff`;

beforeEach(async () => {
  vi.useFakeTimers();
  vi.resetModules();
  ({ showNativeMenu } = await import("./nativeMenu"));
  state.log.length = 0;
  state.dismiss.length = 0;
  state.actions.length = 0;
  state.guards.clear();
  state.menus = 0;
  state.failAcquire = () => false;
  state.failRelease = () => false;
  state.beforeAcquire = async () => {};
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
});

describe("showNativeMenu", () => {
  afterEach(() => {
    vi.useRealTimers();
    Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: false });
  });

  const resources = () => state.log.filter((message) => /^(new|close|popup)/.test(message));

  it("leaves menu resources alone while a menu is on screen", async () => {
    const first = showNativeMenu([{ text: "a" }]);
    await vi.advanceTimersByTimeAsync(0);
    dismiss();
    await first;

    // Opened right after the first one, and left open for a while.
    const second = showNativeMenu([{ text: "b" }]);
    await vi.advanceTimersByTimeAsync(5000);
    expect(resources()).toEqual(["new 1", "popup 1", "close 1", "new 2", "popup 2"]);

    // A third one waits for the second to go.
    const third = showNativeMenu([{ text: "c" }]);
    await vi.advanceTimersByTimeAsync(5000);
    expect(resources()).toHaveLength(5);

    dismiss();
    await second;
    await vi.advanceTimersByTimeAsync(0);
    expect(resources().slice(5)).toEqual(["close 2", "new 3", "popup 3"]);

    dismiss();
    await third;
  });

  it("keeps the menu guard during a delayed selection and waits for the handoff before opening", async () => {
    const open = vi.fn<(handoff?: ModalHandoff) => boolean>(() => true);
    let acquired!: () => void;
    state.beforeAcquire = (owner) => owner === handoff
      ? new Promise<void>((resolve) => { acquired = resolve; })
      : Promise.resolve();
    const shown = showNativeMenu([{ text: "Favorite", modalAction: open }]);
    await vi.advanceTimersByTimeAsync(0);
    dismiss();
    await vi.advanceTimersByTimeAsync(120);
    expect(state.guards).toEqual(new Set([menu]));
    state.actions[0]();
    await vi.advanceTimersByTimeAsync(0);
    expect(open).not.toHaveBeenCalled();
    expect(state.guards).toEqual(new Set([menu]));
    acquired();
    await shown;
    expect(open).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ owner: handoff }));
    expect(state.guards).toEqual(new Set([handoff]));
    expect(state.log).toEqual([
      `acquire ${menu}`, "new 1", "popup 1", `acquire ${handoff}`, `release ${menu}`,
    ]);
    await open.mock.calls[0][0]!.release();
  });

  it("releases a cancelled menu and rechecks blur when the wait ends", async () => {
    const open = vi.fn(() => true);
    const shown = showNativeMenu([{ text: "Favorite", modalAction: open }]);
    await vi.advanceTimersByTimeAsync(0);
    dismiss();
    await vi.advanceTimersByTimeAsync(299);
    expect(state.guards.has(menu)).toBe(true);
    await vi.advanceTimersByTimeAsync(1);
    await shown;
    expect(open).not.toHaveBeenCalled();
    expect(state.guards.size).toBe(0);
    expect(state.log.slice(-2)).toEqual([`release ${menu}`, `recheck ${menu}`]);
  });

  it("runs a callback delivered after the deadline without a handoff", async () => {
    const open = vi.fn(() => true);
    const shown = showNativeMenu([{ text: "Favorite", modalAction: open }]);
    await vi.advanceTimersByTimeAsync(0);
    dismiss();
    await vi.advanceTimersByTimeAsync(300);
    await shown;
    state.actions[0]();
    expect(open).toHaveBeenCalledExactlyOnceWith(undefined);
    expect(state.log).not.toContain(`acquire ${handoff}`);
    expect(state.guards.size).toBe(0);
  });

  it("releases the menu guard before an ordinary action in a menu that also offers a dialog", async () => {
    const open = vi.fn(() => true);
    const action = vi.fn(() => expect(state.guards.size).toBe(0));
    const shown = showNativeMenu([{ text: "Favorite", modalAction: open }, { text: "Copy", action }]);
    await vi.advanceTimersByTimeAsync(0);
    dismiss();
    await vi.advanceTimersByTimeAsync(100);
    state.actions[1]();
    await shown;
    expect(action).toHaveBeenCalledOnce();
    expect(open).not.toHaveBeenCalled();
    expect(state.log).not.toContain(`acquire ${handoff}`);
  });

  it.each(["none", "handoff-acknowledgement", "handoff-before-registration", "modal-acquire", "modal-release"] as const)(
    "opens and cleans up all guards when acquisition failure is %s",
    async (failure) => {
      const reported: boolean[] = [];
      const resumeModal: (() => void)[] = [];
      state.beforeAcquire = async (owner) => {
        if (owner === handoff && failure === "handoff-before-registration") throw new Error("Guard not registered");
        if (owner.startsWith("app-modal:")) {
          await new Promise<void>((resolve) => { resumeModal.push(resolve); });
        }
      };
      state.failAcquire = (owner) => failure === "handoff-acknowledgement" ? owner === handoff
        : failure === "modal-acquire" && owner.startsWith("app-modal:");
      let failFirstRelease = failure === "modal-release";
      state.failRelease = (owner) => {
        if (!failFirstRelease || !owner.startsWith("app-modal:")) return false;
        failFirstRelease = false;
        return true;
      };
      const host = document.createElement("div");
      document.body.append(host);
      const root = createRoot(host);
      function Host({ transfer }: { transfer?: ModalHandoff }) {
        const [open, setOpen] = useState(true);
        return (
          <AppModal open={open} onClose={() => setOpen(false)}
            onBlurGuardResult={async (result) => {
              reported.push(result);
              await transfer?.release();
            }}
          >
            <button onClick={() => setOpen(false)}>Cancel</button>
          </AppModal>
        );
      }
      try {
        const shown = showNativeMenu([{
          text: "Favorite",
          modalAction: (transfer) => {
            root.render(<StrictMode><Host transfer={transfer} /></StrictMode>);
            return true;
          },
        }]);
        await vi.advanceTimersByTimeAsync(0);
        dismiss();
        await vi.advanceTimersByTimeAsync(100);
        state.actions[0]();
        await act(async () => { await shown; });
        const held = failure === "handoff-before-registration" ? [menu]
          : failure === "handoff-acknowledgement" ? [menu, handoff] : [handoff];
        expect(state.guards).toEqual(new Set(held));
        expect(reported).toEqual([]);
        expect(resumeModal).toHaveLength(1);
        const cancel = document.querySelector<HTMLButtonElement>('[aria-modal="true"] button')!;
        expect(cancel.disabled).toBe(false);
        await act(async () => { resumeModal.forEach((resume) => resume()); });
        expect(reported).toEqual([failure !== "modal-acquire"]);
        expect(Array.from(state.guards)).toEqual([expect.stringMatching(/^app-modal:/)]);
        await act(async () => { cancel.click(); });
        expect(state.guards.size).toBe(0);
        const releases = state.log.filter((message) => message.startsWith("release app-modal:"));
        expect(releases).toHaveLength(failure === "modal-release" ? 2 : 1);
        expect(new Set(releases).size).toBe(1);
        expect(document.querySelector('[aria-modal="true"]')).toBeNull();
      } finally {
        await act(async () => root.unmount());
        host.remove();
      }
    },
  );

  it.each(["declined", "failed"] as const)("rechecks blur when the dialog action is %s", async (result) => {
    const opened = new Error("Could not open dialog");
    if (result === "failed") {
      state.beforeAcquire = async (owner) => {
        if (owner === handoff) throw new Error("Guard not registered");
      };
    }
    const shown = showNativeMenu([{
      text: "Favorite",
      modalAction: () => {
        if (result === "failed") {
          expect(state.guards).toEqual(new Set([menu]));
          throw opened;
        }
        return false;
      },
    }]);
    const outcome = shown.catch((error: unknown) => error);
    await vi.advanceTimersByTimeAsync(0);
    dismiss();
    await vi.advanceTimersByTimeAsync(120);
    state.actions[0]();
    expect(await outcome).toBe(result === "failed" ? opened : undefined);
    expect(state.guards.size).toBe(0);
    expect(state.log.slice(-1)[0]).toMatch(/^recheck /);
  });
});
