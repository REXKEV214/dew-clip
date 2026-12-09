import { useEffect, useLayoutEffect, useState } from "react";
import type { ReactNode } from "react";
import { listen } from "@tauri-apps/api/event";
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { Check, CodeXml, File, Files, FileText, Film, Image, Link, Sparkles } from "lucide-react";
import { applyAccent, mirroredAccent } from "../shared/lib/accent";
import { APPEARANCE_CHANGED_EVENT, applyEffectiveTheme, type AppearanceState } from "../shared/lib/appearance";
import { capsuleLocale, capsuleShowsCheck, capsuleSubtitle, capsuleTitle, type CapsulePayload } from "./capsuleText";

// The pill itself (its glass or black fill, its size) is the native window,
// grown by Rust. This page only draws what was copied, and fades it in once
// the pill has mostly grown, then out before it shrinks.

declare global { interface Window { __CAPSULE_EPOCH__: number } }

const kindIcon = (kind: string, fileCount: number): ReactNode => {
  const props = { size: 18, strokeWidth: 2 };
  switch (kind) {
    case "image":
      return <Image {...props} />;
    case "video":
      return <Film {...props} />;
    case "file":
      return fileCount > 1 ? <Files {...props} /> : <File {...props} />;
    case "url":
      return <Link {...props} />;
    case "code":
      return <CodeXml {...props} />;
    case "sample":
      return <Sparkles {...props} />;
    default:
      return <FileText {...props} />;
  }
};

const Capsule = () => {
  const [payload, setPayload] = useState<CapsulePayload | null>(null);
  const [shown, setShown] = useState(false);

  useEffect(() => {
    let active = true;
    const show = listen<CapsulePayload>("capsule-show", (event) => {
      // The main window mirrors 主题色 here; it may have changed since.
      applyAccent(mirroredAccent());
      applyEffectiveTheme(event.payload.theme);
      setPayload(event.payload);
      setShown(true);
    });
    const hide = listen("capsule-hide", () => setShown(false));
    const appearance = listen<AppearanceState>(APPEARANCE_CHANGED_EVENT, ({ payload }) => {
      applyEffectiveTheme(payload.effective);
    });
    void Promise.all([show, hide, appearance]).then(() => {
      if (active) return invoke("capsule_ready", { epoch: window.__CAPSULE_EPOCH__ });
    }).catch(console.error);
    return () => {
      active = false;
      void show.then((off) => off());
      void hide.then((off) => off());
      void appearance.then((off) => off());
    };
  }, []);

  useLayoutEffect(() => {
    if (payload?.fresh) void invoke("capsule_rendered", { seq: payload.seq }).catch(console.error);
  }, [payload]);

  if (!payload) return null;

  const locale = capsuleLocale(payload.language);
  const title = capsuleTitle(payload, locale);
  const subtitle = capsuleSubtitle(payload, locale);
  const isGlass = payload.style === "glass";
  const image = payload.imagePath ? convertFileSrc(payload.imagePath) : null;

  return (
    <div
      className={`capsule ${isGlass ? "is-glass" : "is-island"}`}
      lang={locale === "zh" ? "zh-CN" : "en"}
      style={{ width: payload.width, height: payload.height }}
    >
      <div
        className={`capsule-body ${shown ? "shown" : ""} ${payload.fresh ? "fresh" : ""}`}
        style={{ top: payload.topInset, height: payload.height - payload.topInset }}
      >
        <div key={payload.seq} className="capsule-row">
          <div className="capsule-icon">
            {payload.appIcon ? <img src={convertFileSrc(payload.appIcon)} alt="" draggable={false} /> : kindIcon(payload.kind, payload.fileCount)}
          </div>
          <div className="capsule-text">
            <div className="capsule-title">
              <span>{title}</span>
              {!payload.sequential && payload.count > 1 && (
                <span key={payload.count} className="capsule-count">
                  ×{payload.count}
                </span>
              )}
            </div>
            {subtitle && <div className="capsule-subtitle">{subtitle}</div>}
          </div>
          {image ? (
            <img className="capsule-thumb" src={image} alt="" draggable={false} />
          ) : capsuleShowsCheck(payload) && (
            <div className="capsule-check">
              <Check size={13} strokeWidth={3.2} />
            </div>
          )}
        </div>
      </div>
    </div>
  );
};

export default Capsule;
