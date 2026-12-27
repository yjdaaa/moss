import React from "react";
import { createRoot } from "react-dom/client";
import { initializeBackendOrigin, refreshDesktopSession } from "./shared/api/authSession.js";
import { installErrorReporter } from "./shared/lib/errorReport.js";
import { installPhoneLayout } from "./shared/lib/phoneLayout.js";
import { isVoiceCenterAvailable } from "./shared/voice/voiceApi.js";
import { AppShell } from "./app/AppShell.jsx";
import { BootErrorView } from "./app/BootErrorView.jsx";
import { canonicalRoutePath, detectCameraEnabled } from "./app/routes.js";
import { preloadRoute } from "./app/useAppRouter.js";
import "./styles.css";
import "./ui/index.css";

installErrorReporter();
installPhoneLayout();
const root = createRoot(document.getElementById("root"));
initializeBackendOrigin()
  // 桌面会话取不到（浏览器、Android、后端未开启会话）不影响启动
  .then(() => refreshDesktopSession())
  .then(() => {
    const ve = isVoiceCenterAvailable();
    const initialPath = canonicalRoutePath(
      `${window.location.pathname || "/"}${window.location.search || ""}`,
      { voiceEnabled: ve, cameraEnabled: detectCameraEnabled(ve) },
    );
    return preloadRoute(initialPath);
  })
  .then(() => root.render(<AppShell />))
  .catch((error) => {
    console.error("后端启动失败", error);
    root.render(<BootErrorView error={error} />);
  });
