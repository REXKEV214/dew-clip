import { invoke } from "@tauri-apps/api/core";

export interface MacPermission {
  page: "accessibility" | "device_control" | "protection_override";
  scope: "none" | "partial" | "all";
}

export const readMacPermission = () => invoke<MacPermission>("check_macos_permissions");
export const openMacAccessibilitySettings = () => invoke<void>("open_macos_accessibility_settings");

type PermissionRequest = "granted" | "prompted" | "open_settings" | "failed";

let requesting = false;
let lastOutcome: PermissionRequest | null = null;

// 旧系统的首次弹窗带有设置按钮，再次请求会重置授权记录，所以只请求一次。
// macOS 27.3 起不再弹窗，「最近请求」只保留几分钟，每次打开设置前都要重新请求。
export const needsPermissionRequest = (last: PermissionRequest | null) => last === null || last === "open_settings";

export const requestMacAccessibility = async (): Promise<void> => {
  if (requesting) return;
  requesting = true;
  try {
    if (needsPermissionRequest(lastOutcome)) {
      lastOutcome = "failed"; // 调用出错也算请求过，不能再次重置授权记录。
      lastOutcome = await invoke<PermissionRequest>("request_macos_permissions");
      if (lastOutcome === "granted" || lastOutcome === "prompted") return;
    }
    await openMacAccessibilitySettings();
  } finally {
    requesting = false;
  }
};
