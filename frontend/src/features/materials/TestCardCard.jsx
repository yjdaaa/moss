import React, { useEffect, useRef, useState } from "react";
import { Button, CardBlock, Group, Picker, Row, Warn } from "../../ui/index.js";
import { DEFAULT_READ_TIMEOUT_MS, getJson, postJson } from "../../api/client.js";
import { isReadOnlyReferenceClient } from "../../shared/api/authSession.js";
import {
  backendTargetMatchesLocal,
  connectionTargetKey,
  isHostSerialAvailable,
} from "../../shared/device/deviceConnection.js";
import { linkCheckTarget } from "../../shared/device/linkCheck.js";
import {
  DEFAULT_LASER_CLASS,
  LASER_CLASS_OPTIONS,
  defaultLaserClassForMachine,
  normalizeLaserClass,
  requestMaterialLabIntent,
} from "./materialLabState.js";
import { useDeviceConnection } from "../../shared/device/useDeviceConnection.js";

/**
 * AI 调机 · 综合测试卡（融合技术书 r108 第 2 步）：
 * 选择当前机器的激光器类型并写入机器名册，随后跳到材料实验室（自动选中综合测试卡）由用户生成与确认烧制；
 * 本卡片绝不自动生成刀路、绝不直接发送出光指令。
 */
export function TestCardCard({
  connectionStatus = null,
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
        if (!editedForTargetRef.current) {
          setLaserClass(defaultLaserClassForMachine(result, linkTarget));
        }
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [isCurrentTargetConnected, linkTarget]);

  const anchor = useRef(null);
  const [open, setOpen] = useState(false);
  const handleLaserClassChange = async (value) => {
    const nextClass = normalizeLaserClass(value);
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
    <Group id="ai-test-card" note={<span id="ai-test-card-desc">一次烧出功率×速度格子、灰阶条和定位标记，用来选加工参数和中间调。</span>}>
      <Row
        ref={anchor}
        id="ai-laser-class"
        title="激光器类型"
        value={LASER_CLASS_OPTIONS.find((item) => item.id === laserClass)?.label}
        chevron
        onClick={() => setOpen(true)}
      />
      <Picker
        open={open}
        anchorRef={anchor}
        title="激光器类型"
        value={laserClass}
        options={LASER_CLASS_OPTIONS.map((item) => ({ value: item.id, label: item.label }))}
        onSelect={handleLaserClassChange}
        onClose={() => setOpen(false)}
      />
      <CardBlock className="m-advanced-stack">
        <Button id="ai-test-card-open" variant="pri" className="m-advanced-primary" onClick={handleOpenMaterialLab}>
          去材料实验室生成并烧制
        </Button>
        {!isCurrentTargetConnected ? (
          <p className="m-advanced-note" id="ai-test-card-connect-hint">
            先连接雕刻机，再保存这台机器的激光器类型。
          </p>
        ) : null}
        {feedback ? (
          <Warn tone={feedback.tone === "bad" ? "error" : "info"}>{feedback.text}</Warn>
        ) : null}
      </CardBlock>
    </Group>
  );
}

export default TestCardCard;
