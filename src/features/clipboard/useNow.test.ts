import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { isClockRunning, setClockVisible, subscribeClock, syncClockVisibility } from "./useNow";

beforeEach(() => vi.useFakeTimers());
afterEach(() => vi.useRealTimers());

test("the card clock stops while the window is hidden and catches up when shown", () => {
  const ticks: number[] = [];
  const unsubscribe = subscribeClock((now) => ticks.push(now));
  expect(isClockRunning()).toBe(true);

  vi.advanceTimersByTime(30_000);
  expect(ticks).toHaveLength(1);

  setClockVisible(false);
  expect(isClockRunning()).toBe(false);
  vi.advanceTimersByTime(120_000);
  expect(ticks).toHaveLength(1);

  // An early native show still sees a hidden document.
  syncClockVisibility("hidden");
  expect(isClockRunning()).toBe(false);
  expect(ticks).toHaveLength(1);

  // Actual visibility catches up once and restarts the shared timer.
  syncClockVisibility("visible");
  syncClockVisibility("visible");
  expect(ticks).toHaveLength(2);
  vi.advanceTimersByTime(30_000);
  expect(ticks).toHaveLength(3);

  unsubscribe();
  expect(isClockRunning()).toBe(false);
});

test("no timer runs without a card", () => {
  setClockVisible(true);
  expect(isClockRunning()).toBe(false);
});
