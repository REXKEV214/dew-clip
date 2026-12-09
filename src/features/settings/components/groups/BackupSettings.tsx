import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { open, save } from "@tauri-apps/plugin-dialog";
import { withNativeDialog } from "../../../../shared/lib/focus";
import { ConfirmDialog } from "../../../../shared/components/Overlays";
import type { Translate } from "../../../../shared/types";
import { Row } from "../controls";

interface Manifest {
  history: Record<string, number>;
  favorites: Record<string, number>;
  skippedEncrypted: number;
}

export interface RestoreInfo {
  safetyCopy: string;
  manifest: Manifest;
}

const filters = [{ name: "ZIP", extensions: ["zip"] }];
const total = (counts: Record<string, number>) => Object.values(counts).reduce((a, b) => a + b, 0);

export function RestoreConfirmation({ info, t, onCancel, onRestore }: {
  info: RestoreInfo | null;
  t: Translate;
  onCancel: () => void;
  onRestore: () => void;
}) {
  const message = info ? t("backup_replace")
    .replace("{history}", () => String(total(info.manifest.history)))
    .replace("{favorites}", () => String(total(info.manifest.favorites)))
    .replace("{path}", () => info.safetyCopy) : "";
  return <ConfirmDialog state={{ show: !!info, title: t("backup_restore"), message, danger: true, onConfirm: onRestore }}
    confirmLabel={t("backup_confirm")} cancelLabel={t("cancel")} onClose={onCancel} />;
}

export function BackupSettings({ t, pushToast }: {
  t: Translate;
  pushToast: (message: string, duration?: number) => void;
}) {
  const [busy, setBusy] = useState("");
  const [confirmation, setConfirmation] = useState<RestoreInfo | null>(null);
  const active = useRef(false);
  const mounted = useRef(false);
  const pending = useRef<RestoreInfo | null>(null);

  const discard = (info: RestoreInfo) => invoke("cancel_backup_restore", { safetyCopy: info.safetyCopy });
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      if (pending.current) void discard(pending.current).catch(console.error);
    };
  }, []);

  const run = async (operation: "export" | "inspect" | "restore" | "cancel") => {
    if (active.current) return;
    active.current = true;
    setBusy(operation);
    try {
      if (operation === "export") {
        const date = new Date().toLocaleDateString("sv-SE");
        const target = await withNativeDialog(() => save({ defaultPath: `DewClip-${date}.zip`, filters }));
        if (!target) return;
        const data = await invoke<Manifest>("export_backup", { target });
        pushToast(t("backup_exported").replace("{count}", () => String(data.skippedEncrypted)), 7000);
      } else if (operation === "inspect") {
        const source = await withNativeDialog(() => open({ multiple: false, directory: false, filters }));
        if (!source) return;
        const info = await invoke<RestoreInfo>("inspect_backup", { source });
        if (!mounted.current) { await discard(info); return; }
        pending.current = info;
        setConfirmation(info);
      } else if (pending.current) {
        const info = pending.current;
        pending.current = null;
        setConfirmation(null);
        if (operation === "restore") await invoke("restore_backup", { safetyCopy: info.safetyCopy });
        else await discard(info);
      }
    } catch (error) {
      const code = String(error);
      const known = ["backup_schema", "backup_mount_root", "backup_space", "backup_media", "backup_destination", "backup_busy", "backup_protected_media"];
      pushToast(t(known.includes(code) ? code : operation === "export" ? "backup_export_failed" :
        operation === "inspect" ? "backup_invalid" : "backup_restore_failed"), 5000);
    } finally {
      active.current = false;
      if (mounted.current) setBusy("");
    }
  };

  return <Row label={t("backup_title")} column>
    <div className="inline-actions">
      <button type="button" className="glass-button is-compact" disabled={!!busy || !!confirmation}
        onClick={() => void run("export")}>{t("backup_export")}</button>
      <button type="button" className="glass-button is-compact" disabled={!!busy || !!confirmation}
        onClick={() => void run("inspect")}>{t("backup_restore")}</button>
    </div>
    {busy && busy !== "cancel" && <p role="status" className="setting-subtitle">{t("backup_working_" + busy)}</p>}
    <RestoreConfirmation info={confirmation} t={t} onCancel={() => void run("cancel")} onRestore={() => void run("restore")} />
  </Row>;
}
