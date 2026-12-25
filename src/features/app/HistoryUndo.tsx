import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { NativeMenuItem } from "../../shared/lib/nativeMenu";
import { isTauriRuntime } from "../../shared/lib/tauriRuntime";
import type { Translate } from "../../shared/types";

export interface PendingHistoryDeletion {
  undoId: number;
  count: number;
  expiresAt: number;
}

const UNDO_MS = 60_000;
const NOTICE_MS = 10_000;

export function canUndoDeletion(pending: PendingHistoryDeletion | null, now: number): pending is PendingHistoryDeletion {
  return pending !== null && pending.expiresAt > now && pending.expiresAt - now <= UNDO_MS;
}

export function undoMenuItems(
  t: Translate, pending: PendingHistoryDeletion | null, undo: (id: number) => void,
): NativeMenuItem[] {
  if (!canUndoDeletion(pending, Date.now())) return [];
  return [{ text: t("history_undo_delete"), action: () => undo(pending.undoId) }, { separator: true }];
}

export function useHistoryUndo(t: Translate, pushToast: (message: string) => void, historyEmpty: boolean) {
  const [pending, setPending] = useState<PendingHistoryDeletion | null>(null);
  const [notice, setNotice] = useState<PendingHistoryDeletion | null>(null);
  const revision = useRef(0);
  const undoing = useRef(false);

  const recordDeletion = useCallback((deleted: PendingHistoryDeletion | null) => {
    if (!deleted) return;
    revision.current++;
    setPending(deleted);
    setNotice(deleted);
  }, []);

  const reload = useCallback(async () => {
    if (!isTauriRuntime()) return;
    const request = ++revision.current;
    try {
      const latest = await invoke<PendingHistoryDeletion | null>("get_pending_history_deletion");
      if (request === revision.current) setPending(latest);
    } catch (error) {
      console.error("Could not read pending deletion", error);
    }
  }, []);

  useEffect(() => {
    void reload();
  }, [reload]);

  useEffect(() => {
    if (!notice) return;
    const timer = window.setTimeout(() => setNotice(null), NOTICE_MS);
    return () => window.clearTimeout(timer);
  }, [notice]);

  useEffect(() => {
    if (!pending) return;
    const expire = () => {
      setNotice(null);
      setPending(null);
      void reload();
    };
    const timer = window.setTimeout(expire, Math.max(0, pending.expiresAt - Date.now()));
    const check = () => {
      if (!canUndoDeletion(pending, Date.now())) expire();
    };
    document.addEventListener("visibilitychange", check);
    return () => {
      window.clearTimeout(timer);
      document.removeEventListener("visibilitychange", check);
    };
  }, [pending, reload]);

  const undo = useCallback(async (undoId?: number) => {
    if (undoing.current) return;
    undoing.current = true;
    const request = ++revision.current;
    try {
      const restored = await invoke<{ count: number; next: PendingHistoryDeletion | null }>(
        "undo_history_deletion", { undoId },
      );
      pushToast(t(restored.count === 1 ? "history_restored_one" : "history_restored")
        .replace("{count}", String(restored.count)));
      if (request !== revision.current) return;
      setNotice(null);
      setPending(restored.next);
    } catch (error) {
      const expired = String(error).includes("undo_expired");
      pushToast(t(expired ? "history_undo_expired" : "history_undo_failed"));
      if (request !== revision.current) return;
      if (expired) setNotice(null);
      void reload();
    } finally {
      undoing.current = false;
    }
  }, [pushToast, reload, t]);

  const undoLatest = useCallback(() => {
    if (!canUndoDeletion(pending, Date.now())) return false;
    void undo();
    return true;
  }, [pending, undo]);

  const menuItems = useCallback(() => undoMenuItems(t, pending, undo), [pending, t, undo]);
  // 空列表没有卡片右键菜单，重启后也要保留鼠标撤销入口。
  return { notice: historyEmpty ? pending : notice, recordDeletion, undo, undoLatest, menuItems };
}

export default function HistoryUndo({ t, deletion, onUndo }: {
  t: Translate;
  deletion: PendingHistoryDeletion;
  onUndo: (id: number) => void;
}) {
  return (
    <div className="history-undo" role="status">
      <span>{t(deletion.count === 1 ? "history_deleted_one" : "history_deleted").replace("{count}", String(deletion.count))}</span>
      <button type="button" className="link-button" onClick={() => onUndo(deletion.undoId)}>
        {t("history_undo")}
      </button>
    </div>
  );
}
