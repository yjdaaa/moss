import React, { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Activity, AlertTriangle, CheckCircle2, Link2, RefreshCw, Unlink, Usb, Wifi, X, Zap } from "lucide-react";
import { DEFAULT_READ_TIMEOUT_MS, getJson, postJson } from "../api/client.js";
import { showPrompt } from "../appDialog.js";
import { controllerLabel, discoveryOutcome } from "../controllerDiscovery.js";
import {
  MACHINE_FEATURES_EVENT,
  SERIAL_BAUDRATES,
  backendTargetMatchesLocal,
  connectionTargetKey,
  disconnectControllerConnection,
  dualChannelCardsView,
  isHostSerialAvailable,
  probeControllerConnection,
  readMachineFeaturesStore,
  resolveMachineFeaturesForTarget,
  syncHardwareMachineFeatures,
  syncHardwareWorkspaceLimits,
} from "../deviceConnection.js";
import { writeMachineMotion } from "../fillOptions.js";
import { findLinkCapacity, linkCapacityText, linkCheckBody, linkCheckTarget } from "../linkCheck.js";
import { clearTargetMachineProfile } from "../machineProfileSync.js";
import { defaultSerialPortHint } from "../platform.js";
import { formatLiveMachineMetrics } from "../state/hardwareStatus.js";
import { describeMachinePeripherals } from "../twinState.js";
import { useDeviceConnection } from "../useDeviceConnection.js";
import { isTopmostModalBackdrop } from "./AppDialog.jsx";
import { useModalFocusTrap } from "./useModalFocusTrap.js";

/**
 * 全局统一“设备连接”面板（2026-11-23 r58）：
 * - 点击顶栏硬件状态胶囊、工作台「修改连接」或创作画板「修改连接」打开同一面板；
 * - 打开面板、切换连接方式、修改 IP / 端口 / 串口均不自动发起连接或握手探测；
 * - 「扫描局域网」与「握手探测」仅在用户点击对应按钮时执行，不发送 G-code、不触发运动。
 */
export function DeviceConnectionModal(props) {
  if (!props.visible) return null;
  return <DeviceConnectionModalBody {...props} />;
}

