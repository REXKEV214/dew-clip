import { useCallback, useEffect, useImperativeHandle, useRef, useState, type Ref } from "react";
import { invoke } from "@tauri-apps/api/core";
import { ArrowDown } from "lucide-react";
import type { ClipboardEntry, Translate } from "../../shared/types";
import { entryKey } from "../../shared/lib/clipboardTypes";
import { readClipboardText, textPasteRequest } from "../../shared/lib/clipboardText";
import { useSubmission } from "../../shared/hooks/useSubmission";
import { startWindowDrag } from "../../shared/lib/windowDrag";
import { withNativeDialog } from "../../shared/lib/focus";
import { translationErrorMessage, type TranslationConfig } from "./config";
import { detectDirection, type TranslateDirection, type TranslateLanguage } from "./direction";
import type { UnsavedChangesHandle } from "../app/useWindowClose";
import type { PasteCallbacks } from "../app/usePasteActions";
import { JoinLinesButton, useJoinLines } from "../edit/JoinLinesButton";

interface TranslatePanelProps extends PasteCallbacks {
  ref?: Ref<UnsavedChangesHandle>;
  t: Translate;
  entry: ClipboardEntry;
  config: TranslationConfig;
  deleteAfterPaste: boolean;
  moveToTopAfterPaste: boolean;
  pushToast: (message: string, duration?: number) => void;
  onClose: () => void;
}

const languageName = (t: Translate, language: TranslateLanguage) =>
  t(language === "en" ? "translate_lang_en" : "translate_lang_zh");

export const loadTranslationSource = (id: number, createdAt: number) =>
  readClipboardText({ id, createdAt });

export const hasEditedTranslation = (source: string | null, initialSource: string | null,
  result: string, translated: string, busy: boolean) =>
  (source !== null && source !== initialSource) || (!busy && result !== translated);

export function useTranslation(t: Translate, provider: TranslationConfig["provider"], openaiModel: string) {
  const [result, setResult] = useState("");
  const [direction, setDirection] = useState<TranslateDirection | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const lastTranslatedResult = useRef("");
  // Only the latest request may fill in 译文.
  const requestRef = useRef(0);
  const providerBadge = provider === "apple" ? t("translate_badge_apple")
    : provider === "openai" && openaiModel ? `OpenAI · ${openaiModel}`
    : t(`translate_provider_${provider}`);

  const run = useCallback(
    async (text: string) => {
      if (!text.trim()) return;
      const request = ++requestRef.current;
      const next = detectDirection(text);
      setDirection(next);
      setBusy(true);
      setError(null);
      const translate = () => invoke<string>("translate_text", { text, ...next });
      try {
        const needsDownload = provider === "apple"
          && await invoke<string>("translation_status", { ...next }) === "download";
        const translated = needsDownload ? await withNativeDialog(translate, "translate") : await translate();
        if (request === requestRef.current) {
          lastTranslatedResult.current = translated;
          setResult(translated);
        }
      } catch (failure) {
        if (request === requestRef.current) {
          lastTranslatedResult.current = "";
          setResult("");
          setError(translationErrorMessage(t, failure));
        }
      } finally {
        if (request === requestRef.current) setBusy(false);
      }
    },
    [provider, t]
  );
  useEffect(() => () => { requestRef.current += 1; }, []);
  return { providerBadge, direction, result, setResult, busy, error, run, translated: lastTranslatedResult.current };
}

export default function TranslatePanel(props: TranslatePanelProps) {
  const { t, entry, config, pushToast, onClose } = props;
  const [initialSource, setInitialSource] = useState<string | null>(null);
  const { id, createdAt } = entryKey(entry);
  const translation = useTranslation(t, config.provider, config.openaiModel);
  const { run } = translation;
  const runOnOpen = useRef(run);
  runOnOpen.current = run;
  const loadFailure = useRef({ t, pushToast, onClose });
  loadFailure.current = { t, pushToast, onClose };

  useEffect(() => {
    let alive = true;
    // The list holds a shortened copy of long entries.
    loadTranslationSource(id, createdAt)
      .then((full) => {
        if (!alive) return;
        setInitialSource(full);
        void runOnOpen.current(full);
      })
      .catch((error) => {
        if (!alive) return;
        console.error("Full content failed to load", error);
        const { t, pushToast, onClose } = loadFailure.current;
        pushToast(t("content_load_failed"), 3000);
        onClose();
      });
    return () => { alive = false; };
  }, [id, createdAt]);

  return <TranslateForm {...props} initialSource={initialSource} translation={translation} />;
}

