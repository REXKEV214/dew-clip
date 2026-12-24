import type { Translate } from "../../../../shared/types";
import { openMacAccessibilitySettings, requestMacAccessibility, type MacPermission } from "../../../../shared/lib/macAccessibility";
import { Row } from "../controls";

export function PastePermission({ status, t, pushToast }: {
  status: MacPermission;
  t: Translate;
  pushToast: (message: string, duration?: number) => void;
}) {
  const { page, scope } = status;
  const label = page === "accessibility" ? t("accessibility_permission") : t(`permission_${page}`);
  if (scope === "all") {
    return page === "protection_override" ? <Row label={label} subtitle={t("permission_all_granted")} /> : null;
  }
  const partial = scope === "partial";
  const open = partial ? openMacAccessibilitySettings : requestMacAccessibility;
  return (
    <Row
      label={label}
      hint={partial ? undefined : t("accessibility_permission_hint")}
      subtitle={partial ? t("permission_partial_hint") : undefined}
    >
      <button
        type="button"
        className="glass-button is-compact"
        onClick={() => open().catch(() => pushToast(t("accessibility_settings_failed"), 4000))}
      >
        {t(partial ? "permission_settings" : "accessibility_go_authorize")}
      </button>
    </Row>
  );
}
