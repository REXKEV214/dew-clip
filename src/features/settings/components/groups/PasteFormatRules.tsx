import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { X } from "lucide-react";
import { useNativeIcon } from "../../../../shared/hooks/useImageThumbnail";
import { isTauriRuntime } from "../../../../shared/lib/tauriRuntime";
import type { Translate } from "../../../../shared/types";
import { setPasteFormatRule, type PasteFormatRule } from "../../../app/pasteFormatRules";
import { Row } from "../controls";

const RuleIcon = ({ path }: { path: string | null }) => {
  const src = useNativeIcon("app", path ?? undefined);
  return src && <img src={src} width={18} height={18} alt="" draggable={false} />;
};

export const PasteFormatRuleList = ({ rules, t, onRemove }: {
  rules: PasteFormatRule[];
  t: Translate;
  onRemove: (rule: PasteFormatRule) => void;
}) => rules.length > 0 ? (
  <Row label={t("paste_rule_title")} hint={t("paste_rule_hint")} column>
    <ul className="setting-details">
      {rules.map((rule) => {
        const remove = t("paste_rule_remove").replace("{app}", () => rule.name);
        return (
          <li key={rule.bundleId}>
            <span className="setting-detail-label" title={rule.path ?? rule.bundleId}>
              <RuleIcon key={rule.path} path={rule.path} />
              {rule.name}
            </span>
            <span className="setting-detail-label">
              {t(`paste_format_${rule.format}`)}
              <button type="button" className="glass-button is-compact" title={remove} aria-label={remove} onClick={() => onRemove(rule)}>
                <X size={13} />
              </button>
            </span>
          </li>
        );
      })}
    </ul>
  </Row>
) : null;

export const PasteFormatRules = ({ t, pushToast }: {
  t: Translate;
  pushToast: (message: string, duration?: number) => void;
}) => {
  const [rules, setRules] = useState<PasteFormatRule[]>([]);
  useEffect(() => {
    if (!isTauriRuntime()) return;
    let disposed = false;
    let revision = 0;
    const refresh = async () => {
      if (disposed) return;
      const read = ++revision;
      try {
        const current = await invoke<PasteFormatRule[]>("get_paste_format_rules");
        if (!disposed && read === revision) setRules(current);
      } catch {
        if (!disposed && read === revision) pushToast(t("paste_rule_load_failed"), 3000);
      }
    };
    const subscription = listen("paste-format-rules-changed", refresh);
    void subscription.then(refresh, (error) => {
      console.error(error);
      void refresh();
    });
    return () => {
      disposed = true;
      void subscription.then((off) => off(), () => {});
    };
  }, [pushToast, t]);

  return <PasteFormatRuleList rules={rules} t={t} onRemove={(rule) => void setPasteFormatRule(rule, null, t, pushToast)} />;
};
