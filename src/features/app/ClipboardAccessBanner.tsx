import { useEffect, useId, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { X } from "lucide-react";
import type { Translate } from "../../shared/types";
import { isTauriRuntime } from "../../shared/lib/tauriRuntime";

type ClipboardAccess = "no_notice" | "ask" | "denied";

export default function ClipboardAccessBanner({ show, t, pushToast }: {
  show: AbortSignal | null;
  t: Translate;
  pushToast: (message: string, duration?: number) => void;
}) {
  const [access, setAccess] = useState<ClipboardAccess>("no_notice");
  useEffect(() => {
    if (!isTauriRuntime() || !show || show.aborted) return;
    let revision = 0;
    const check = () => {
      if (show.aborted) return;
      const request = ++revision;
      invoke<ClipboardAccess>("check_clipboard_access").then((value) => {
        if (!show.aborted && request === revision) setAccess(value);
      }).catch(console.error);
    };
    check();
    window.addEventListener("focus", check);
    return () => {
      revision++;
      window.removeEventListener("focus", check);
    };
  }, [show]);

  return <ClipboardAccessNotice access={access} t={t} onOpen={() => void invoke("open_macos_pasteboard_settings")
    .catch(() => pushToast(t("accessibility_settings_failed"), 4000))} />;
}

export function ClipboardAccessNotice({ access, t, onOpen }: {
  access: ClipboardAccess;
  t: Translate;
  onOpen: () => void;
}) {
  const [dismissed, setDismissed] = useState(false);
  const pathId = useId();
  if (access === "no_notice" || (access === "ask" && dismissed)) return null;
  const settingsPath = t("clipboard_access_path");
  return (
    <div className="recording-pause-banner clipboard-access-banner">
      <span>
        {t(`clipboard_access_${access}`)}
        <small id={pathId}>{settingsPath}</small>
      </span>
      <button type="button" title={settingsPath} aria-describedby={pathId} onClick={onOpen}>
        {t("permission_settings")}
      </button>
      {access === "ask" && (
        <button type="button" aria-label={t("close")} onClick={() => setDismissed(true)}>
          <X size={13} aria-hidden="true" />
        </button>
      )}
    </div>
  );
}
