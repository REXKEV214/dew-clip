import { invoke } from "@tauri-apps/api/core";
import type { NativeMenuItem } from "../../shared/lib/nativeMenu";
import type { Translate } from "../../shared/types";
import type { PasteFormat } from "./usePasteActions";

interface RuleApp {
  bundleId: string;
  name: string;
  path: string | null;
}

export interface PasteFormatRule extends RuleApp {
  format: PasteFormat;
}

interface MenuTarget extends RuleApp {
  format: PasteFormat | null;
}

type PushToast = (message: string, duration?: number) => void;
const formats: PasteFormat[] = ["original", "plain", "markdown"];

const shortName = (name: string) => {
  const characters = Array.from(name);
  return characters.length > 24 ? characters.slice(0, 23).join("") + "…" : name;
};

export const setPasteFormatRule = async (
  { bundleId, name, path }: RuleApp, format: PasteFormat | null, t: Translate, pushToast: PushToast,
) => {
  try {
    await invoke("set_paste_format_rule", { target: { bundleId, name, path }, format });
    const message = format ? t(`paste_rule_saved_${format}`) : t("paste_rule_removed");
    pushToast(message.replace("{app}", () => shortName(name)));
  } catch {
    pushToast(t("paste_rule_save_failed"), 3000);
  }
};

export const pasteFormatMenuItems = (
  target: MenuTarget | null, t: Translate, change: (app: RuleApp, format: PasteFormat | null) => void,
): NativeMenuItem[] => {
  if (!target?.bundleId.trim()) return [];
  return [
    { separator: true },
    { text: t("paste_rule_menu").replace("{app}", () => shortName(target.name)), enabled: false },
    ...formats.map((format) => ({
      text: t(`paste_format_${format}`),
      checked: target.format === format,
      action: () => change(target, target.format === format ? null : format),
    })),
  ];
};

export const getPasteFormatMenuItems = async (t: Translate, pushToast: PushToast): Promise<NativeMenuItem[]> => {
  // 读取设置时可能有其他操作占用数据库。菜单只等一小段时间。
  let timer: number | undefined;
  try {
    const target = await Promise.race([
      invoke<MenuTarget | null>("get_paste_target"),
      new Promise<null>((resolve) => { timer = window.setTimeout(() => resolve(null), 80); }),
    ]);
    return pasteFormatMenuItems(target, t, (app, format) => void setPasteFormatRule(app, format, t, pushToast));
  } catch {
    return [];
  } finally {
    window.clearTimeout(timer);
  }
};