function DeviceConnectionModalBody({
  onClose,
  connectionStatus,
  setConnectionStatus,
  onLog = null,
  hasActiveJob = false,
}) {
  const {
    connectionMode,
    setConnectionMode,
    serialPort,
    setSerialPort,
    baudrate,
    setBaudrate,
    networkHost,
    setNetworkHost,
    telnetPort,
    setTelnetPort,
  } = useDeviceConnection({ numeric: true });

  const [serialPorts, setSerialPorts] = useState([]);
  const [portsBusy, setPortsBusy] = useState(false);
  const [discovering, setDiscovering] = useState(false);
  const [discoveredChoices, setDiscoveredChoices] = useState([]);
  const [probing, setProbing] = useState(false);
  const [disconnecting, setDisconnecting] = useState(false);
  const [notice, setNotice] = useState(null);
  const [telnetPortText, setTelnetPortText] = useState(() => String(telnetPort || 23));

  const serialAvailable = isHostSerialAvailable();
  const effectiveMode = serialAvailable ? connectionMode : "network";

  useEffect(() => {
    if (!serialAvailable && connectionMode === "serial") {
      setConnectionMode("network");
    }
  }, [serialAvailable, connectionMode, setConnectionMode]);

  useEffect(() => {
    setTelnetPortText(String(telnetPort || 23));
  }, [telnetPort]);

  const targetKey =
    effectiveMode === "serial"
      ? `serial:${serialPort}:${baudrate}`
      : `network:${networkHost.trim()}:${telnetPort}`;
  const probeEpochRef = useRef(0);
  useEffect(() => {
    probeEpochRef.current += 1;
  }, [targetKey]);

  const backdropRef = useRef(null);
  const dialogRef = useRef(null);
  const serialChannelBtnRef = useRef(null);
  const hostInputRef = useRef(null);
  const backdropPressRef = useRef(false);
  const mountedRef = useRef(true);
  const [linkChecking, setLinkChecking] = useState(false);
  const [linkStatus, setLinkStatus] = useState(null);
  const modalBusy = discovering || probing || disconnecting || linkChecking;
  const editLocked = modalBusy || Boolean(hasActiveJob);

  useModalFocusTrap({
    backdropRef,
    dialogRef,
    initialFocusRef: effectiveMode === "network" ? hostInputRef : serialChannelBtnRef,
  });

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  useEffect(() => {
    const onKey = (e) => {
      if (e.defaultPrevented || e.isComposing || e.keyCode === 229) return;
      if (e.key === "Escape") {
        if (!isTopmostModalBackdrop(backdropRef.current)) return;
        e.preventDefault();
        if (modalBusy) return;
        onClose?.();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [modalBusy, onClose]);

  const refreshSerialPorts = async () => {
    if (portsBusy) return;
    setPortsBusy(true);
    try {
      const res = await getJson("/api/ui/serial-ports", { timeoutMs: DEFAULT_READ_TIMEOUT_MS });
      if (!mountedRef.current) return;
      if (res.ok && res.data?.success) {
        const ports = Array.isArray(res.data.result?.ports) ? res.data.result.ports : [];
        setSerialPorts(ports);
        if (ports.length > 0 && !String(serialPort || "").trim()) {
          setSerialPort(ports[0]);
        }
        const text = ports.length > 0 ? `发现可用串口：${ports.join(", ")}` : "未检测到可用串口";
        setNotice({ tone: ports.length > 0 ? "ok" : "warn", text });
        onLog?.("SERIAL", text, ports.length > 0 ? "ok" : "warn");
      } else {
        setNotice({ tone: "warn", text: "读取串口列表失败" });
        onLog?.("SERIAL", "读取串口列表失败", "warn");
      }
    } catch (e) {
      if (mountedRef.current) {
        setNotice({ tone: "bad", text: `串口枚举异常：${e.message}` });
        onLog?.("SERIAL", `串口枚举异常：${e.message}`, "error");
      }
    } finally {
      if (mountedRef.current) setPortsBusy(false);
    }
  };

  const pickController = (controller) => {
    setNetworkHost(controller.ip);
    if (controller.telnet_port) setTelnetPort(Number(controller.telnet_port) || 23);
  };

  const handleDiscover = async () => {
    if (discovering || probing) return;
    setDiscovering(true);
    setDiscoveredChoices([]);
    setNotice({ tone: "info", text: "正在查找局域网里的雕刻机并逐台只读确认（约 1～5 秒）…" });
    try {
      const res = await postJson("/api/ui/discover-controllers", {});
      if (!mountedRef.current) return;
      if (!res.ok || !res.data?.success) {
        const msg = `扫描失败：${res.data?.result || res.error || "后端无响应"}`;
        setNotice({ tone: "bad", text: msg });
        onLog?.("DEVICE", msg, "error");
        return;
      }
      const outcome = discoveryOutcome(res.data.result);
      if (outcome.fill) pickController(outcome.fill);
      setDiscoveredChoices(outcome.choices);
      const tone = outcome.log.level === "ok" ? "ok" : outcome.log.level === "error" ? "bad" : "warn";
      setNotice({ tone, text: outcome.log.text });
      onLog?.("DEVICE", outcome.log.text, outcome.log.level);
    } catch (e) {
      if (!mountedRef.current) return;
      const msg = `扫描失败：${e.message}`;
      setNotice({ tone: "bad", text: msg });
      onLog?.("DEVICE", msg, "error");
    } finally {
      if (mountedRef.current) setDiscovering(false);
    }
  };

  const handleProbe = async () => {
    if (modalBusy) return;
    if (effectiveMode === "serial" && !String(serialPort || "").trim()) {
      setNotice({ tone: "warn", text: "请先选择或输入串口号后再连接设备" });
      return;
    }
    if (effectiveMode === "network" && !String(networkHost || "").trim()) {
      setNotice({ tone: "warn", text: "请先填写控制器 IP 地址后再连接设备" });
      return;
    }
    const epoch = ++probeEpochRef.current;
    setProbing(true);
    const modeName = effectiveMode === "serial" ? " USB 串口" : " Wi-Fi 网络";
    setNotice({ tone: "info", text: `正在通过${modeName}连接激光雕刻机…` });
    onLog?.("DEVICE", `正在通过${modeName}连接激光雕刻机…`, "info");
    const effectiveTelnetPort = Number(telnetPortText) >= 1 && Number(telnetPortText) <= 65535
      ? Math.round(Number(telnetPortText))
      : (Number(telnetPort) || 23);
    if (effectiveMode === "network" && effectiveTelnetPort !== telnetPort) {
      setTelnetPort(effectiveTelnetPort);
    }
    try {
      const probeForm = {
        connection_mode: effectiveMode,
        port: serialPort,
        baudrate,
        network_host: networkHost.trim(),
        network_telnet_port: effectiveTelnetPort,
      };
      const outcome = await probeControllerConnection(postJson, probeForm);
      if (!mountedRef.current || probeEpochRef.current !== epoch) return;
      setConnectionStatus?.(outcome.status);
      if (outcome.connected && !outcome.deferredHandshake) {
        const synced = syncHardwareWorkspaceLimits(outcome.machineLimits, probeForm, undefined, outcome.handshakeMeta);
        if (synced?.identity_changed_notice) {
          void clearTargetMachineProfile(probeForm);
        }
        syncHardwareMachineFeatures(outcome.status?.features ?? null, probeForm);
        writeMachineMotion(outcome.machineLimits, probeForm);
      }
      setNotice({ tone: outcome.bannerTone, text: outcome.text });
      onLog?.("DEVICE", outcome.text, outcome.logLevel);
    } finally {
      if (mountedRef.current) setProbing(false);
    }
  };

  const handleDisconnect = async () => {
    if (modalBusy || hasActiveJob) return;
    setDisconnecting(true);
    try {
      const res = await disconnectControllerConnection(postJson);
      if (!mountedRef.current) return;
      if (!res.ok) {
        setNotice({ tone: res.busy ? "warn" : "bad", text: res.message });
        onLog?.("DEVICE", res.message, res.busy ? "warn" : "error");
        return;
      }
      setConnectionStatus?.(res.status);
      setNotice({ tone: "info", text: res.text });
      onLog?.("DEVICE", res.text, "info");
    } finally {
      if (mountedRef.current) setDisconnecting(false);
    }
  };

  const [featuresStore, setFeaturesStore] = useState(() => readMachineFeaturesStore());
  const prevConnectedRef = useRef(Boolean(connectionStatus?.connected));
  useEffect(() => {
    const nowConnected = Boolean(connectionStatus?.connected);
    if (prevConnectedRef.current && !nowConnected && !probing && !disconnecting) {
      setNotice(null);
    }
    prevConnectedRef.current = nowConnected;
  }, [connectionStatus?.connected, connectionStatus?.checkedAt, probing, disconnecting]);
  useEffect(() => {
    const onFeatures = (e) => {
      if (e?.detail) setFeaturesStore(e.detail);
    };
    window.addEventListener(MACHINE_FEATURES_EVENT, onFeatures);
    return () => window.removeEventListener(MACHINE_FEATURES_EVENT, onFeatures);
  }, []);
  const currentModalTarget = {
    connection_mode: effectiveMode,
    port: serialPort,
    baudrate,
    network_host: networkHost,
    network_telnet_port: Number(telnetPortText) >= 1 && Number(telnetPortText) <= 65535
      ? Math.round(Number(telnetPortText))
      : (Number(telnetPort) || 23),
  };
  const modalPeripherals = describeMachinePeripherals(
    resolveMachineFeaturesForTarget(featuresStore, currentModalTarget),
  );

  const currentTargetKey = connectionTargetKey(currentModalTarget);
  const isCurrentTargetConnected = Boolean(
    connectionStatus?.connected
    && (
      !connectionStatus.targetKey
      || (Boolean(currentTargetKey) && backendTargetMatchesLocal(connectionStatus.targetKey, currentTargetKey))
    ),
  );
  const channelCards = dualChannelCardsView(currentModalTarget, connectionStatus, {
    serialAvailable,
  });

  // 机器体检 · 通信速度（r108）：连上这台机器时读一次记下的结果
  const linkTarget = linkCheckTarget(currentModalTarget);
  useEffect(() => {
    if (!isCurrentTargetConnected) return undefined;
    let alive = true;
    getJson("/api/device/link-check", { timeoutMs: DEFAULT_READ_TIMEOUT_MS }).then((res) => {
      if (alive && res.ok && res.data?.success) setLinkStatus(res.data.result);
    });
    return () => {
      alive = false;
    };
  }, [isCurrentTargetConnected]);
  const linkEntry = findLinkCapacity(linkStatus, linkTarget);
  const linkText = linkCapacityText(linkEntry);
  const handleLinkCheck = async () => {
    if (modalBusy || hasActiveJob || !linkTarget) return;
    setLinkChecking(true);
    setNotice({ tone: "info", text: "正在测通信速度（只发不运动、不出光的同步指令，几秒钟）…" });
    try {
      const res = await postJson("/api/device/link-check", linkCheckBody(currentModalTarget));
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
        setNotice({ tone: "ok", text });
        onLog?.("DEVICE", text, "ok");
      } else {
        const text = `测通信速度没有完成：${res.data?.result || "未知原因"}`;
        setNotice({ tone: "bad", text });
        onLog?.("DEVICE", text, "error");
      }
    } finally {
      if (mountedRef.current) setLinkChecking(false);
    }
  };

  const statusBanner = notice
    ? notice
    : hasActiveJob
      ? {
          tone: "warn",
          text: "当前有进行中或待确认停机的任务，完工或确认停机前不能切换或断开通信链路。",
        }
      : connectionStatus?.connected === null
        ? {
            tone: "warn",
            text: `当前状态未知：${connectionStatus.summary || "设备存在运行中或待确认停机任务"}`,
          }
        : connectionStatus?.checkedAt
          ? {
              tone: connectionStatus.connected
                ? connectionStatus.liveStatus?.state === "Alarm"
                  ? "bad"
                  : "ok"
                : "bad",
              text: connectionStatus.connected
                ? (() => {
                    const live = connectionStatus.liveStatus;
                    const metrics = live?.non_idle ? formatLiveMachineMetrics(live) : "";
                    const livePart = live?.non_idle
                      ? ` · 激光机${live.label_zh || live.state}${metrics ? `（${metrics}）` : ""}`
                      : "";
                    return `当前已连接：${connectionStatus.summary || "控制器在线"}${livePart}`;
                  })()
                : `当前未连接：${connectionStatus.summary || "连接失败"}`,
            }
          : null;

  const content = (
    <div
      ref={backdropRef}
      className="mat-modal-backdrop device-conn-backdrop"
      onMouseDown={(e) => {
        backdropPressRef.current = e.button === 0 && e.target === e.currentTarget;
      }}
      onMouseUp={(e) => {
        if (e.target !== e.currentTarget) backdropPressRef.current = false;
      }}
      onClick={(e) => {
        if (backdropPressRef.current && e.target === e.currentTarget && !modalBusy) {
          onClose?.();
        }
        backdropPressRef.current = false;
      }}
    >
      <div
        ref={dialogRef}
        className="mat-modal device-conn-modal"
        id="device-connection-modal"
        role="dialog"
        aria-modal="true"
        aria-labelledby="device-conn-modal-title"
      >
        <div className="mat-modal-head">
          <h3 id="device-conn-modal-title" className="settings-heading">
            <Zap size={18} className="settings-icon" aria-hidden="true" />
            <span>设备连接</span>
          </h3>
          <button
            type="button"
            className="mat-modal-close"
            id="device-conn-close"
            onClick={onClose}
            title="关闭"
            aria-label="关闭"
            disabled={modalBusy}
          >
            <X size={16} />
          </button>
        </div>

        <div className="mat-modal-body device-conn-body">
          <p className="device-conn-lead">
            {serialAvailable
              ? "最多支持 1 台 USB 串口 + 4 台 Wi-Fi（共 5 台设备）同时连上同一台激光机同步实时动态；USB 串口电脑请在空闲时先点好连接并保持在线。"
              : "支持最多 4 台 Wi-Fi 设备（外加 1 台串口）同时连上同一台激光机同步实时动态；修改即时保存，点「连接设备」后生效。"}
          </p>

          <div
            className={`device-conn-channels${channelCards.length > 1 ? " is-dual" : ""}`}
            role="radiogroup"
            aria-label="选择通信链路"
          >
            {channelCards.map((card) => {
              const Icon = card.mode === "serial" ? Usb : Wifi;
              return (
                <button
                  key={card.mode}
                  ref={card.mode === "serial" ? serialChannelBtnRef : undefined}
                  type="button"
                  id={`conn-channel-${card.mode}`}
                  role="radio"
                  aria-checked={card.selected}
                  disabled={editLocked}
                  className={`device-conn-channel-card${card.selected ? " is-selected" : ""}${card.connected ? " is-connected" : ""}`}
                  onClick={() => {
                    if (effectiveMode !== card.mode) {
                      setConnectionMode(card.mode);
                      setNotice(null);
                    }
                  }}
                >
                  <div className="device-conn-channel-head">
                    <span className="device-conn-channel-title">
                      <Icon size={14} aria-hidden="true" />
                      <span>{card.title}</span>
                    </span>
                    {card.connected ? (
                      <span className="device-conn-channel-pill is-ok">已连接</span>
                    ) : (
                      <span className={`device-conn-channel-pill${card.mode === "serial" ? " is-rec" : ""}`}>
                        {card.badge}
                      </span>
                    )}
                  </div>
                  <div className={`device-conn-channel-target mono${card.targetReady ? "" : " is-empty"}`}>
                    {card.targetText}
                  </div>
                </button>
              );
            })}
          </div>

          {effectiveMode === "serial" ? (
            <>
              <div className="mat-field">
                <label htmlFor="conn-serial-port">串口</label>
                <div className="device-conn-inline">
                  <select
                    id="conn-serial-port"
                    value={serialPort}
                    disabled={editLocked}
                    onChange={async (e) => {
                      const selectEl = e.target;
                      const chosen = selectEl.value;
                      if (chosen === "__custom__") {
                        selectEl.value = serialPort || "";
                        const serialHint = defaultSerialPortHint();
                        const custom = await showPrompt(serialHint.prompt, {
                          title: "手动输入串口号",
                          defaultValue: serialPort || serialHint.fallback,
                          placeholder: serialHint.fallback,
                        });
                        if (custom && custom.trim()) {
                          const p = custom.trim();
                          if (!serialPorts.includes(p)) {
                            setSerialPorts((prev) => [...prev, p]);
                          }
                          setSerialPort(p);
                          setNotice(null);
                        }
                      } else {
                        setSerialPort(chosen);
                        setNotice(null);
                      }
                    }}
                    className="select-input"
                  >
                    {serialPort && !serialPorts.includes(serialPort) ? (
                      <option value={serialPort}>{serialPort}</option>
                    ) : null}
                    {serialPorts.length === 0 && !serialPort ? (
                      <option value="" disabled>未扫描或无可用串口（点右侧刷新）</option>
                    ) : (
                      serialPorts.map((p) => (
                        <option key={p} value={p}>{p}</option>
                      ))
                    )}
                    <option value="__custom__">✎ 手动输入串口…</option>
                  </select>
                  <button
                    type="button"
                    id="conn-refresh-ports"
                    className="btn btn-ghost"
                    onClick={refreshSerialPorts}
                    disabled={portsBusy || editLocked}
                    title="扫描系统可用串口"
                  >
                    <RefreshCw size={13} className={portsBusy ? "spin" : undefined} />
                    <span>刷新串口</span>
                  </button>
                </div>
              </div>

              <div className="mat-field">
                <label htmlFor="conn-baudrate">波特率</label>
                <select
                  id="conn-baudrate"
                  value={baudrate}
                  disabled={editLocked}
                  onChange={(e) => {
                    setBaudrate(Number(e.target.value));
                    setNotice(null);
                  }}
                  className="select-input mono"
                >
                  {SERIAL_BAUDRATES.map((rate) => (
                    <option key={rate} value={rate}>
                      {rate === 115200 ? "115200（默认）" : rate}
                    </option>
                  ))}
                </select>
              </div>

              <p className="wb-hint" id="wb-serial-probe-hint">
                点击“连接设备”会打开所选串口确认是不是雕刻机；部分 ESP32 / Arduino 板子打开串口时会自动重启，加工中不要连接别的串口。
              </p>
            </>
          ) : (
            <>
              <div className="device-conn-net-grid">
                <div className="mat-field">
                  <label htmlFor="conn-network-host">控制器 IP</label>
                  <input
                    ref={hostInputRef}
                    id="conn-network-host"
                    type="text"
                    placeholder="例 192.168.1.10"
                    value={networkHost}
                    disabled={editLocked}
                    onChange={(e) => {
                      setNetworkHost(e.target.value);
                      setNotice(null);
                    }}
                    onKeyDown={(e) => {
                      if (e.isComposing || e.keyCode === 229) return;
                      if (e.key === "Enter" && !editLocked) {
                        e.preventDefault();
                        void handleProbe();
                      }
                    }}
                    className="text-input mono"
                    spellCheck="false"
                    autoComplete="off"
                  />
                </div>
                <div className="mat-field">
                  <label htmlFor="conn-telnet-port">Telnet 端口</label>
                  <input
                    id="conn-telnet-port"
                    type="number"
                    min={1}
                    max={65535}
                    value={telnetPortText}
                    disabled={editLocked}
                    onChange={(e) => {
                      const raw = e.target.value;
                      setTelnetPortText(raw);
                      const num = Number(raw);
                      if (raw.trim() !== "" && Number.isFinite(num) && num >= 1 && num <= 65535) {
                        setTelnetPort(Math.round(num));
                      }
                      setNotice(null);
                    }}
                    onKeyDown={(e) => {
                      if (e.isComposing || e.keyCode === 229) return;
                      if (e.key === "Enter" && !editLocked) {
                        e.preventDefault();
                        void handleProbe();
                      }
                    }}
                    onBlur={() => {
                      const num = Number(telnetPortText);
                      if (telnetPortText.trim() === "" || !Number.isFinite(num) || num < 1 || num > 65535) {
                        setTelnetPortText(String(telnetPort || 23));
                      }
                    }}
                    className="text-input mono"
                  />
                </div>
              </div>

              {discoveredChoices.length > 1 ? (
                <div className="mat-field">
                  <label htmlFor="wb-discovered-controllers">选择发现的雕刻机</label>
                  <select
                    className="select-input"
                    id="wb-discovered-controllers"
                    disabled={editLocked}
                    value={
                      discoveredChoices.find((c) => c.ip === networkHost && c.telnet_port === telnetPort)
                        ? `${networkHost}:${telnetPort}`
                        : ""
                    }
                    onChange={(e) => {
                      const picked = discoveredChoices.find((c) => `${c.ip}:${c.telnet_port}` === e.target.value);
                      if (picked) {
                        pickController(picked);
                        setNotice(null);
                      }
                    }}
                  >
                    <option value="" disabled>找到 {discoveredChoices.length} 台，请选择…</option>
                    {discoveredChoices.map((c) => (
                      <option key={`${c.ip}:${c.telnet_port}`} value={`${c.ip}:${c.telnet_port}`}>
                        {controllerLabel(c)}
                      </option>
                    ))}
                  </select>
                </div>
              ) : null}
            </>
          )}

          <div className="wb-link-actions device-conn-actions-row">
            {effectiveMode === "network" ? (
              <button
                type="button"
                id="conn-discover-btn"
                className="btn btn-ghost"
                onClick={handleDiscover}
                disabled={editLocked}
                title="查找局域网里的设备（mDNS + 本网段 23 端口），逐台发送只读状态查询，只列出按 GRBL / FluidNC 回应的雕刻机"
              >
                <RefreshCw size={13} className={`wb-icon${discovering ? " spin" : ""}`} />
                <span>{discovering ? "扫描中…" : "扫描局域网"}</span>
              </button>
            ) : null}
            {connectionStatus?.connected ? (
              <button
                type="button"
                id="conn-disconnect-btn"
                className="btn btn-ghost"
                onClick={handleDisconnect}
                disabled={editLocked}
                title="断开当前激光机连接"
              >
                <Unlink size={13} className="wb-icon" />
                <span>{disconnecting ? "断开中…" : "断开连接"}</span>
              </button>
            ) : null}
            <button
              type="button"
              id="conn-probe-btn"
              className="btn btn-hud-primary wb-btn"
              onClick={handleProbe}
              disabled={editLocked}
            >
              <Link2 size={14} className="wb-icon" />
              <span>
                {probing
                  ? "连接中…"
                  : isCurrentTargetConnected
                    ? "重新检测"
                    : "连接设备"}
              </span>
            </button>
          </div>

          {statusBanner ? (
            <div
              id="conn-probe-status"
              role="status"
              className={`device-conn-status is-${statusBanner.tone}`}
            >
              {statusBanner.tone === "ok" ? (
                <CheckCircle2 size={15} aria-hidden="true" />
              ) : statusBanner.tone === "bad" || statusBanner.tone === "warn" ? (
                <AlertTriangle size={15} aria-hidden="true" />
              ) : null}
              <span>{statusBanner.text}</span>
            </div>
          ) : null}

          {modalPeripherals ? (
            <div className="wb-params-hint" id="conn-machine-peripherals">
              <div>
                {modalPeripherals.airAssistLabel ? `气泵：${modalPeripherals.airAssistLabel}` : ""}
                {modalPeripherals.airAssistLabel && modalPeripherals.speedMap ? " · " : ""}
                {modalPeripherals.speedMap ? (
                  <span>
                    功率映射：<code>{modalPeripherals.speedMap}</code>
                  </span>
                ) : null}
              </div>
              {modalPeripherals.speedMapWarning ? (
                <div id="conn-speed-map-warning" role="note" style={{ color: "var(--ob-amber, #f59e0b)", marginTop: "4px" }}>
                  {modalPeripherals.speedMapWarning}
                </div>
              ) : null}
            </div>
          ) : null}

          {isCurrentTargetConnected && linkTarget ? (
            <div className="device-conn-checkup" id="conn-link-check">
              <div className="device-conn-checkup-text">
                <strong>机器体检 · 通信速度</strong>
                <span id="conn-link-check-result">
                  {linkText || "还没测过。测一下，生成照片时会按这台机器的通信能力提示合适的速度。"}
                </span>
              </div>
              <button
                type="button"
                id="conn-link-check-btn"
                className="btn btn-ghost"
                onClick={handleLinkCheck}
                disabled={editLocked}
                title="只发停顿 0 秒的同步指令（G4 P0），激光头不动、不出光，几秒钟测完"
              >
                <Activity size={13} className={`wb-icon${linkChecking ? " spin" : ""}`} />
                <span>{linkChecking ? "测量中…" : linkText ? "重新测" : "测通信速度"}</span>
              </button>
            </div>
          ) : null}
        </div>

        <div className="mat-modal-foot">
          <button
            type="button"
            className="btn btn-ghost"
            onClick={onClose}
            disabled={modalBusy}
          >
            完成
          </button>
        </div>
      </div>
    </div>
  );

  return typeof document !== "undefined" && document.body
    ? createPortal(content, document.body)
    : content;
}
