import { invoke } from "@tauri-apps/api/core";

export interface MacPermission {
  page: "accessibility" | "device_control" | "protection_override";
  scope: "none" | "partial" | "all";
}

export const readMacPermission = () => invoke<MacPermission>("check_macos_permissions");
export const openMacAccessibilitySettings = () => invoke<void>("open_macos_accessibility_settings");

type PermissionRequest = "granted" | "prompted" | "open_settings" | "failed";

let systemPromptRequested = false;

// 旧系统的首次弹窗带有设置按钮。27.3 起，请求只用于出现在「最近请求」里。
export const requestMacAccessibility = async (): Promise<void> => {
  if (!systemPromptRequested) {
    systemPromptRequested = true;
    const outcome = await invoke<PermissionRequest>("request_macos_permissions");
    if (outcome === "granted" || outcome === "prompted") return;
  }
  await openMacAccessibilitySettings();
};
