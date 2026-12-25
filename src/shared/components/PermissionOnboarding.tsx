import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { Check, MousePointerClick, ShieldCheck } from "lucide-react";
import AppModal from "./AppModal";
import { isTauriRuntime } from "../lib/tauriRuntime";
import { readMacPermission, requestMacAccessibility, type MacPermission } from "../lib/macAccessibility";
import type { Translate } from "../types";

const CHECK_INTERVAL_MS = 1500;

const instructions = {
  accessibility: "onboarding_intro",
  device_control: "permission_device_intro",
  protection_override: "permission_override_intro",
};

/**
 * The liquid-glass dialog of a first start, listing what the app needs. Also
 * comes back when a paste needs a permission that is missing.
 */
export default function PermissionOnboarding({ ready, t, onboardingDone, onDone, pushToast }: {
  ready: boolean;
  t: Translate;
  onboardingDone: boolean;
  onDone: () => void;
  pushToast: (message: string, duration?: number) => void;
}) {
  const [status, setStatus] = useState<MacPermission | null>(null);
  const open = status !== null;
  /** Set while the user is away granting: the window is lowered for that. */
  const authorizing = useRef(false);
  const startup = useRef({ onboardingDone, onDone });
  startup.current = { onboardingDone, onDone };

  useEffect(() => {
    if (!ready || !isTauriRuntime()) return;
    let alive = true;
    const check = (initial: boolean) => {
      readMacPermission().then((current) => {
        if (!alive || (initial && startup.current.onboardingDone)) return;
        if (current.scope === "none") setStatus(current);
        else if (initial) startup.current.onDone();
      }).catch(console.error);
    };
    if (!startup.current.onboardingDone) check(true);
    const subscription = listen("accessibility-permission-required", () => check(false));
    return () => {
      alive = false;
      void subscription.then((off) => off());
    };
  }, [ready]);

  const stopAuthorizing = useCallback(() => {
    if (!authorizing.current) return;
    authorizing.current = false;
    invoke("set_panel_lowered", { lowered: false }).catch(console.error);
  }, []);

  useEffect(() => {
    if (!open) return;
    let alive = true;
    const check = () => {
      readMacPermission()
        .then((current) => {
          if (!alive) return;
          setStatus(current);
          if (authorizing.current && current.scope !== "none") {
            // Back in front of System Settings, showing the result.
            stopAuthorizing();
            invoke("focus_clipboard_window").catch(console.error);
          }
        })
        .catch(console.error);
    };
    const interval = window.setInterval(check, CHECK_INTERVAL_MS);
    return () => {
      alive = false;
      window.clearInterval(interval);
    };
  }, [open, stopAuthorizing]);

  const authorize = async () => {
    try {
      // The panel floats over every app, and would cover System Settings.
      authorizing.current = true;
      await invoke("set_panel_lowered", { lowered: true });
      await requestMacAccessibility();
    } catch {
      stopAuthorizing();
      pushToast(t("accessibility_settings_failed"), 4000);
    }
  };

  const finish = () => {
    stopAuthorizing();
    if (!onboardingDone) onDone();
    setStatus(null);
  };

  return status && <PermissionGuide status={status} t={t} onAuthorize={authorize} onClose={finish} />;
}

export function PermissionGuide({ status: { page, scope }, t, onAuthorize, onClose }: {
  status: MacPermission;
  t: Translate;
  onAuthorize: () => void;
  onClose: () => void;
}) {
  const granted = scope !== "none";
  const modern = page === "protection_override";
  const title = t(modern || granted ? "permission_auto_paste" : "onboarding_title");
  const pageName = t(`permission_${page}`);
  return (
    <AppModal
      open
      onClose={onClose}
      closeOnOverlayClick={false}
      closeOnEscape={granted}
      panelClassName="modal-panel permission-panel glass-popover"
      ariaLabel={title}
    >
      <div className="permission-body">
        <div className="permission-badge" aria-hidden="true">
          <ShieldCheck size={22} />
        </div>
        <h3 className="permission-title">{title}</h3>
        <p className="permission-intro">
          {granted ? t("permission_settings_path").replace("{page}", pageName) : t(instructions[page])}
        </p>
        {modern && !granted && (
          <>
            <p className="permission-intro">{t("permission_choose_apps")}</p>
            <p className="permission-intro">{t("permission_all_apps")}</p>
          </>
        )}
        <div className="permission-row">
          <span className="permission-icon" aria-hidden="true">
            <MousePointerClick size={17} />
          </span>
          <span className="permission-text">
            <span className="permission-name">{pageName}</span>
            <span className="permission-purpose">{t(scope === "partial" ? "permission_partial_hint" : "permission_accessibility_purpose")}</span>
            {granted && (
              <span className="permission-granted">
                <Check size={13} strokeWidth={3} />
                {t(scope === "partial" ? "permission_partial" : modern ? "permission_all_granted" : "onboarding_granted")}
              </span>
            )}
          </span>
        </div>
        {!granted && <p className="permission-note">{t("permission_manual_paste")}</p>}
        <p className="permission-note">{t("onboarding_files_note")}</p>
      </div>

      <div className="modal-actions">
        <button
          type="button"
          className={`glass-button${granted ? " is-primary" : ""}`}
          onClick={onClose}
        >
          {t(granted ? "onboarding_start" : "accessibility_later")}
        </button>
        {!granted && (
          <button type="button" className="glass-button is-primary" data-autofocus onClick={onAuthorize}>
            {t("onboarding_authorize")}
          </button>
        )}
      </div>
    </AppModal>
  );
}
