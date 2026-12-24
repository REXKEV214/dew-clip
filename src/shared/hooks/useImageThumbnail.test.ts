// @vitest-environment happy-dom
import { act, createElement, useLayoutEffect } from "react";
import { createRoot } from "react-dom/client";
import { readFile } from "node:fs/promises";
import { expect, test } from "vitest";
import { invalidateThumbnailCache, thumbnailQueue, useThumbnail } from "./useImageThumbnail";

test("a completed file read from before cache invalidation cannot update a card", async () => {
  const path = "src/assets/logo.png";
  const queue = thumbnailQueue(1, async (request) => (await readFile(request.path)).toString("base64"));
  const updates: string[] = [];
  queue.subscribe(path, { path }, undefined, (value) => updates.push(value));
  invalidateThumbnailCache();
  const current = await new Promise<string>((resolve) => queue.subscribe("logo", { path }, undefined, resolve));
  expect(current).toEqual((await readFile(path)).toString("base64"));
  expect(updates).toEqual([]);
  expect(queue.peek(path)).toBeUndefined();
});

test("a mounted card reuses the rendered thumbnail and an intervening completion is delivered once", async () => {
  const path = "src/assets/logo.png";
  let reads = 0;
  const queue = thumbnailQueue(2, async (request) => {
    reads++;
    return (await readFile(request.path)).toString("base64");
  });
  const src = await new Promise<string>((resolve) => queue.subscribe(path, { path }, undefined, resolve));
  const updates: string[] = [];
  queue.subscribe(path, { path }, queue.peek(path), (value) => updates.push(value), 60_000);
  expect(updates).toEqual([]);
  expect(reads).toBe(1);
  queue.subscribe(path, { path }, undefined, (value) => updates.push(value));
  expect(updates).toEqual([src]);
});

test("scrolling an external image back into view commits once and reuses the native result", async () => {
  const path = "src/assets/logo.png";
  const commits: (string | null)[] = [];
  let reads = 0;
  let finish!: () => void;
  const loaded = new Promise<void>((resolve) => { finish = resolve; });
  const queue = thumbnailQueue(2, async (request) => {
    reads++;
    const src = (await readFile(request.path)).toString("base64");
    finish();
    return src;
  });
  function Card() {
    const src = useThumbnail(queue, path, 1, null, undefined, 60_000);
    useLayoutEffect(() => { commits.push(src); });
    return null;
  }

  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  const root = createRoot(document.createElement("div"));
  try {
    act(() => root.render(createElement(Card)));
    await act(async () => { await loaded; });
    const thumbnail = commits.at(-1);
    expect(thumbnail).toBeTruthy();
    act(() => root.render(null));
    commits.length = 0;
    await act(async () => root.render(createElement(Card)));
    expect(commits).toEqual([thumbnail]);
    expect(reads).toBe(1);
  } finally {
    act(() => root.unmount());
    Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: false });
  }
});
