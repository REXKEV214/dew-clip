import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { openUrl } from "@tauri-apps/plugin-opener";
import { isTauriRuntime } from "../../shared/lib/tauriRuntime";

export interface Release {
  version: string;
  releaseUrl: string;
  notesPreview: string;
  asset?: { size: number };
}

export type DownloadStatus =
  | { state: "downloading"; version: string; received: number; total: number }
  | { state: "deferred"; version: string; reason: "slow" | "restricted" | "space" | "storage" | "failed" };

export interface InstallPreview {
  requirementMatches: boolean;
  automatic: boolean;
}

export type InstallError = "missing" | "invalid" | "failed";
export const installError = (error: unknown): InstallError =>
  error === "missing" || error === "invalid" ? error : "failed";

export interface UpdateSnapshot {
  currentVersion: string;
  checking: boolean;
  status: "idle" | "up_to_date" | "available" | "error";
  latest: Release | null;
  lastCheckedAt: number | null;
  skippedVersion: string | null;
  available: boolean;
  noticeVersion: string | null;
  ready: Release | null;
  download: DownloadStatus | null;
  incompleteInstall: boolean;
  bannerDismissed: boolean;
  errorKind: "offline" | "timeout" | "rate_limited" | "failed" | null;
  retryAfterSecs: number | null;
}

export const noticedRelease = (snapshot: UpdateSnapshot | null): Release | null =>
  snapshot?.available ? (snapshot.ready?.version === snapshot.noticeVersion ? snapshot.ready : snapshot.latest) : null;

const inspect = (version: string) => invoke<InstallPreview>("inspect_update", { version });

export class IncompleteInstallNotice {
  visible = false;
  private pending: string | undefined;
  private taking: string | undefined;
  private ready: string | undefined;
  private taken: Release | null = null;
  private shown: string | undefined;

  update(snapshot: UpdateSnapshot) {
    this.ready = snapshot.ready?.version;
    this.pending = snapshot.incompleteInstall ? this.ready : undefined;
    if (this.taken?.version !== this.ready) this.taken = null;
  }

  next(canOpen: () => boolean): "take" | Release | null {
    if (!this.visible || this.taking) return null;
    if (!this.taken && (!this.pending || this.pending === this.shown)) return null;
    if (!canOpen()) return null;
    if (this.taken) {
      const release = this.taken;
      this.taken = null;
      this.shown = release.version;
      return release;
    }
    this.taking = this.pending;
    return "take";
  }

  finish(release: Release | null) {
    if (this.pending === this.taking) this.pending = undefined;
    this.taking = undefined;
    if (release && release.version === this.ready) this.taken = release;
  }

  failed() { this.taking = undefined; }
}

type DialogSelection = { version: string; incomplete?: boolean } | null;

const dialogTarget = (snapshot: UpdateSnapshot | null, selection: DialogSelection) => {
  const release = snapshot && selection
    ? [snapshot.ready, snapshot.latest].find(candidate => candidate?.version === selection.version) ?? null
    : null;
  return { snapshot, release, incompleteVersion: release && selection?.incomplete ? release.version : null };
};

export const useUpdateDialogTarget = () => {
  const [target, setTarget] = useState(() => dialogTarget(null, null));
  const receiveSnapshot = useCallback((snapshot: UpdateSnapshot) => {
    setTarget(current => dialogTarget(snapshot, current.release && {
      version: current.release.version, incomplete: current.incompleteVersion !== null,
    }));
  }, []);
  const select = useCallback((selection: DialogSelection) => {
    setTarget(current => dialogTarget(current.snapshot, selection));
  }, []);
  return { ...target, receiveSnapshot, select };
};

