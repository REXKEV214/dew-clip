// @vitest-environment happy-dom
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { expect, test } from "vitest";
import { PastePermission } from "../../features/settings/components/groups/PastePermission";
import { translations, type TranslationKey } from "../../locales";
import { PermissionGuide } from "./PermissionOnboarding";

const zh = (key: string) => translations.zh[key as TranslationKey];
const en = (key: string) => translations.en[key as TranslationKey];

test.each([
  ["accessibility", "辅助功能", "Accessibility"],
  ["device_control", "设备控制和数据访问", "Device Control and Data Access"],
  ["protection_override", "系统与 App 保护覆盖", "System & App Protection Override"],
] as const)("the %s guide shows the manual path and how to paste without access", (page, chinese, english) => {
  const host = document.createElement("div");
  const root = createRoot(host);
  try {
    for (const t of [zh, en]) {
      const status = { page, scope: "none" } as const;
      const close = () => root.render(null);
      flushSync(() => root.render(<>
        <PermissionGuide status={status} t={t} onAuthorize={close} onClose={close} />
        <PastePermission status={status} t={t} pushToast={close} />
      </>));
      const dialog = document.querySelector('[role="dialog"]')!;
      expect(dialog.querySelector(".permission-intro")!.textContent).toContain(t === zh ? chinese : english);
      expect(dialog.textContent).toContain("⌘V");
      expect(dialog.textContent).toContain(t("onboarding_authorize"));
      expect(host.textContent).toContain(t("accessibility_go_authorize"));
      if (page === "protection_override") {
        const steps = t === zh
          ? ["最近请求", "应用程序", "点「选取 App」", "先询问", "随时", "点「覆盖系统保护」"]
          : ["Recently Requested", "Applications", "Choose Apps", "Ask First", "At Any Time", "Override System Protections"];
        for (const step of steps) expect(dialog.textContent).toContain(step);
      } else {
        expect(dialog.textContent).not.toContain(t("permission_choose_apps"));
      }
    }
  } finally {
    root.unmount();
  }
});

test("selected apps allow closing the guide and changing access in settings", () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  try {
    for (const scope of ["partial", "all"] as const) {
      const status = { page: "protection_override", scope } as const;
      const close = () => root.render(null);
      flushSync(() => root.render(<>
        <PermissionGuide status={status} t={zh} onAuthorize={close} onClose={close} />
        <PastePermission status={status} t={zh} pushToast={close} />
      </>));
      const dialog = document.querySelector('[role="dialog"]')!;
      expect(dialog.querySelector(".permission-row button")).toBeNull();
      if (scope === "partial") {
        expect(dialog.textContent).toContain("已授权部分应用");
        expect(host.textContent).toContain("只能粘贴到你选定的应用");
        expect(host.querySelector("button")!.textContent).toBe("打开设置");
      } else {
        expect(dialog.textContent).toContain("已授权所有应用");
        expect(host.textContent).toContain("已授权所有应用");
      }
      const done = dialog.querySelector<HTMLButtonElement>(".modal-actions button")!;
      expect(done.textContent).toBe(zh("onboarding_start"));
      flushSync(() => done.click());
      expect(document.querySelector('[role="dialog"]')).toBeNull();
    }
  } finally {
    root.unmount();
  }
});
