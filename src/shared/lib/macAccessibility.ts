import { invoke } from "@tauri-apps/api/core";

export interface MacPermission {
  page: "accessibility" | "device_control" | "protection_override";
  scope: "none" | "partial" | "all";
}

export const readMacPermission = () => invoke<MacPermission>("check_macos_permissions");
export const openMacAccessibilitySettings = () => invoke<void>("open_macos_accessibility_settings");

type PermissionRequest = "granted" | "prompted" | "open_settings" | "failed";

let requesting = false;
let promptRequested = false;

// 旧系统的首次弹窗带有设置按钮，再次请求会重置授权记录，所以只请求一次。
// macOS 27.3 起不再弹窗，「最近请求」只保留几分钟，每次打开设置前都要重新请求。
export const requestMacAccessibility = async (): Promise<void> => {
  if (requesting) return;
  requesting = true;
  try {
    if (!promptRequested) {
      promptRequested = true;
      const outcome = await invoke<PermissionRequest>("request_macos_permissions");
      if (outcome === "open_settings") promptRequested = false;
      if (outcome === "granted" || outcome === "prompted") return;
    }
    await openMacAccessibilitySettings();
  } finally {
    requesting = false;
  }
};
