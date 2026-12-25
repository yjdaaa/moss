import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useInFlightEstop } from "../../app/inFlightTargets.js";
import { useEngraveSession } from "../../engrave/useEngraveSession.js";
import { MakeSheet } from "./MakeSheet.jsx";
import { installMakeDemoFetch } from "./makeDemoFixture.js";

/**
 * 样张页外壳级创作弹层宿主（接假后端夹具）：
 * 直接复用统一的 `useEngraveSession` 与 `useInFlightEstop` 挂在外壳层，
 * 弹层收起卸载后，在途发送跟踪与急停目标都完整保留。
 */
export function MakeDemoHost({
  open,
  tool,
  onClose,
  connected = true,
  previewDelayMs = 60,
  previewFail = false,
  forceRepeatSha = false,
  onOutcome = null,
}) {
  const cfgRef = useRef({ connected, previewDelayMs, previewFail, forceRepeatSha });
  cfgRef.current = { connected, previewDelayMs, previewFail, forceRepeatSha };

  const [fixtureReady, setFixtureReady] = useState(false);

  useEffect(() => {
    const installed = installMakeDemoFetch(cfgRef);
    setFixtureReady(true);
    return () => {
      installed.restore();
    };
  }, []);

  if (!fixtureReady) return null;

  return (
    <MakeDemoShell
      open={open}
      tool={tool}
      onClose={onClose}
      connected={connected}
      forceRepeatSha={forceRepeatSha}
      onOutcome={onOutcome}
    />
  );
}

function MakeDemoShell({
  open,
  tool,
  onClose,
  connected,
  forceRepeatSha,
  onOutcome,
}) {
  const connectionForm = useMemo(
    () => ({
      connection_mode: "network",
      port: "",
      baudrate: "115200",
      network_host: "192.0.2.10",
      network_telnet_port: "23",
    }),
    [],
  );
  const connectionStatus = useMemo(
    () =>
      connected
        ? {
            connected: true,
            isFluidnc: true,
            targetKey: "network:192.0.2.10:23",
            summary: "FluidNC 雕刻机（假后端）",
          }
        : {
            connected: false,
            isFluidnc: false,
            targetKey: "",
            summary: "未连接",
          },
    [connected],
  );

  const addLog = useCallback(
    (tag, msg) => {
      onOutcome?.(`[${tag}] ${msg}`);
    },
    [onOutcome],
  );

  const engrave = useEngraveSession({
    connectionForm,
    connectionStatus,
    networkHost: "192.0.2.10",
    autoPreviewEnabled: open,
    debounceMs: 180,
    persist: false,
    defaultImageOrigin: "center",
    explicitImageOrigin: true,
    confirmStyle: "sheet",
    onSendAccepted: () => {
      onOutcome?.("已提交开刻并收起弹层，外壳层继续跟踪在途任务与急停目标");
      onClose?.("started");
    },
    onLog: addLog,
  });

  // 打开照片演示时预置一张演示照片（雪山.jpg），方便直接看到真实木板照片效果
  useEffect(() => {
    if (open && tool === "image" && !engrave.draft.uploadedImagePath) {
      engrave.draft.setUploadedImagePath("uploads/demo-snow.jpg");
      engrave.draft.setUploadedImageName("雪山.jpg");
      engrave.draft.setImageWidthMm("60");
    }
  }, [open, tool, engrave.draft]);

  // 若勾选“模拟重复刻”，预先写入上次发送的同 SHA
  useEffect(() => {
    if (forceRepeatSha) {
      engrave.send.setLastSentSha256("b".repeat(64));
    }
  }, [forceRepeatSha, engrave.send]);

  // 挂在外壳层的在途急停兜底：MakeSheet 卸载后按急停仍会停到 192.0.2.10:23
  useInFlightEstop();

  return (
    <MakeSheet
      open={open}
      tool={tool}
      engrave={engrave}
      onClose={onClose}
      connectionStatus={connectionStatus}
      onNavigate={(path) => onOutcome?.(`已清洗矢量并交接给画板（${path}）`)}
      onOpenConnect={() => onOutcome?.("点击了连接雕刻机")}
      onOpenJog={() => onOutcome?.("点击了移动激光头")}
      onLog={addLog}
    />
  );
}
