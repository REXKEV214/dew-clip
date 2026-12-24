import { useEffect, useMemo, useRef, useState } from "react";
import { Reorder, useDragControls } from "framer-motion";
import { ReorderList } from "../../shared/components/ReorderList";
import { invoke } from "@tauri-apps/api/core";
import { ChevronUp, FileText, GripVertical, Play, Trash2, X } from "lucide-react";
import type { ClipboardEntry, Translate } from "../../shared/types";
import { entryKey, isTextEntry, type EntryKey } from "../../shared/lib/clipboardTypes";
import { useImageThumbnail, useVideoThumbnail } from "../../shared/hooks/useImageThumbnail";
import { showNativeMenu, type NativeMenuItem } from "../../shared/lib/nativeMenu";
import { startWindowDrag } from "../../shared/lib/windowDrag";
import { DEFAULT_CONNECTOR, CONNECTORS, type ConnectorId } from "./joinBatch";
import { selectionCountText } from "./batchSelection";
import { batchPasteCompleted, batchStopMessage, type BatchPasteResult } from "../app/pasteNotices";
import { copyOnlyFailureMessage, type PasteCallbacks } from "../app/usePasteActions";

interface BatchPanelProps extends PasteCallbacks {
  t: Translate;
  items: ClipboardEntry[];
  /** Every entry the list shows is ticked. */
  allVisibleSelected: boolean;
  /** 全选 can act: the list shows entries, and the finished result of the current search and tab. */
  canSelectAll: boolean;
  /** The list has pages not loaded yet (for 「（已加载）」). */
  hasMore: boolean;
  deleting: boolean;
  onPastingChange?: (pasting: boolean) => void;
  onToggleSelectAll: () => void;
  onDeleteSelected: () => void;
  onReorder: (items: ClipboardEntry[]) => void;
  onRemove: (item: ClipboardEntry) => void;
  deleteAfterPaste: boolean;
  moveToTopAfterPaste: boolean;
  onNotice: (message: string) => void;
  onStartSequential: (entries: EntryKey[]) => Promise<void>;
  onClose: () => void;
}

const PUNCTUATION: ConnectorId[] = ["comma", "period", "semicolon", "caesura"];

const fileName = (path: string) => path.split(/[\\/]/).pop() || path;

/** The connector as it will look between two items. */
const connectorGlyph = (connector: ConnectorId) => {
  if (connector === "newline") return "↵";
  if (connector === "space") return "␣";
  return CONNECTORS[connector];
};

const BatchMedia = ({ item }: { item: ClipboardEntry }) => {
  const image = useImageThumbnail(item.content_type === "image" ? item.content : null, item.is_external, item.timestamp,
    item.id < 0 ? entryKey(item) : undefined);
  const video = useVideoThumbnail(item.content_type === "video" ? item.content : null, item.timestamp,
    item.id < 0 ? entryKey(item) : undefined);
  if (item.content_type === "image") {
    return image ? <img className="batch-image" src={image} alt="" draggable={false} /> : null;
  }
  if (item.content_type === "video") {
    return (
      <span className="batch-file">
        <span className="favorite-thumb is-video">
          {video && <img src={video} alt="" draggable={false} />}
          <Play size={12} />
        </span>
        {fileName(item.content)}
      </span>
    );
  }
  return (
    <span className="batch-file">
      <FileText size={18} />
      {fileName(item.content.split("\n")[0] ?? "")}
    </span>
  );
};

const BatchRow = ({
  item,
  t,
  connector,
  onRemove,
  onDragEnd,
}: {
  item: ClipboardEntry;
  t: Translate;
  /** Shown after the item; null after the last one. */
  connector: string | null;
  onRemove: () => void;
  onDragEnd: () => void;
}) => {
  const dragControls = useDragControls();
  return (
    <Reorder.Item value={item} dragListener={false} dragControls={dragControls} onDragEnd={onDragEnd} className="batch-row">
      <div className="batch-item">
        <span
          className="favorite-grip"
          title={t("favorites_drag")}
          onPointerDown={(event) => {
            event.preventDefault();
            dragControls.start(event);
          }}
        >
          <GripVertical size={14} />
        </span>
        <span className="batch-content">
          {isTextEntry(item.content_type) ? (
            <span className="batch-text">{item.preview || item.content}</span>
          ) : (
            <BatchMedia item={item} />
          )}
        </span>
        <button type="button" className="card-action" title={t("batch_remove")} aria-label={t("batch_remove")} onClick={onRemove}>
          <X size={12} />
        </button>
      </div>
      {connector && <div className="batch-connector">{connector}</div>}
    </Reorder.Item>
  );
};

