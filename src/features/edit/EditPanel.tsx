import { useEffect, useImperativeHandle, useLayoutEffect, useRef, useState, type Ref } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { ClipboardEntry, Translate } from "../../shared/types";
import { readClipboardText, textPasteRequest } from "../../shared/lib/clipboardText";
import { entryKey } from "../../shared/lib/clipboardTypes";
import { useSubmission } from "../../shared/hooks/useSubmission";
import { startWindowDrag } from "../../shared/lib/windowDrag";
import { hasOpenDialog } from "../app/useKeyboard";
import type { PasteCallbacks } from "../app/usePasteActions";
import type { UnsavedChangesHandle } from "../app/useWindowClose";
import { JoinLinesButton, useJoinLines } from "./JoinLinesButton";

export interface EditPanelHandle extends UnsavedChangesHandle {
  deferCollapse: () => boolean;
}

interface EditPanelProps extends PasteCallbacks {
  ref?: Ref<EditPanelHandle>;
  t: Translate;
  entry: ClipboardEntry;
  deleteAfterPaste: boolean;
  moveToTopAfterPaste: boolean;
  pushToast: (message: string, duration?: number) => void;
  onRestore: () => Promise<void>;
  onClose: () => void;
  isComposing: () => boolean;
}

export const hasEditedClipboardText = (text: string | null, initialText: string | null) =>
  text !== null && text !== initialText;

export default function EditPanel(props: EditPanelProps) {
  const [initialText, setInitialText] = useState<string | null>(null);
  const { id, createdAt } = entryKey(props.entry);
  const current = useRef(props);
  current.current = props;

  useEffect(() => {
    let alive = true;
    readClipboardText({ id, createdAt })
      .then(full => {
        if (alive) setInitialText(full);
      })
      .catch(error => {
        if (!alive) return;
        console.error("Full content failed to load", error);
        const { t, pushToast, onClose } = current.current;
        pushToast(t("content_load_failed"), 3000);
        onClose();
      });
    return () => { alive = false; };
  }, [id, createdAt]);

  return <EditForm {...props} initialText={initialText} />;
}

/** 富文本按纯文本编辑，只有保存时才关联原记录。 */
export function EditForm({
  ref, t, entry, initialText, deleteAfterPaste, moveToTopAfterPaste, pushToast, afterPaste, onPasteFailed,
  onRestore, onClose, isComposing,
}: EditPanelProps & { initialText: string | null }) {
  const field = useRef<HTMLTextAreaElement>(null);
  const lines = useJoinLines(initialText);
  const { text } = lines;
  const saved = useRef<string | null>(null);
  const pasteInFlight = useRef<{ collapsed: boolean } | null>(null);
  const { submitting, submit } = useSubmission();
  const disabled = submitting || !text?.trim();

  useImperativeHandle(ref, () => ({
    hasUnsavedChanges: () => text !== saved.current && hasEditedClipboardText(lines.manualText, saved.current ?? initialText),
    // 原生窗口先收起侧栏，再向目标应用发按键。等粘贴结果回来才能丢弃草稿。
    deferCollapse() {
      if (!pasteInFlight.current) return false;
      pasteInFlight.current.collapsed = true;
      return true;
    },
  }));

  useLayoutEffect(() => {
    const input = field.current;
    if (!input || initialText === null) return;
    const focus = () => {
      if (!document.hasFocus() || hasOpenDialog()) return;
      input.focus({ preventScroll: true });
      input.setSelectionRange(0, 0);
      input.scrollTop = input.scrollLeft = 0;
    };
    if (document.hasFocus()) focus();
    else window.addEventListener("focus", focus, { once: true });
    return () => window.removeEventListener("focus", focus);
  }, [initialText]);

  const fail = (error: unknown) => pushToast(t("save_failed") + String(error), 3000);
  const save = async () => {
    if (text === null) return;
    await invoke("update_item_content", { ...entryKey(entry), newContent: text });
    saved.current = text;
  };
  const paste = async (saveFirst: boolean) => {
    if (text === null) return;
    if (saveFirst) {
      try {
        await save();
      } catch (error) {
        fail(error);
        return;
      }
    }
    const pending = { collapsed: false };
    pasteInFlight.current = pending;
    try {
      const history = saveFirst ? { entry, deleteAfterPaste, moveToTopAfterPaste } : undefined;
      await invoke("paste_text", textPasteRequest(text, history));
    } catch (error) {
      if (pending.collapsed && field.current) await onRestore();
      onPasteFailed(error);
      return;
    } finally {
      pasteInFlight.current = null;
    }
    afterPaste();
    if (field.current) onClose();
  };
  const pasteOnce = () => void submit(() => paste(false));
  const saveOnly = () => void submit(() => save().then(onClose).catch(fail));

  // 浏览器的保存快捷键已在 window 捕获阶段被拦截，同一层仍能收到 ⌘S。
  useLayoutEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (!event.metaKey || event.ctrlKey || event.altKey || event.shiftKey ||
          event.isComposing || event.keyCode === 229 || isComposing() || hasOpenDialog()) return;
      const key = event.key.toLowerCase();
      if (key !== "enter" && key !== "s") return;
      event.preventDefault();
      if (disabled || event.repeat) return;
      if (key === "enter") pasteOnce();
      else saveOnly();
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  });

  return (
    <div className="side-panel-body">
      <div className="panel-title" onMouseDown={startWindowDrag}>
        <h2>{t("edit_title")}</h2>
        <JoinLinesButton t={t} lines={lines} disabled={submitting} />
      </div>
      <div className="panel-fill">
        <textarea
          ref={field}
          className={`glass-field edit-textarea${entry.content_type === "code" ? " is-code" : ""}`}
          value={text ?? ""}
          disabled={text === null}
          readOnly={submitting}
          spellCheck={false}
          onChange={(event) => lines.change(event.target.value)}
        />
      </div>
      <div className="panel-actions edit-actions">
        <button
          type="button"
          className="glass-button is-primary"
          title={`${t("edit_paste_once")} (⌘↩)`}
          disabled={disabled}
          onClick={pasteOnce}
        >
          {t("edit_paste_once")}
        </button>
        <button type="button" className="glass-button" disabled={disabled} onClick={() => void submit(() => paste(true))}>
          {t("edit_save_and_paste")}
        </button>
        <button type="button" className="glass-button" title={`${t("edit_save")} (⌘S)`} disabled={disabled} onClick={saveOnly}>
          {t("edit_save")}
        </button>
        <button
          type="button"
          className="glass-button"
          disabled={disabled}
          onClick={() => void submit(() => {
            const contentType = entry.content_type === "rich_text" ? "text" : entry.content_type;
            return invoke("add_manual_item", { content: text, contentType, tags: [] })
              .then(() => {
                pushToast(t("edit_saved_as"));
                onClose();
              })
              .catch(fail);
          })}
        >
          {t("edit_save_as")}
        </button>
      </div>
    </div>
  );
}