export function TranslateForm({
  ref, t, entry, deleteAfterPaste, moveToTopAfterPaste, pushToast, afterPaste, onPasteFailed, onClose, initialSource, translation,
}: Omit<TranslatePanelProps, "config"> & { initialSource: string | null; translation: ReturnType<typeof useTranslation> }) {
  const { providerBadge, direction, result, setResult, busy, error, run, translated } = translation;
  const lines = useJoinLines(initialSource);
  const source = lines.text;
  useImperativeHandle(ref, () => ({
    hasUnsavedChanges: () => hasEditedTranslation(lines.manualText, initialSource, result, translated, busy),
  }));

  const pasteText = (text: string) =>
    invoke("paste_text", textPasteRequest(text, { entry, deleteAfterPaste, moveToTopAfterPaste }))
      .then(afterPaste)
      .catch(onPasteFailed)
      .finally(onClose);

  const { submitting, submit } = useSubmission();
  const sourceDisabled = submitting || !source?.trim();
  const resultDisabled = submitting || busy || !result.trim();

  return (
    <div className="side-panel-body">
      <div className="panel-title" onMouseDown={startWindowDrag}>
        <h2>{t("translate_title")}</h2>
        <span className="translate-provider-badge" title={providerBadge}>{providerBadge}</span>
      </div>
      <div className="translate-body">
        <div className="translate-label">
          <label htmlFor="translation-source">{t("translate_source")}</label>
          {direction && <span className="translate-lang">{languageName(t, direction.source)}</span>}
          <JoinLinesButton t={t} lines={lines} disabled={submitting} />
        </div>
        <textarea
          id="translation-source"
          className="glass-field edit-textarea translate-textarea"
          value={source ?? ""}
          disabled={source === null || submitting}
          spellCheck={false}
          onChange={(event) => lines.change(event.target.value)}
        />
        <div className="translate-run">
          <button
            type="button"
            className="glass-button is-compact"
            disabled={sourceDisabled || busy}
            onClick={() => void run(source ?? "")}
          >
            <ArrowDown size={13} />
            {busy ? t("translate_running") : t("translate_run")}
          </button>
        </div>
        <label className="translate-label">
          <span>{t("translate_target")}</span>
          {direction && <span className="translate-lang">{languageName(t, direction.target)}</span>}
        </label>
        <textarea
          className={`glass-field edit-textarea translate-textarea${error ? " has-error" : ""}`}
          value={busy ? "" : result}
          placeholder={busy ? t("translate_running") : error ?? ""}
          disabled={busy || submitting}
          spellCheck={false}
          onChange={(event) => setResult(event.target.value)}
        />
      </div>
      <div className="panel-actions translate-actions">
        <button type="button" className="glass-button is-primary" disabled={resultDisabled} onClick={() => void submit(() => pasteText(result))}>
          {t("translate_paste_result")}
        </button>
        <button type="button" className="glass-button" disabled={sourceDisabled} onClick={() => void submit(() => pasteText(source ?? ""))}>
          {t("translate_paste_source")}
        </button>
        <button
          type="button"
          className="glass-button"
          disabled={resultDisabled}
          onClick={() => void submit(() =>
            invoke("add_manual_item", { content: result, contentType: "text", tags: [] })
              .then(() => {
                pushToast(t("edit_saved_as"));
                onClose();
              })
              .catch((failure) => pushToast(t("save_failed") + String(failure), 3000))
          )}
        >
          {t("translate_save_result")}
        </button>
      </div>
    </div>
  );
}