const BatchPanel = ({
  t,
  items,
  allVisibleSelected,
  canSelectAll,
  hasMore,
  deleting,
  onPastingChange,
  onToggleSelectAll,
  onDeleteSelected,
  onReorder,
  onRemove,
  deleteAfterPaste,
  moveToTopAfterPaste,
  afterPaste,
  onPasteFailed,
  onNotice,
  onStartSequential,
  onClose,
}: BatchPanelProps) => {
  const [connector, setConnector] = useState<ConnectorId>(DEFAULT_CONNECTOR);
  const [pasting, setPasting] = useState(false);
  const connectorButton = useRef<HTMLButtonElement | null>(null);
  const [localOrder, setLocalOrder] = useState(items);
  useEffect(() => setLocalOrder(items), [items]);

  const glyph = useMemo(() => connectorGlyph(connector), [connector]);

  const openConnectorMenu = () => {
    const option = (id: ConnectorId, text: string): NativeMenuItem => ({
      text,
      checked: connector === id,
      action: () => setConnector(id),
    });
    const box = connectorButton.current?.getBoundingClientRect();
    // Opens upwards: the button is at the bottom of the window.
    const menuHeight = 3 * 24 + 12;
    void showNativeMenu(
      [
        option("newline", t("batch_connector_newline")),
        option("space", t("batch_connector_space")),
        {
          text: t("batch_connector_punctuation"),
          children: PUNCTUATION.map((id) => option(id, CONNECTORS[id])),
        },
      ],
      box ? { x: box.left, y: Math.max(0, box.top - menuHeight) } : undefined
    );
  };

  const runAction = async (action: "paste" | "copy" | "sequential", confirmedMissing?: string[]) => {
    onPastingChange?.(true);
    setPasting(true);
    try {
      const sources = localOrder.map(entryKey);
      if (action === "sequential") {
        await onStartSequential(sources);
        return;
      }
      const selection = { sources, connector: CONNECTORS[connector] };
      if (action === "copy") {
        await invoke("copy_batch", selection);
        onClose();
        onNotice(t("batch_copied"));
        return;
      }
      const result = await invoke<BatchPasteResult>("paste_batch", {
        ...selection,
        confirmedMissing,
        deleteAfterUse: deleteAfterPaste && !confirmedMissing,
        moveToTop: moveToTopAfterPaste,
      });
      const stopped = batchStopMessage(result, t);
      if (stopped) return onNotice(stopped);
      if (batchPasteCompleted(result)) afterPaste();
      onClose();
    } catch (error) {
      if (action === "copy") onNotice(copyOnlyFailureMessage(error, t));
      else if (action === "sequential") onPasteFailed(error);
      else onPasteFailed(error, (missing) => void runAction("paste", missing));
    } finally {
      onPastingChange?.(false);
      setPasting(false);
    }
  };

  const countText = selectionCountText(t, items.length, hasMore, allVisibleSelected);
  const busy = pasting || deleting;
  const textOnly = localOrder.every((item) => isTextEntry(item.content_type));
  const copyHint = textOnly ? undefined : t("batch_copy_text_only");

  return (
    <div className="side-panel-body">
      <div className="panel-title" onMouseDown={startWindowDrag}>
        <h2>{t("batch_title")}</h2>
        <div className="batch-header-tools">
          <span className="batch-count" title={countText}>
            {countText}
          </span>
          <button
            type="button"
            className="glass-button is-compact"
            disabled={!canSelectAll || busy}
            onClick={onToggleSelectAll}
          >
            {t(allVisibleSelected ? "batch_deselect_all" : "batch_select_all")}
          </button>
        </div>
      </div>
      <div className="panel-fill">
        <div className="batch-preview">
          {localOrder.length === 0 ? (
            <div className="empty-state">
              <p className="empty-hint">{t("batch_empty")}</p>
            </div>
          ) : (
            <ReorderList values={localOrder} onReorder={setLocalOrder} className="batch-list">
              {localOrder.map((item, index) => (
                <BatchRow
                  key={item.id}
                  item={item}
                  t={t}
                  connector={index < localOrder.length - 1 ? glyph : null}
                  onRemove={() => onRemove(item)}
                  onDragEnd={() => onReorder(localOrder)}
                />
              ))}
            </ReorderList>
          )}
        </div>
      </div>
      <div className="panel-actions batch-panel-actions">
        <div className="batch-secondary-actions">
          <button
            type="button"
            className="glass-button batch-sequential-button"
            disabled={localOrder.length === 0 || busy}
            onClick={() => void runAction("sequential")}
          >
            {t("sequential_from_batch")}
          </button>
          <span title={copyHint}>
            <button
              type="button"
              className="glass-button batch-copy-button"
              title={copyHint}
              disabled={!textOnly || localOrder.length === 0 || busy}
              onClick={() => void runAction("copy")}
            >
              {t("batch_copy")}
            </button>
          </span>
        </div>
        <button
          type="button"
          className="glass-button is-danger is-compact batch-delete-button"
          disabled={localOrder.length === 0 || busy}
          onClick={onDeleteSelected}
        >
          <Trash2 size={12} />
          {t("delete")}
        </button>
        <button
          ref={connectorButton}
          type="button"
          className="glass-button"
          disabled={busy}
          onClick={openConnectorMenu}
        >
          {t("batch_connector")}
          <ChevronUp size={13} />
        </button>
        <button
          type="button"
          className="glass-button is-primary"
          disabled={localOrder.length === 0 || busy}
          onClick={() => void runAction("paste")}
        >
          {t("batch_paste_action")}
        </button>
      </div>
    </div>
  );
};

export default BatchPanel;
