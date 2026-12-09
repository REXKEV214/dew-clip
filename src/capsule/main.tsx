import React from "react";
import { MotionConfig } from "framer-motion";
import ReactDOM from "react-dom/client";
import Capsule from "./Capsule";
import { applyEffectiveTheme, mirroredAppearance, resolveInitialTheme } from "../shared/lib/appearance";
import "./capsule.css";

applyEffectiveTheme(resolveInitialTheme(mirroredAppearance()));

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <MotionConfig reducedMotion="user">
      <Capsule />
    </MotionConfig>
  </React.StrictMode>
);
