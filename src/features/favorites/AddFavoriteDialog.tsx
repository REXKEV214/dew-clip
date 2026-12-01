import { invoke } from "@tauri-apps/api/core";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import AppModal from "../../shared/components/AppModal";
import { entryKey } from "../../shared/lib/clipboardTypes";
import { errorToText, formatError } from "../../shared/lib/errorMessage";
import type { ModalHandoff } from "../../shared/lib/nativeMenu";
import type { ClipboardEntry, Translate } from "../../shared/types";
import { FavoriteEditorPreview } from "./FavoriteEditorPreview";
import { FavoriteFields, useFavoriteFields } from "./FavoriteFields";
import { normalizeTitle } from "./favoriteTags";

interface SourceSummary {
  content_type: string;
  text: string;
  paths: string[];
}

interface ExistingFavorite {
  id: number;
  created_at: number;
  title: string;
  tags: string[];
}

interface PreparedFavorite {
  version: {
    source_fingerprint: string;
    existing: ExistingFavorite | null;
  };
  tags: string[];
  source: SourceSummary;
}

interface SavedFavorite {
  updated_existing: boolean;
  tags_truncated: boolean;
}

type Preflight =
  | { status: "loading" }
  | { status: "failed"; message: string }
  | { status: "ready"; prepared: PreparedFavorite; changed?: boolean; refreshError?: string };

export function favoriteFailureMessage(error: unknown, t: Translate) {
  const detail = errorToText(error);
  for (const code of ["favorite_too_large", "file_missing", "favorite_entry_missing"]) {
    if (detail.includes(code)) return t(code);
  }
  return t("save_failed") + formatError(error, t);
}

export function favoriteSaveRequest(
  source: ReturnType<typeof entryKey>, version: PreparedFavorite["version"], title: string, tags: string[],
) {
  return { ...source, title, tags, version, updateExisting: version.existing !== null };
}

export function favoriteSuccessMessages(saved: SavedFavorite, t: Translate) {
  return {
    saved: t(saved.updated_existing ? "update_favorite_ok" : "add_favorite_ok"),
    warning: saved.tags_truncated ? t("favorite_tags_truncated") : null,
  };
}

function initialSummary(entry: ClipboardEntry): SourceSummary {
  const media = ["image", "video", "file"].includes(entry.content_type);
  return {
    content_type: entry.content_type,
    text: media ? "" : entry.preview,
    paths: media ? entry.content.split("\n").map((path) => path.trim()).filter(Boolean) : [],
  };
}

export function AddFavoriteFields({
  t, prepared, changed, saving, refreshError, pushToast, onSave, onClose,
}: {
  t: Translate;
  prepared: PreparedFavorite;
  changed?: boolean;
  saving: boolean;
  refreshError?: string;
  pushToast: (message: string, duration?: number) => void;
  onSave: (title: string, tags: string[]) => void;
  onClose: () => void;
}) {
  const existing = prepared.version.existing;
  const fields = useFavoriteFields(existing?.title ?? "", existing?.tags ?? [], prepared.tags, t, pushToast);
  const lastFocus = useRef<HTMLElement | null>(null);
  const editor = useRef<HTMLDivElement>(null);
  const submit = () => {
    if (saving || refreshError) return;
    const tags = fields.commitDraft();
    if (!tags) return;
    const active = document.activeElement;
    lastFocus.current = active instanceof HTMLElement && editor.current?.contains(active) ? active : null;
    onSave(normalizeTitle(fields.title), tags);
  };
  const submitRef = useRef(submit);
  submitRef.current = submit;

  useEffect(() => {
    const panel = editor.current?.closest('[aria-modal="true"]');
    if (!panel) return;
    const handleSaveShortcut = (event: Event) => {
      if (!(event instanceof KeyboardEvent) || event.isComposing || event.keyCode === 229) return;
      if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) {
        event.preventDefault();
        submitRef.current();
      }
    };
    panel.addEventListener("keydown", handleSaveShortcut, true);
    return () => panel.removeEventListener("keydown", handleSaveShortcut, true);
  }, []);

  useLayoutEffect(() => {
    if (!saving && lastFocus.current?.isConnected) {
      lastFocus.current.focus({ preventScroll: true });
      lastFocus.current = null;
    }
  }, [saving]);

  return (
    <div ref={editor} className="add-favorite-fields" aria-busy={saving}>
      {existing && <p className="modal-message">{t("favorites_existing_hint")}</p>}
      {changed && (
        <div className="modal-message" role="status">
          <div>{t("favorite_changed")}</div>
          {existing && (
            <div>
              {t("favorites_current_values").replace(/\{(title|tags)\}/g, (_, field) =>
                (field === "title" ? existing.title : existing.tags.join(", ")) || "—")}
            </div>
          )}
        </div>
      )}
      {refreshError && <p className="modal-message" role="alert">{refreshError}</p>}
      <FavoriteFields
        fields={fields}
        t={t}
        disabled={saving}
        autoFocus
        inDialog
        onTitleEnter={submit}
        onEmptyTagEnter={submit}
      />
      <div className="modal-actions">
        <button type="button" className="glass-button is-compact" disabled={saving} onClick={onClose}>
          {t("cancel")}
        </button>
        <button type="button" className="glass-button is-compact is-primary" disabled={saving || Boolean(refreshError)} onClick={submit}>
          {t(saving ? "favorites_saving" : existing ? "save" : "favorites_add")}
        </button>
      </div>
    </div>
  );
}

