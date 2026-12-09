import { useMemo, useRef, useState, type ChangeEvent, type KeyboardEvent } from "react";
import { X } from "lucide-react";
import type { Translate } from "../../shared/types";
import { appendTag, MAX_TAGS_PER_ITEM, MAX_TITLE_LENGTH, splitTagDraft } from "./favoriteTags";

/** 组字时 Return、逗号和 Escape 由输入法处理。 */
export const composing = (event: KeyboardEvent) => event.nativeEvent.isComposing || event.keyCode === 229;

export function useFavoriteFields(
  initialTitle: string,
  initialTags: string[],
  existingTags: string[],
  t: Translate,
  pushToast: (message: string, duration?: number) => void,
) {
  const [title, setTitle] = useState(initialTitle);
  const [tags, setTags] = useState(initialTags);
  const [tagDraft, setTagDraft] = useState("");
  const tagInputRef = useRef<HTMLInputElement>(null);
  const atLimit = tags.length >= MAX_TAGS_PER_ITEM;
  const suggestions = useMemo(() => {
    const chosen = new Set(tags.map((tag) => tag.toLowerCase()));
    return existingTags.filter((tag) => !chosen.has(tag.toLowerCase()));
  }, [existingTags, tags]);

  const addTags = (values: string[]): string[] | null => {
    let next = tags;
    for (const value of values) {
      const result = appendTag(next, value, existingTags);
      if (result.status === "limit") {
        pushToast(t("favorites_tag_limit"), 2000);
        setTags(next);
        return null;
      }
      next = result.next;
    }
    setTags(next);
    return next;
  };

  const commitDraft = (): string[] | null => {
    if (!tagDraft.trim()) return tags;
    const next = addTags([tagDraft]);
    if (next) setTagDraft("");
    return next;
  };

  const handleTagChange = (event: ChangeEvent<HTMLInputElement>) => {
    const value = event.target.value;
    if ((event.nativeEvent as InputEvent).isComposing) {
      setTagDraft(value);
      return;
    }
    const { complete, rest } = splitTagDraft(value);
    if (complete.length === 0) {
      setTagDraft(value);
      return;
    }
    if (addTags(complete)) setTagDraft(rest);
  };

  return { title, setTitle, tags, setTags, tagDraft, tagInputRef, atLimit, suggestions, addTags, commitDraft, handleTagChange };
}

export function FavoriteFields({
  fields, t, disabled, autoFocus, inDialog = false, onTitleEnter, onEmptyTagEnter,
}: {
  fields: ReturnType<typeof useFavoriteFields>;
  t: Translate;
  disabled: boolean;
  autoFocus: boolean;
  inDialog?: boolean;
  onTitleEnter: () => void;
  onEmptyTagEnter: () => void;
}) {
  const { title, setTitle, tags, setTags, tagDraft, tagInputRef, atLimit, suggestions, addTags, commitDraft, handleTagChange } = fields;

  const handleTagKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (composing(event) || event.metaKey || event.ctrlKey) return;
    if (event.key === "Enter" || event.key === "," || event.key === "，") {
      event.preventDefault();
      if (tagDraft.trim()) commitDraft();
      else if (event.key === "Enter") onEmptyTagEnter();
      return;
    }
    if (event.key === "Backspace" && tagDraft === "" && tags.length > 0) {
      event.preventDefault();
      setTags(tags.slice(0, -1));
    }
  };

  const tagInput = (
    <input
      ref={tagInputRef}
      type="text"
      className="favorite-tag-input"
      placeholder={tags.length === 0 ? t("favorites_tags_placeholder") : t("favorites_tags_placeholder_more")}
      aria-label={t("favorites_tags_label")}
      value={tagDraft}
      disabled={disabled || (!inDialog && atLimit)}
      onChange={handleTagChange}
      onKeyDown={handleTagKeyDown}
    />
  );

  return (
    <>
      <input
        type="text"
        autoFocus={autoFocus}
        data-autofocus={inDialog ? "" : undefined}
        className="glass-field favorite-title-input"
        placeholder={t("favorites_title_placeholder")}
        aria-label={t("favorites_title_label")}
        maxLength={MAX_TITLE_LENGTH}
        value={title}
        disabled={disabled}
        onChange={(event) => setTitle(event.target.value)}
        onKeyDown={(event) => {
          if (composing(event) || event.key !== "Enter" || event.metaKey || event.ctrlKey) return;
          event.preventDefault();
          onTitleEnter();
        }}
      />

      <div className="favorite-tag-box" onClick={() => tagInputRef.current?.focus()}>
        {inDialog && tagInput}
        {tags.map((tag) => (
          <span key={tag} className="favorite-tag-chip" title={tag}>
            <span className="favorite-tag-chip-text">{tag}</span>
            <button
              type="button"
              className="favorite-tag-chip-remove"
              aria-label={t("favorites_tag_remove").replace("{tag}", () => tag)}
              disabled={disabled}
              onClick={(event) => {
                event.stopPropagation();
                setTags((current) => current.filter((value) => value !== tag));
              }}
            >
              <X size={10} />
            </button>
          </span>
        ))}
        {!inDialog && tagInput}
      </div>

      {suggestions.length > 0 && (
        <div className="favorite-tag-suggestions" role="group" aria-label={t("favorites_tags_existing")}>
          {suggestions.map((tag) => (
            <button
              key={tag}
              type="button"
              className="favorite-tag-suggestion"
              title={tag}
              aria-label={t("favorites_tag_add").replace("{tag}", () => tag)}
              disabled={disabled || atLimit}
              onClick={() => addTags([tag])}
            >
              + {tag}
            </button>
          ))}
        </div>
      )}
    </>
  );
}
