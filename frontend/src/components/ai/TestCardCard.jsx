import React, { useEffect, useRef, useState } from "react";
import { Grid, Link2 } from "lucide-react";
import { DEFAULT_READ_TIMEOUT_MS, getJson, postJson } from "../../api/client.js";
import { isReadOnlyReferenceClient } from "../../authSession.js";
import {
  backendTargetMatchesLocal,
  connectionTargetKey,
  isHostSerialAvailable,
} from "../../deviceConnection.js";
import {
  findRegisteredMachine,
  linkCheckTarget,
  linkMachineName,
} from "../../linkCheck.js";
import {
  DEFAULT_LASER_CLASS,
  LASER_CLASS_OPTIONS,
  defaultLaserClassForMachine,
  normalizeLaserClass,
  requestMaterialLabIntent,
} from "../../materialLabState.js";
import { useDeviceConnection } from "../../useDeviceConnection.js";

/**
 * AI 调机 · 综合测试卡（融合技术书 r108 第 2 步）：
 * 选择当前机器的激光器类型并写入机器名册，随后跳到材料实验室（自动选中综合测试卡）由用户生成与确认烧制；
 * 本卡片绝不自动生成刀路、绝不直接发送出光指令。
 */
export function TestCardCard({
  connectionStatus = null,
  onOpenConnection = null,
  onNavigate = null,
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

  const readOnly = isReadOnlyReferenceClient();
  const [machinesStatus, setMachinesStatus] = useState(null);
  const [laserClass, setLaserClass] = useState(DEFAULT_LASER_CLASS);
  const [feedback, setFeedback] = useState(null);
  const mountedRef = useRef(true);
  const editedForTargetRef = useRef(false);
  const prevTargetRef = useRef(linkTarget);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  useEffect(() => {
    if (prevTargetRef.current !== linkTarget) {
      prevTargetRef.current = linkTarget;
      editedForTargetRef.current = false;
    }
    setFeedback(null);
  }, [linkTarget, isCurrentTargetConnected]);

  useEffect(() => {
    if (!isCurrentTargetConnected || !linkTarget) return undefined;
    let alive = true;
    getJson("/api/machines", { timeoutMs: DEFAULT_READ_TIMEOUT_MS })
      .then((res) => {
        if (!alive || !res.ok || !res.data?.success) return;
        const result = res.data.result;
        setMachinesStatus(result);
        if (!editedForTargetRef.current) {
          setLaserClass(defaultLaserClassForMachine(result, linkTarget));
        }
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [isCurrentTargetConnected, linkTarget]);

  const registeredMachine = isCurrentTargetConnected ? findRegisteredMachine(machinesStatus, linkTarget) : null;
  const machineLabel = isCurrentTargetConnected
    ? linkMachineName(null, linkTarget, connectionStatus?.machine || registeredMachine)
    : "";

  const handleLaserClassChange = async (event) => {
    const nextClass = normalizeLaserClass(event.target.value);
    editedForTargetRef.current = true;
    setLaserClass(nextClass);
    setFeedback(null);
    if (!isCurrentTargetConnected || !linkTarget) return;
    if (readOnly) {
      setFeedback({ tone: "info", text: "当前为只读连接，所选激光器类型仅带入本次材料实验室，修改名册请在电脑上进行。" });
      return;
    }
    try {
      const res = await postJson("/api/machines", {
        action: "set_laser_class",
        target: linkTarget,
        laser_class: nextClass,
      });
      if (!mountedRef.current) return;
      if (res.ok && res.data?.success) {
        if (Array.isArray(res.data.result?.machines)) {
          setMachinesStatus({ machines: res.data.result.machines });
        }
        setFeedback({ tone: "ok", text: "已保存到这台机器的名册。" });
      } else if (res.status === 404 || res.data?.detail?.error_code === "machine_not_registered") {
        // 机器尚未登记进名册时不报错打扰，仅在跳到材料实验室时沿用本次选择
        setFeedback(null);
      } else {
        setFeedback({
          tone: "bad",
          text: `激光器类型没有保存：${res.data?.result || res.error || "未知原因"}`,
        });
      }
    } catch (error) {
      if (!mountedRef.current) return;
      setFeedback({
        tone: "bad",
        text: `激光器类型没有保存：${error instanceof Error ? error.message : String(error)}`,
      });
    }
  };

  const handleOpenMaterialLab = () => {
    requestMaterialLabIntent({ testType: "card", laserClass });
    onNavigate?.("/material-lab");
  };

  return (
    <div className="voice-block ai-checkup-card ai-test-card" id="ai-test-card">
      <div className="ai-checkup-row">
        <div className="device-conn-checkup-text">
          <div className="ai-checkup-head">
            <strong>综合测试卡</strong>
            <span
              id="ai-test-card-machine"
              className={`ob-pill ${isCurrentTargetConnected ? "ob-pill--ok" : "ob-pill--off"}${isCurrentTargetConnected && machineLabel === linkTarget ? " mono" : ""}`}
              title={isCurrentTargetConnected && machineLabel !== linkTarget ? linkTarget : undefined}
            >
              {isCurrentTargetConnected ? machineLabel : "未连接"}
            </span>
          </div>
          <span id="ai-test-card-desc">
            一次烧出功率×速度格子、灰阶条、四角定位标记，用来定这台机器的参数和中间调。
          </span>
          {!isCurrentTargetConnected ? (
            <span className="wb-hint" id="ai-test-card-connect-hint">
              还没连上雕刻机，先连接设备再保存这台机器的激光器类型。
            </span>
          ) : null}
        </div>
        <div className="ai-test-card-actions">
          <div className="ai-test-card-field">
            <label className="lab-label-3" htmlFor="ai-laser-class">激光器类型</label>
            <select
              id="ai-laser-class"
              className="select-input ai-laser-class-select"
              value={laserClass}
              onChange={handleLaserClassChange}
              aria-label="激光器类型"
            >
              {LASER_CLASS_OPTIONS.map((opt) => (
                <option key={opt.id} value={opt.id}>{opt.label}</option>
              ))}
            </select>
          </div>
          {!isCurrentTargetConnected ? (
            <button
              type="button"
              id="ai-test-card-connect"
              className="btn btn-ghost"
              onClick={() => onOpenConnection?.()}
            >
              <Link2 size={13} className="wb-icon" aria-hidden="true" />
              <span>连接设备</span>
            </button>
          ) : null}
          <button
            type="button"
            id="ai-test-card-open"
            className="btn btn-primary"
            onClick={handleOpenMaterialLab}
          >
            <Grid size={13} className="wb-icon" aria-hidden="true" />
            <span>去材料实验室生成并烧制</span>
          </button>
        </div>
      </div>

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

export default TestCardCard;
