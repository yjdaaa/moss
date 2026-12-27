import React, { useEffect, useRef, useState } from "react";
import { Activity } from "lucide-react";
import { DEFAULT_READ_TIMEOUT_MS, getJson, postJson } from "../../api/client.js";
import {
  backendTargetMatchesLocal,
  connectionTargetKey,
  isHostSerialAvailable,
} from "../../shared/device/deviceConnection.js";
import {
  findLinkCapacity,
  linkCapacityText,
  linkCheckBody,
  linkCheckTarget,
  linkHistoryText,
} from "../../shared/device/linkCheck.js";
import { useDeviceConnection } from "../../shared/device/useDeviceConnection.js";

/**
 * AI 调机 · 机器体检（通信速度）：
 * 连发不运动、不出光的 `G4` 同步指令，测这台雕刻机每秒能稳定接收多少行指令，
 * 并在生成照片位图时按结果提示合适的雕刻速度。
 */
export function MachineCheckupCard({
  connectionStatus = null,
  hasActiveJob = false,
  onLog = null,
}) {
  const {
    connectionMode,
    serialPort,
    baudrate,
    networkHost,
    telnetPort,
  } = useDeviceConnection({ numeric: true });

  const serialAvailable = isHostSerialAvailable();
  const effectiveMode = serialAvailable ? connectionMode : "network";
  const targetForm = {
    connection_mode: effectiveMode,
    port: serialPort,
    baudrate,
    network_host: networkHost,
    network_telnet_port: Number(telnetPort) || 23,
  };
  const currentTargetKey = connectionTargetKey(targetForm);
  const linkTarget = linkCheckTarget(targetForm);
  const isCurrentTargetConnected = Boolean(
    connectionStatus?.connected
    && Boolean(linkTarget)
    && (
      !connectionStatus.targetKey
      || (Boolean(currentTargetKey) && backendTargetMatchesLocal(connectionStatus.targetKey, currentTargetKey))
    ),
  );

  const [linkStatus, setLinkStatus] = useState(null);
  const [checking, setChecking] = useState(false);
  const [feedback, setFeedback] = useState(null);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  useEffect(() => {
    setFeedback(null);
  }, [linkTarget, isCurrentTargetConnected]);

  useEffect(() => {
    if (!isCurrentTargetConnected || !linkTarget) return undefined;
    let alive = true;
    getJson("/api/device/link-check", { timeoutMs: DEFAULT_READ_TIMEOUT_MS }).then((res) => {
      if (alive && res.ok && res.data?.success) setLinkStatus(res.data.result);
    });
    return () => {
      alive = false;
    };
  }, [isCurrentTargetConnected, linkTarget]);

  const linkEntry = isCurrentTargetConnected ? findLinkCapacity(linkStatus, linkTarget) : null;
  const linkText = linkCapacityText(linkEntry);
  const historyText = isCurrentTargetConnected ? linkHistoryText(linkEntry) : null;

  const handleLinkCheck = async () => {
    if (checking || hasActiveJob || !isCurrentTargetConnected || !linkTarget) return;
    setChecking(true);
    setFeedback({ tone: "info", text: "正在测通信速度（只发停顿 0 秒的指令，激光头不动、不出光，几秒钟）…" });
    try {
      const res = await postJson("/api/device/link-check", linkCheckBody(targetForm));
      if (!mountedRef.current) return;
      if (res.ok && res.data?.success) {
        const entry = res.data.result;
        setLinkStatus((prev) => ({
          targets: [
            ...(Array.isArray(prev?.targets) ? prev.targets.filter((item) => item?.target !== entry.target) : []),
            entry,
          ],
        }));
        const text = `通信速度已测好：${linkCapacityText(entry) || "结果无效"}`;
        setFeedback({ tone: "ok", text });
        onLog?.("DEVICE", text, "ok");
      } else {
        const text = `测通信速度没有完成：${res.data?.result || res.error || "未知原因"}`;
        setFeedback({ tone: "bad", text });
        onLog?.("DEVICE", text, "error");
      }
    } catch (error) {
      if (!mountedRef.current) return;
      const text = `测通信速度没有完成：${error instanceof Error ? error.message : String(error)}`;
      setFeedback({ tone: "bad", text });
      onLog?.("DEVICE", text, "error");
    } finally {
      if (mountedRef.current) setChecking(false);
    }
  };

  return (
    <div className="voice-block ai-checkup-card" id="ai-link-check">
      <div className="ai-checkup-row">
        <div className="device-conn-checkup-text">
          <div className="ai-checkup-head">
            <strong>机器体检 · 通信速度</strong>
          </div>
          <span id="ai-link-check-result">
            {isCurrentTargetConnected
              ? linkText || "还没测过。测一下，生成照片时会按这台机器的通信能力提示合适的速度。"
              : "先连接雕刻机再体检"}
          </span>
          {historyText ? (
            <span className="wb-hint" id="ai-link-check-history">
              {historyText}
            </span>
          ) : null}
        </div>
        {isCurrentTargetConnected ? (
          <button
            type="button"
            id="ai-link-check-btn"
            className="btn btn-primary"
            onClick={handleLinkCheck}
            disabled={checking || Boolean(hasActiveJob)}
            title="只发停顿 0 秒的指令（G4），激光头不动、不出光，几秒钟测完"
          >
            <Activity size={13} className={`wb-icon${checking ? " spin" : ""}`} aria-hidden="true" />
            <span>{checking ? "测量中…" : linkText ? "重新测" : "测通信速度"}</span>
          </button>
        ) : null}
      </div>

      {isCurrentTargetConnected && hasActiveJob ? (
        <div className="wb-params-hint" role="note">
          当前有进行中或待确认停机的任务，完工或确认停机前不能测通信速度。
        </div>
      ) : null}

      {feedback ? (
        <div
          className={`voice-hint${feedback.tone && feedback.tone !== "info" ? ` voice-hint--${feedback.tone}` : ""}`}
          role={feedback.tone === "bad" ? "alert" : "status"}
        >
          {feedback.text}
        </div>
      ) : null}
    </div>
  );
}

export default MachineCheckupCard;