export default function AddFavoriteDialog({
  entry, heading, handoff, t, pushToast, onClose,
}: {
  entry: ClipboardEntry;
  heading: string;
  handoff?: ModalHandoff;
  t: Translate;
  pushToast: (message: string, duration?: number) => void;
  onClose: () => void;
}) {
  const [preflight, setPreflight] = useState<Preflight>({ status: "loading" });
  const [saving, setSaving] = useState(false);
  const busy = useRef(false);
  const { id, createdAt } = entryKey(entry);

  useEffect(() => {
    let active = true;
    invoke<PreparedFavorite>("prepare_favorite_from_entry", { id, createdAt }).then(
      (prepared) => {
        if (active) setPreflight({ status: "ready", prepared });
      },
      (error) => {
        if (active) setPreflight({ status: "failed", message: errorToText(error) });
      },
    );
    return () => { active = false; };
  }, [id, createdAt]);

  const close = () => {
    if (!busy.current) onClose();
  };

  const submit = async (title: string, tags: string[]) => {
    if (busy.current || preflight.status !== "ready" || preflight.refreshError) return;
    busy.current = true;
    setSaving(true);
    const { version } = preflight.prepared;
    const source = { id, createdAt };
    try {
      const saved = await invoke<SavedFavorite>("add_favorite_from_entry", favoriteSaveRequest(source, version, title, tags));
      onClose();
      const messages = favoriteSuccessMessages(saved, t);
      pushToast(messages.saved);
      if (messages.warning) pushToast(messages.warning, 3000);
    } catch (error) {
      const code = errorToText(error).replace(/^\[validation\]\s*/, "");
      if (code !== "favorite_changed") {
        pushToast(favoriteFailureMessage(error, t), 3000);
        return;
      }
      try {
        const prepared = await invoke<PreparedFavorite>("prepare_favorite_from_entry", source);
        setPreflight({ status: "ready", prepared, changed: true });
      } catch (refreshError) {
        setPreflight({ ...preflight, refreshError: errorToText(refreshError) || "favorite_changed" });
      }
    } finally {
      busy.current = false;
      setSaving(false);
    }
  };

  const source = preflight.status === "ready" ? preflight.prepared.source : initialSummary(entry);

  return (
    <AppModal
      open
      ariaLabel={heading}
      onClose={close}
      onBlurGuardResult={handoff ? () => handoff.release() : undefined}
      closeOnOverlayClick={!saving}
      closeOnEscape
      panelClassName="modal-panel glass-popover add-favorite-dialog"
    >
      <div className="modal-title">{heading}</div>
      <div className="add-favorite-summary">
        {source.paths.length > 0 ? (
          <FavoriteEditorPreview item={{ ...source, created_at: createdAt }} editing={false} t={t} />
        ) : (
          <p className={source.content_type === "code" ? "is-code" : undefined}>{source.text}</p>
        )}
      </div>
      {preflight.status === "ready" ? (
        <AddFavoriteFields
          t={t} prepared={preflight.prepared} changed={preflight.changed} saving={saving}
          refreshError={preflight.refreshError ? favoriteFailureMessage(preflight.refreshError, t) : undefined}
          pushToast={pushToast} onSave={submit} onClose={close}
        />
      ) : (
        <>
          <p className="modal-message" tabIndex={-1} data-autofocus role={preflight.status === "failed" ? "alert" : "status"}>
            {preflight.status === "failed" ? favoriteFailureMessage(preflight.message, t) : t("loading")}
          </p>
          <div className="modal-actions">
            <button type="button" className="glass-button is-compact" onClick={close}>{t("cancel")}</button>
          </div>
        </>
      )}
    </AppModal>
  );
}
