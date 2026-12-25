// @vitest-environment happy-dom
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { expect, test, vi } from "vitest";
import { translations, type TranslationKey } from "../../locales";
import HistoryUndo, { canUndoDeletion, undoMenuItems, useHistoryUndo } from "./HistoryUndo";
import { useOverlays } from "./useOverlays";

const t = (key: string) => translations.zh[key as TranslationKey];

test("the undo button, shortcut and menu share one pending request and can retry after failure", async () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  const messages: string[] = [];
  let controls: ReturnType<typeof useHistoryUndo>;
  const Controls = () => {
    controls = useHistoryUndo(t, message => messages.push(message), false);
    return controls.notice && <HistoryUndo t={t} deletion={controls.notice} onUndo={controls.undo} />;
  };
  try {
    flushSync(() => root.render(<Controls />));
    flushSync(() => controls.recordDeletion({ undoId: 20, count: 3, expiresAt: Date.now() + 60_000 }));
    const undo = host.querySelector("button")!;
    // 没有原生窗口时，命令会异步失败。错误返回前的重复操作只应产生一条提示。
    undo.click();
    undo.click();
    controls!.undoLatest();
    controls!.menuItems()[0].action!();
    await expect.poll(() => messages).toEqual([t("history_undo_failed")]);
    controls!.undoLatest();
    await expect.poll(() => messages).toEqual([t("history_undo_failed"), t("history_undo_failed")]);
  } finally {
    flushSync(() => root.unmount());
  }
});

test("without history cards the undo button stays available for the rest of the deadline", () => {
  vi.useFakeTimers();
  const host = document.createElement("div");
  const root = createRoot(host);
  const Controls = ({ empty }: { empty: boolean }) => {
    const { recordDeletion, notice } = useHistoryUndo(t, console.error, empty);
    return <>
      <button onClick={() => recordDeletion({ undoId: 20, count: 3, expiresAt: Date.now() + 60_000 })}>Clear</button>
      {notice && <HistoryUndo t={t} deletion={notice} onUndo={console.error} />}
    </>;
  };
  const render = (empty: boolean) => flushSync(() => root.render(<Controls empty={empty} />));
  const visible = () => !!host.querySelector(".history-undo button");
  const advance = (ms: number) => flushSync(() => vi.advanceTimersByTime(ms));
  try {
    render(true);
    flushSync(() => host.querySelector("button")!.click());
    advance(9_999);
    expect(visible()).toBe(true);
    render(false);
    expect(visible()).toBe(true);
    advance(1);
    expect(visible()).toBe(false);
    render(true);
    expect(visible()).toBe(true);
    advance(49_999);
    expect(visible()).toBe(true);
    advance(1);
    expect(visible()).toBe(false);
  } finally {
    flushSync(() => root.unmount());
    vi.useRealTimers();
  }
});

test("the undo menu follows the deadline even after the notice disappears", () => {
  const now = Date.now();
  const deletion = { undoId: 83, count: 2, expiresAt: now + 60_000 };
  expect(canUndoDeletion(deletion, now)).toBe(true);
  expect(canUndoDeletion(deletion, now + 59_999)).toBe(true);
  expect(canUndoDeletion(deletion, now + 60_000)).toBe(false);
  expect(canUndoDeletion(deletion, now - 1)).toBe(false);
  const choices: number[] = [];
  const menu = undoMenuItems(t, { ...deletion, expiresAt: now + 10_000 }, id => choices.push(id));
  expect(menu[0].text).toBe("撤销删除");
  menu[0].action!();
  expect(choices).toEqual([deletion.undoId]);
  expect(undoMenuItems(t, { ...deletion, expiresAt: now }, id => choices.push(id))).toEqual([]);
});

test("clicks dismiss ordinary messages without dismissing the undo button for the latest deletion", () => {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const selected: number[] = [];
  const Controls = () => {
    const { pushToast, toasts } = useOverlays(t);
    const { recordDeletion, notice } = useHistoryUndo(t, pushToast, false);
    return <>
      {[1, 2].map(count => <button key={count} onClick={() => {
        pushToast(t("delete"));
        recordDeletion({ count, undoId: count * 10, expiresAt: Date.now() + 60_000 });
      }}>{count}</button>)}
      {toasts.map(toast => <span key={toast.id}>{toast.msg}</span>)}
      {notice && <HistoryUndo t={t} deletion={notice} onUndo={id => selected.push(id)} />}
    </>;
  };
  flushSync(() => root.render(<Controls />));
  try {
    flushSync(() => host.querySelectorAll("button")[0].click());
    flushSync(() => host.querySelectorAll("button")[1].click());
    flushSync(() => window.dispatchEvent(new PointerEvent("pointerdown")));
    expect(host.querySelectorAll("span")).toHaveLength(1);
    expect(host.querySelector('[role="status"] span')?.textContent).toBe("已删除 2 条");
    const button = host.querySelector<HTMLButtonElement>('[role="status"] button')!;
    expect(button.textContent).toBe("撤销");
    button.click();
    expect(selected).toEqual([20]);
  } finally {
    flushSync(() => root.unmount());
    host.remove();
  }
});
