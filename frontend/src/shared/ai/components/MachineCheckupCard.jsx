import React, { useEffect, useRef, useState } from "react";
import { Button, CardBlock, Group, Row, Warn } from "../../../ui/index.js";
import { DEFAULT_READ_TIMEOUT_MS, getJson, postJson } from "../../../api/client.js";
import {
  backendTargetMatchesLocal,
  connectionTargetKey,
  isHostSerialAvailable,
} from "../../device/deviceConnection.js";
import {
  findLinkCapacity,
  linkCapacityText,
  linkCheckBody,
  linkCheckTarget,
  linkHistoryText,
} from "../../device/linkCheck.js";
import { useDeviceConnection } from "../../device/useDeviceConnection.js";

/**
 * AI 调机 · 机器体检（通信速度）：
 * 连发不运动、不出光的 `G4` 同步指令，测这台雕刻机每秒能稳定接收多少行指令，
 * 并在生成照片位图时按结果提示合适的雕刻速度。
 */
export function MachineCheckupCard({
  connectionStatus = null,
  hasActiveJob = false,
  onLog = null,
  leadingRow = null,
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
  const resultText = isCurrentTargetConnected ? (linkText || "还没测过") : "先连接雕刻机再体检";
  const hasLongResult = Boolean(isCurrentTargetConnected && linkText);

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
    <Group note="只测通信速度，激光头不动、不出光。生成照片刀路时会按结果建议合适的速度。">
      {leadingRow}
      <Row
        id="ai-link-check"
        title="上次结果"
        value={!hasLongResult ? <span id="ai-link-check-result">{resultText}</span> : null}
        subtitle={hasLongResult || historyText ? (
          <>
            {hasLongResult ? <span id="ai-link-check-result">{resultText}</span> : null}
            {hasLongResult && historyText ? <br /> : null}
            {historyText ? <span id="ai-link-check-history">{historyText}</span> : null}
          </>
        ) : null}
      />
      {isCurrentTargetConnected ? (
        <CardBlock className="m-advanced-stack">
          <Button
            variant="pri"
            id="ai-link-check-btn"
            busy={checking}
            disabled={Boolean(hasActiveJob)}
            className="m-advanced-primary"
            onClick={handleLinkCheck}
            title="只发停顿 0 秒的指令（G4），激光头不动、不出光，几秒钟测完"
          >
            {checking ? "测量中…" : "测通信速度"}
          </Button>
          {hasActiveJob ? (
            <Warn tone="warn">当前有进行中或待确认停机的任务，完工或确认停机前不能测通信速度。</Warn>
          ) : null}
          {feedback ? (
            <Warn tone={feedback.tone === "bad" ? "error" : "info"}>{feedback.text}</Warn>
          ) : null}
        </CardBlock>
      ) : null}
    </Group>
  );
}

export default MachineCheckupCard;
