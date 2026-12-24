export interface ClipboardEntry {
  id: number;
  /** text / rich_text / code / url / image / video / file */
  content_type: string;
  content: string;
  html_content?: string;
  source_app: string;
  source_app_path?: string;
  /** Display only. Actions and previews still refer to the stored entry. */
  matched_copy?: {
    source_app: string;
    source_app_path?: string | null;
    copied_at: number | null;
  };
  /** Ordering timestamp; mirrors sort_at. */
  timestamp: number;
  /** Immutable first-capture time. */
  created_at?: number;
  last_used_at?: number;
  sort_at?: number;
  preview: string;
  is_pinned: boolean;
  is_external?: boolean;
  pinned_order?: number;
  file_preview_exists?: boolean;
  image_width?: number;
  image_height?: number;
  /** Search results only: an image found by the text in it. */
  ocr_match?: boolean;
  match_excerpt?: { source: "content" | "ocr"; text: string };
}

export interface FavoriteItem {
  id: number;
  content_type: string;
  content: string;
  html_content?: string | null;
  preview: string;
  source_app: string;
  sort_order: number;
  created_at: number;
  /** Absolute paths of a media favorite. */
  paths: string[];
  /** For lookup only, never pasted. Empty when unset. */
  title: string;
  /** For filtering only, never pasted. Empty when unset. */
  tags: string[];
}

export type Locale = "zh" | "en";

export interface ToastItem {
  id: number;
  msg: string;
}

export interface ConfirmDialogState {
  show: boolean;
  title: string;
  message: string;
  danger?: boolean;
  /** The confirm button's text (清空, 恢复, 删除); 确定 when absent. */
  confirmLabel?: string;
  onConfirm: () => void;
  onBlurGuardResult?: () => Promise<void>;
}

export type Translate = (key: string) => string;

export type SidePanelKind = "favorites" | "edit" | "translate" | "batch" | "preview" | "queue";

export type WindowPinMode = "always_on_top" | "normal";
