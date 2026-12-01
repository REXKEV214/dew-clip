import { Menu, type MenuOptions } from "@tauri-apps/api/menu";
import { LogicalPosition } from "@tauri-apps/api/dpi";
import { acquireBlurGuard, releaseBlurGuard, releaseBlurGuardWithRetry } from "./focus";

export interface ModalHandoff {
  owner: string;
  release: (recheckBlur?: boolean) => Promise<void>;
}

/**
 * Right-click menus are the system's own: real Liquid Glass that refracts
 * what's behind it, which no web layer can do.
 */
export interface NativeMenuItem {
  text?: string;
  enabled?: boolean;
  /** Shows a check mark. */
  checked?: boolean;
  action?: () => void;
  /** Returns whether the dialog accepted the handoff. */
  modalAction?: (handoff?: ModalHandoff) => boolean;
  children?: NativeMenuItem[];
  separator?: boolean;
}

let menuSequence = 0;
/**
 * The menu shown last. A click can arrive just after a menu closes, so it stays
 * alive until the next one opens.
 */
let previousMenu: Menu | null = null;
/** Menus open strictly one after another. */
let queue: Promise<void> = Promise.resolve();

const SELECTION_WAIT_MS = 300;
type Choose = (item: NativeMenuItem) => () => void;

type ItemOptions = NonNullable<MenuOptions["items"]>[number];

const hasModalAction = (items: NativeMenuItem[]): boolean =>
  items.some((item) => item.modalAction || (item.children && hasModalAction(item.children)));

// Inline items belong to the root menu and have no separate resource handles.
const itemOptions = (item: NativeMenuItem, choose: Choose): ItemOptions => {
  if (item.separator) return { item: "Separator" };
  const text = item.text ?? "";
  if (item.children) {
    return { text, enabled: item.enabled, items: item.children.map((child) => itemOptions(child, choose)) };
  }
  const action = item.action || item.modalAction ? choose(item) : undefined;
  if (item.checked !== undefined) {
    return { text, enabled: item.enabled, checked: item.checked, action };
  }
  return { text, enabled: item.enabled, action };
};

const runAction = (item: NativeMenuItem | undefined, handoff?: ModalHandoff) => {
  if (item?.modalAction) return item.modalAction(handoff);
  item?.action?.();
  return false;
};

/**
 * The non-activating panel would otherwise hide itself as the menu takes key
 * focus. A dialog takes over that protection from the menu.
 *
 * Tauri keeps its resource table locked for as long as a menu is on screen, and
 * the main thread, which runs the menu, can't wait for that lock. Any call that
 * touches a menu resource during that time, like a delayed close of the last
 * menu, froze the whole app. So all of them happen here, before the popup.
 */
const present = async (items: NativeMenuItem[], at?: { x: number; y: number }) => {
  const owner = `native-menu:${++menuSequence}`;
  const offersModal = hasModalAction(items);
  let finished = false;
  let timedOut = false;
  let keepMenuGuard = false;
  let menuReleased = false;
  let handoff: ModalHandoff | undefined;
  const releaseMenu = async (recheckBlur?: boolean) => {
    if (menuReleased) return;
    if (offersModal) await releaseBlurGuardWithRetry(owner, recheckBlur);
    else await releaseBlurGuard(owner);
    menuReleased = true;
  };
  const selection: { item?: NativeMenuItem; received?: () => void } = {};
  const choose: Choose = (item) => () => {
    if (finished) {
      runAction(item);
    } else if (!offersModal || !selection.item) {
      selection.item = item;
      selection.received?.();
    }
  };

  await acquireBlurGuard(owner).catch((error) => {
    if (!offersModal) throw error;
  });
  try {
    await previousMenu?.close().catch(() => {});
    previousMenu = null;
    const menu = await Menu.new({ items: items.map((item) => itemOptions(item, choose)) });
    previousMenu = menu;
    await menu.popup(at ? new LogicalPosition(at.x, at.y) : undefined);
    if (offersModal && !selection.item) {
      // Tauri can deliver the selection after popup() has returned.
      await new Promise<void>((resolve) => {
        const timer = setTimeout(() => {
          timedOut = true;
          selection.received = undefined;
          resolve();
        }, SELECTION_WAIT_MS);
        selection.received = () => {
          clearTimeout(timer);
          selection.received = undefined;
          resolve();
        };
      });
    }
    if (!timedOut && selection.item?.modalAction) {
      const handoffOwner = `${owner}:modal-handoff`;
      handoff = {
        owner: handoffOwner,
        release: async (recheckBlur) => {
          await Promise.all([releaseMenu(recheckBlur), releaseBlurGuardWithRetry(handoffOwner, recheckBlur)]);
        },
      };
      try {
        await acquireBlurGuard(handoffOwner);
      } catch {
        // The request may have failed before or after the backend registered it.
        keepMenuGuard = true;
      }
    }
  } catch (error) {
    console.error("Menu failed", error);
  } finally {
    if (!keepMenuGuard) {
      await releaseMenu(timedOut || undefined).catch((error) => {
        if (offersModal) console.error(error);
      });
    }
    finished = true;
    let opened = false;
    try {
      opened = runAction(selection.item, handoff);
    } finally {
      if (handoff && !opened) await handoff.release(true).catch(console.error);
    }
  }
};

/** Shows the menu at the pointer, or at `at`, in window points. */
export const showNativeMenu = (items: NativeMenuItem[], at?: { x: number; y: number }) => {
  const shown = queue.then(() => present(items, at));
  queue = shown.catch(() => {});
  return shown;
};
