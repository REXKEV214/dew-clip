import { useEffect, useId, useRef, type CSSProperties, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { acquireBlurGuard, releaseBlurGuardWithRetry } from "../lib/focus";

export interface AppModalProps {
  open: boolean;
  onClose: () => void;
  children: ReactNode;
  theme?: string;
  panelClassName?: string;
  panelStyle?: CSSProperties;
  overlayClassName?: string;
  closeOnOverlayClick?: boolean;
  closeOnEscape?: boolean;
  ariaLabel?: string;
  onBlurGuardResult?: (acquired: boolean) => void | Promise<void>;
}

const FOCUSABLE_SELECTOR = [
  "button:not([disabled])",
  "[href]",
  "input:not([disabled])",
  "select:not([disabled])",
  "textarea:not([disabled])",
  "[tabindex]:not([tabindex='-1'])"
].join(",");

interface BlurGuardLease {
  owner: string;
  acquired: Promise<boolean>;
  releasing?: Promise<void>;
}

const acquisitionResult = (acquisition: Promise<void>) => acquisition.then(() => true, () => false);

const AppModal = ({
  open,
  onClose,
  children,
  theme,
  panelClassName = "",
  panelStyle,
  overlayClassName = "",
  closeOnOverlayClick = true,
  closeOnEscape = closeOnOverlayClick,
  ariaLabel = "Dialog",
  onBlurGuardResult,
}: AppModalProps) => {
  const modalId = useId();
  const panelRef = useRef<HTMLDivElement | null>(null);
  const blurGuard = useRef<{ generation: number; lease?: BlurGuardLease }>({ generation: 0 });
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;
  const onBlurGuardResultRef = useRef(onBlurGuardResult);
  onBlurGuardResultRef.current = onBlurGuardResult;

  useEffect(() => {
    if (!open) return;
    const guard = blurGuard.current;
    const generation = ++guard.generation;
    const owner = `app-modal:${modalId}:${generation}`;
    // Strict Mode can set up the same open modal twice.
    const lease = guard.lease ??= { owner, acquired: acquisitionResult(acquireBlurGuard(owner)) };
    if (lease.releasing) {
      // A reopen waits for the old release before using this owner again.
      lease.acquired = acquisitionResult(lease.releasing.catch(() => {}).then(() => acquireBlurGuard(lease.owner)));
      lease.releasing = undefined;
    }
    const report = (result: boolean) => onBlurGuardResultRef.current?.(result);
    const reported = lease.acquired.then((result) => {
      if (guard.generation === generation) return report(result);
    });
    void reported.catch(() => {});
    return () => {
      void reported.catch(async () => {
        if (guard.generation === generation) await report(await lease.acquired);
      }).finally(async () => {
        if (guard.generation === generation) {
          lease.releasing = releaseBlurGuardWithRetry(lease.owner);
          await lease.releasing;
          if (guard.generation === generation) guard.lease = undefined;
        }
      }).catch(() => {});
    };
  }, [modalId, open]);

  useEffect(() => {
    if (!open) return;

    const previouslyFocused = document.activeElement instanceof HTMLElement
      ? document.activeElement
      : null;
    const focusInitialControl = requestAnimationFrame(() => {
      const panel = panelRef.current;
      if (!panel) return;
      const autofocusTarget = panel.querySelector<HTMLElement>("[autofocus], [data-autofocus]");
      const firstFocusable = panel.querySelector<HTMLElement>(FOCUSABLE_SELECTOR);
      (autofocusTarget || firstFocusable || panel).focus({ preventScroll: true });
    });

    const handleKeyDown = (event: KeyboardEvent) => {
      const panel = panelRef.current;
      if (!panel) return;

      if (event.key === "Escape" && closeOnEscape) {
        if (event.isComposing || event.keyCode === 229) return;
        event.preventDefault();
        event.stopPropagation();
        onCloseRef.current();
        return;
      }

      if (event.key !== "Tab") return;
      const focusable = Array.from(panel.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR))
        .filter((element) => element.offsetParent !== null);
      if (focusable.length === 0) {
        event.preventDefault();
        panel.focus({ preventScroll: true });
        return;
      }

      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      if (event.shiftKey && document.activeElement === first) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && document.activeElement === last) {
        event.preventDefault();
        first.focus();
      }
    };

    document.addEventListener("keydown", handleKeyDown, true);
    return () => {
      cancelAnimationFrame(focusInitialControl);
      document.removeEventListener("keydown", handleKeyDown, true);
      if (previouslyFocused?.isConnected) {
        previouslyFocused.focus({ preventScroll: true });
      }
    };
  }, [closeOnEscape, open]);

  if (!open || typeof document === "undefined") return null;

  const themeClass = theme ? `theme-${theme}` : "";
  // Every dialog needs the panel surface; callers only add to it.
  const panelClasses = [...new Set(["modal-panel", "glass-popover", ...panelClassName.split(/\s+/), themeClass])]
    .filter(Boolean).join(" ");
  const overlayClasses = ["modal-overlay", overlayClassName].filter(Boolean).join(" ");

  return createPortal(
    <div
      className={overlayClasses}
      onClick={closeOnOverlayClick ? onClose : undefined}
    >
      <div
        ref={panelRef}
        className={panelClasses}
        style={panelStyle}
        onClick={(e) => e.stopPropagation()}
        role="dialog"
        aria-modal="true"
        aria-label={ariaLabel}
        tabIndex={-1}
      >
        {children}
      </div>
    </div>,
    document.body
  );
};

export default AppModal;
