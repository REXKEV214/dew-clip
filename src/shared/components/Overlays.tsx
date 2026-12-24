import AppModal from "./AppModal";
import type { ConfirmDialogState, ToastItem, Translate } from "../types";

export const ToastContainer = ({ toasts }: { toasts: ToastItem[] }) => (
  <div className="toast-container" role="status">
    {toasts.map((toast) => (
      <div key={toast.id} className="toast glass-popover">{toast.msg}</div>
    ))}
  </div>
);

export const ConfirmDialog = ({
  state,
  confirmLabel,
  cancelLabel,
  onClose,
}: {
  state: ConfirmDialogState;
  confirmLabel: string;
  cancelLabel: string;
  onClose: () => void;
}) => state.show ? (
  // 关闭时卸载弹窗，让清理逻辑继续使用该次打开时的菜单释放回调。
  <AppModal open onClose={onClose} onBlurGuardResult={state.onBlurGuardResult}
    panelClassName="modal-panel glass-popover" ariaLabel={state.title}>
    <h3 className="modal-title">{state.title}</h3>
    <p className="modal-message">{state.message}</p>
    <div className="modal-actions">
      <button type="button" className="glass-button" onClick={onClose}>
        {cancelLabel}
      </button>
      <button
        type="button"
        className={`glass-button ${state.danger ? "is-danger" : "is-primary"}`}
        onClick={state.onConfirm}
      >
        {confirmLabel}
      </button>
    </div>
  </AppModal>
) : null;

export type { Translate };
