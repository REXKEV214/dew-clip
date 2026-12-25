type FavoriteAction = { type: "select" | "paste" | "plain" | "copy" | "delete" | "edit" | "menu"; index: number };

export function favoriteKey(event: KeyboardEvent, count: number, selected: number): FavoriteAction | null {
  if (!count || event.isComposing || event.keyCode === 229 || event.altKey || event.ctrlKey) return null;
  if (event.metaKey && !event.shiftKey) {
    const digit = /^[1-9]$/.test(event.key) ? Number(event.key) : Number(/^Digit([1-9])$/.exec(event.code)?.[1]);
    if (digit <= count) return { type: "paste", index: digit - 1 };
    if (selected < 0) return null;
    if (event.key.toLowerCase() === "c") return { type: "copy", index: selected };
    if (event.repeat) return null;
    if (event.key === "Backspace") return { type: "delete", index: selected };
    if (event.key.toLowerCase() === "e") return { type: "edit", index: selected };
    if (event.key.toLowerCase() === "k") return { type: "menu", index: selected };
  }
  if (event.metaKey) return null;
  if (event.key === "Enter" && selected >= 0 && !event.repeat) return { type: event.shiftKey ? "plain" : "paste", index: selected };
  if (event.key === "ArrowDown") return { type: "select", index: Math.min(count - 1, selected + 1) };
  if (event.key === "ArrowUp") return { type: "select", index: Math.max(0, selected - 1) };
  return null;
}
