import { useMemo, useState } from "react";
import { joinWrappedLines } from "../../shared/lib/joinWrappedLines";
import type { Translate } from "../../shared/types";

export function useJoinLines(initial: string | null) {
  const [edited, setEdited] = useState<string | null>(null);
  const [joined, setJoined] = useState(false);
  const manualText = edited ?? initial;
  const converted = useMemo(() => {
    if (!manualText || !/[\r\n]/.test(manualText)) return null;
    const result = joinWrappedLines(manualText);
    return result === manualText.replace(/\u00ad/g, "") ? null : result;
  }, [manualText]);

  return {
    manualText,
    text: joined ? converted : manualText,
    change(text: string) {
      setEdited(text);
      setJoined(false);
    },
    joined,
    canJoin: converted !== null,
    toggle: () => setJoined(current => !current),
  };
}

export function JoinLinesButton({ t, lines, disabled }: {
  t: Translate;
  lines: ReturnType<typeof useJoinLines>;
  disabled: boolean;
}) {
  return (
    <button type="button" className="glass-button is-compact" disabled={disabled || !lines.canJoin} onClick={lines.toggle}>
      {t(lines.joined ? "undo_join" : "join_lines")}
    </button>
  );
}