export const useUpdateStatus = (canOpenDialog: () => boolean, onError: () => void) => {
  const { snapshot, receiveSnapshot, release: dialogRelease, select: selectDialog, incompleteVersion } = useUpdateDialogTarget();
  const [inspected, setInspected] = useState<{ version: string; result: InstallPreview | InstallError } | null>(null);
  const [manualChecking, setManualChecking] = useState(false);
  const [manualResult, setManualResult] = useState<UpdateSnapshot | "failed" | null>(null);
  const manualInFlight = useRef(false);
  const canOpen = useRef(canOpenDialog);
  canOpen.current = canOpenDialog;
  const retryIncomplete = useRef<() => void>(undefined);
  useEffect(() => { retryIncomplete.current?.(); }, [canOpenDialog]);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    let active = true;
    let events = 0;
    const notice = new IncompleteInstallNotice();
    const dialogs = new MutationObserver(retry);
    function retry() {
      if (!active) return;
      dialogs.disconnect();
      retryIncomplete.current = undefined;
      void openIncomplete().catch(console.error);
    }
    const canPresent = () => {
      if (!active) return false;
      if (canOpen.current()) return true;
      // AppModal removes its portal from body when the current dialog closes.
      dialogs.observe(document.body, { childList: true });
      retryIncomplete.current = retry;
      return false;
    };
    const openIncomplete = async () => {
      let next = notice.next(canPresent);
      while (next === "take") {
        try {
          notice.finish(await invoke<Release | null>("take_incomplete_update"));
        } catch (error) {
          notice.failed();
          throw error;
        }
        next = notice.next(canPresent);
      }
      if (next) selectDialog({ version: next.version, incomplete: true });
    };
    const receive = (snapshot: UpdateSnapshot) => {
      receiveSnapshot(snapshot);
      notice.update(snapshot);
      retry();
    };
    const status = listen<UpdateSnapshot>("update-status-changed", ({ payload }) => {
      if (!active) return;
      events++;
      receive(payload);
    });
    let visibilityEvents = 0;
    const visibility = (visible: boolean) => {
      visibilityEvents++;
      notice.visible = visible;
      retry();
    };
    const shown = listen("clipboard-shown", () => visibility(true));
    const hidden = listen("clipboard-hidden", () => visibility(false));
    const open = listen("open-update-dialog", () => {
      if (!active || !canOpen.current()) return;
      const revision = events;
      void invoke<UpdateSnapshot>("get_update_state").then((current) => {
        if (!active || !canOpen.current()) return;
        const release = noticedRelease(current);
        if (events === revision) receive(current);
        if (release) selectDialog({ version: release.version });
      }).catch(console.error);
    });
    void Promise.all([status, shown, hidden]).then(async () => {
      const revision = events;
      const visibilityRevision = visibilityEvents;
      const [initial, visible] = await Promise.all([
        invoke<UpdateSnapshot>("get_update_state"), getCurrentWindow().isVisible(),
      ]);
      if (!active) return;
      if (events === revision) receive(initial);
      if (visibilityEvents === visibilityRevision) visibility(visible);
    }).catch(console.error);
    return () => {
      active = false;
      dialogs.disconnect();
      retryIncomplete.current = undefined;
      void status.then((off) => off()).catch(console.error);
      void open.then((off) => off()).catch(console.error);
      void shown.then((off) => off()).catch(console.error);
      void hidden.then((off) => off()).catch(console.error);
    };
  }, [receiveSnapshot, selectDialog]);

  const readyVersion = dialogRelease?.version === snapshot?.ready?.version ? snapshot?.ready?.version : null;
  useEffect(() => {
    if (!readyVersion) return;
    let active = true;
    void inspect(readyVersion).then((result) => {
      if (active) setInspected({ version: readyVersion, result });
    }, (error: unknown) => {
      if (active) setInspected({ version: readyVersion, result: installError(error) });
    });
    return () => {
      active = false;
      setInspected(null);
    };
  }, [readyVersion]);

  const check = async () => {
    if (manualInFlight.current) return;
    manualInFlight.current = true;
    setManualChecking(true);
    setManualResult(null);
    try {
      setManualResult(await invoke<UpdateSnapshot>("check_for_updates_now"));
    } catch {
      setManualResult("failed");
    } finally {
      manualInFlight.current = false;
      setManualChecking(false);
    }
  };

  const dismiss = (version: string) =>
    void invoke("dismiss_update_banner", { version }).catch(onError);

  const skip = async (version: string) => {
    try {
      await invoke("skip_update_version", { version });
      selectDialog(null);
    } catch {
      onError();
    }
  };

  return {
    snapshot, dialogRelease, incompleteVersion, manualChecking, manualResult, check, dismiss, skip,
    installPreview: readyVersion && inspected?.version === readyVersion ? inspected.result : null,
    install: async (version: string, confirmedAutomatic: boolean | null) => {
      const revised = await invoke<InstallPreview | null>("install_update", { version, confirmedAutomatic });
      if (revised) setInspected({ version, result: revised });
      return revised;
    },
    download: (version: string) => void invoke("download_update_now", { version }).catch(onError),
    openReleasePage: (url: string) => void openUrl(url).catch(onError),
    openDialog: (release: Release) => { if (canOpenDialog()) selectDialog({ version: release.version }); },
    later: (version: string) => {
      selectDialog(null);
      dismiss(version);
    },
  };
};
