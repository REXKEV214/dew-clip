import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";

export const useLiveSearchController = (delay: number) => {
  const [draft] = useState(() => {
    let value = "";
    const listeners = new Set<() => void>();
    return {
      get: () => value,
      subscribe(listener: () => void) {
        listeners.add(listener);
        return () => { listeners.delete(listener); };
      },
      set(next: string) {
        if (next === value) return;
        value = next;
        listeners.forEach((listener) => listener());
      },
    };
  });
  const [search, setSearch] = useState("");
  const timer = useRef<number | undefined>(undefined);
  const composing = useRef(false);

  const cancelTimer = useCallback(() => window.clearTimeout(timer.current), []);
  useEffect(() => cancelTimer, [cancelTimer]);

  const flush = (value: string) => {
    if (composing.current) return;
    cancelTimer();
    setSearch(value.trim());
  };

  const change = (value: string) => {
    cancelTimer();
    draft.set(value);
    if (composing.current) return;
    const term = value.trim();
    if (!term || delay === 0) setSearch(term);
    else if (term !== search) timer.current = window.setTimeout(() => setSearch(term), delay);
  };

  const clear = useCallback(() => {
    cancelTimer();
    composing.current = false;
    draft.set("");
    setSearch("");
  }, [cancelTimer, draft]);

  return {
    getDraft: draft.get,
    subscribeDraft: draft.subscribe,
    search,
    change,
    clear,
    flush,
    isComposing: () => composing.current,
    startComposition: () => {
      composing.current = true;
      cancelTimer();
    },
    endComposition: (value: string) => {
      composing.current = false;
      draft.set(value);
      flush(value);
    },
  };
};

export type LiveSearchController = ReturnType<typeof useLiveSearchController>;

export const useLiveSearchDraft = ({ subscribeDraft, getDraft }: LiveSearchController) =>
  useSyncExternalStore(subscribeDraft, getDraft, getDraft);

export const useLiveSearch = (delay: number) => {
  const controller = useLiveSearchController(delay);
  const draft = useLiveSearchDraft(controller);
  return { ...controller, draft };
};
