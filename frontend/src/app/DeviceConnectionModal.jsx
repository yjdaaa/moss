import React, { useEffect, useRef, useState } from "react";
import { Button, CardBlock, Field, Group, LinkButton, Row, Sheet, Tile } from "../ui/index.js";
import "../features/device/laser.css";
import "./deviceConnectionModal.css";
import { AlertTriangle, CheckCircle2, ChevronDown, RefreshCw, Usb, Wifi } from "lucide-react";
import { DEFAULT_READ_TIMEOUT_MS, getJson, postJson } from "../api/client.js";
import { showPrompt } from "../ui/appDialog.js";
import { controllerLabel, discoveryOutcome } from "../shared/device/controllerDiscovery.js";
import {
  MACHINE_FEATURES_EVENT,
  SERIAL_BAUDRATES,
  backendTargetMatchesLocal,
  connectionTargetKey,
  disconnectControllerConnection,
  dualChannelCardsView,
  isHostSerialAvailable,
  formatNetworkTargetHost,
  normalizeSerialPort,
  probeControllerConnection,
  readMachineFeaturesStore,
  resolveMachineFeaturesForTarget,
  syncHardwareMachineFeatures,
  syncHardwareWorkspaceLimits,
} from "../shared/device/deviceConnection.js";
import { writeMachineMotion } from "../shared/materials/fillOptions.js";
import { findLinkCapacity, linkCapacityText, linkCheckTarget } from "../shared/device/linkCheck.js";
import {
  applyAuthoritativeMachineProfilesSnapshot,
  clearTargetMachineProfile,
} from "../shared/device/machineProfileSync.js";
import { defaultSerialPortHint } from "../shared/lib/platform.js";
import { formatLiveMachineMetrics } from "../state/hardwareStatus.js";
import { describeMachinePeripherals } from "../features/twin/twinState.js";
import { useDeviceConnection } from "../shared/device/useDeviceConnection.js";

/**
 * 全局统一“设备连接”面板（2026-11-23 r58）：
 * - 点击顶栏硬件状态胶囊、雕刻机页「连接设置」或创作画板「修改连接」打开同一面板；
 * - 打开面板、切换连接方式、修改 IP / 端口 / 串口均不自动发起连接或握手探测；
 * - 「扫描局域网」与「握手探测」仅在用户点击对应按钮时执行，不发送 G-code、不触发运动。
 */
export function DeviceConnectionModal(props) {
  if (!props.visible) return null;
  return <DeviceConnectionModalBody {...props} />;
}

function DeviceConnectionModalBody({
  onClose,
  onNavigate = null,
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
      ? `serial:${normalizeSerialPort(serialPort)}:${baudrate}`
      : `network:${formatNetworkTargetHost(networkHost)}:${telnetPort}`;
  const probeEpochRef = useRef(0);
  useEffect(() => {
    probeEpochRef.current += 1;
  }, [targetKey]);

  const mountedRef = useRef(true);
  const [linkStatus, setLinkStatus] = useState(null);
  const modalBusy = discovering || probing || disconnecting;
  const editLocked = modalBusy || Boolean(hasActiveJob);


  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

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
        if (outcome.machineProfiles) {
          applyAuthoritativeMachineProfilesSnapshot(outcome.machineProfiles);
        }
        const synced = syncHardwareWorkspaceLimits(outcome.machineLimits, probeForm, undefined, outcome.handshakeMeta);
        if (!outcome.profileClearedByBackend && synced?.identity_changed_notice) {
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

  // 机器体检 · 通信速度（r108）：连上这台机器时读一次记下的结果，测量入口在「设置 › 高级」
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
  const handleGotoAiCheckup = () => {
    if (modalBusy) return;
    onClose?.();
    if (typeof onNavigate === "function") {
      onNavigate("/settings/advanced");
    } else if (typeof window !== "undefined") {
      window.history.pushState({}, "", "/settings/advanced");
      window.dispatchEvent(new PopStateEvent("popstate"));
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
          && (!connectionStatus.connected
            || connectionStatus.liveStatus?.state === "Alarm"
            || Boolean(connectionStatus.liveStatus?.non_idle))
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
                    return `${connectionStatus.summary || "已连接"}${livePart}`;
                  })()
                : `当前未连接：${connectionStatus.summary || "连接失败"}`,
            }
          : null;

  const enterToProbe = (event) => {
    if (event.nativeEvent?.isComposing || event.keyCode === 229 || editLocked) return;
    if (event.key === "Enter") {
      event.preventDefault();
      void handleProbe();
    }
  };

  return (
    <Sheet open size="sm" layer="conn" id="device-connection-modal" className="m-laser-connect"
      title="连接雕刻机" canClose={!modalBusy} onClose={onClose} headerRight={null}
      headerLeft={<LinkButton id="device-conn-close" disabled={modalBusy} onClick={onClose}>完成</LinkButton>}
      footer={<>
        {connectionStatus?.connected && (
          <Button id="conn-disconnect-btn" disabled={editLocked} busy={disconnecting} onClick={handleDisconnect}>断开连接</Button>
        )}
        <Button variant="pri" id="conn-probe-btn" disabled={editLocked} busy={probing} onClick={handleProbe}>
          {probing ? "连接中…" : isCurrentTargetConnected ? "重新检测" : "连接设备"}
        </Button>
      </>}
    >
      {statusBanner && (
        <Group>
          <CardBlock id="conn-probe-status" role="status" className={`m-laser-notice is-${statusBanner.tone}`}>
            {statusBanner.tone === "ok" ? <CheckCircle2 /> : statusBanner.tone !== "info" && <AlertTriangle />}
            <span>{statusBanner.text}</span>
          </CardBlock>
        </Group>
      )}
      {channelCards.length > 1 && (
        <Group label="连接方式" role="radiogroup" aria-label="选择通信链路">
          {channelCards.map((card) => (
            <Row key={card.mode} id={`conn-channel-${card.mode}`} role="radio" aria-checked={card.selected}
              tile={<Tile tone={card.selected ? "blue" : "gray"} icon={card.mode === "serial" ? <Usb /> : <Wifi />} />}
              title={card.title} subtitle={card.targetText} value={card.connected ? "已连接" : card.badge}
              disabled={editLocked} selected={card.selected}
              onClick={() => {
                if (effectiveMode !== card.mode) {
                  setConnectionMode(card.mode);
                  setNotice(null);
                }
              }} />
          ))}
        </Group>
      )}
      {effectiveMode === "serial" ? (
        <Group label="插 USB 线连接" note={<span id="wb-serial-probe-hint">连接时会打开所选串口，部分控制板可能自动重启；请尽量在空闲时连好并保持在线（同机最多 1 串口 + 4 Wi-Fi）。</span>}>
          <CardBlock>
            <label htmlFor="conn-serial-port">USB 串口</label>
            <div className="m-conn-select-wrap">
              <select id="conn-serial-port" value={serialPort} disabled={editLocked}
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
              >
                {serialPort && !serialPorts.includes(serialPort) && <option value={serialPort}>{serialPort}</option>}
                {!serialPorts.length && !serialPort && <option value="" disabled>请先刷新串口或手动输入</option>}
                {serialPorts.map((port) => <option key={port} value={port}>{port}</option>)}
                <option value="__custom__">手动输入串口…</option>
              </select>
              <ChevronDown className="m-conn-select-chev" aria-hidden="true" />
            </div>
          </CardBlock>
          <Row id="conn-refresh-ports" title={portsBusy ? "正在找串口…" : "刷新串口"} tile={<Tile tone="gray" icon={<RefreshCw />} />}
            disabled={portsBusy || editLocked} onClick={refreshSerialPorts} chevron />
          <CardBlock>
            <label htmlFor="conn-baudrate">通信速率（波特率）</label>
            <div className="m-conn-select-wrap">
              <select id="conn-baudrate" value={baudrate} disabled={editLocked}
                onChange={(e) => { setBaudrate(Number(e.target.value)); setNotice(null); }}>
                {SERIAL_BAUDRATES.map((rate) => (
                  <option key={rate} value={rate}>{rate === 115200 ? "115200（默认）" : rate}</option>
                ))}
              </select>
              <ChevronDown className="m-conn-select-chev" aria-hidden="true" />
            </div>
          </CardBlock>
        </Group>
      ) : (
        <>
          <Group note="找不到时，看看机器开没开，是不是和电脑连着同一个 Wi-Fi。">
            <Row id="conn-discover-btn" title={discovering ? "正在找机器…" : "找局域网里的雕刻机"}
              tile={<Tile tone="blue" icon={<RefreshCw />} />} subtitle="只查设备状态，不会移动激光头"
              onClick={handleDiscover} disabled={editLocked} chevron />
            {discoveredChoices.length > 1 && (
              <CardBlock>
                <label htmlFor="wb-discovered-controllers">选择发现的雕刻机</label>
                <div className="m-conn-select-wrap">
                  <select id="wb-discovered-controllers" disabled={editLocked}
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
                      <option key={`${c.ip}:${c.telnet_port}`} value={`${c.ip}:${c.telnet_port}`}>{controllerLabel(c)}</option>
                    ))}
                  </select>
                  <ChevronDown className="m-conn-select-chev" aria-hidden="true" />
                </div>
              </CardBlock>
            )}
          </Group>
          <Group label="自己填地址">
            <CardBlock className="m-laser-address">
              <Field id="conn-network-host" label="机器地址" placeholder="控制器 IP" value={networkHost}
                disabled={editLocked} spellCheck={false} autoComplete="off" onKeyDown={enterToProbe}
                onChange={(value) => { setNetworkHost(value); setNotice(null); }} />
              <Field id="conn-telnet-port" label="端口" type="number" min={1} max={65535}
                value={telnetPortText} disabled={editLocked} onKeyDown={enterToProbe}
                onChange={(raw) => {
                  setTelnetPortText(raw);
                  const num = Number(raw);
                  if (num >= 1 && num <= 65535) setTelnetPort(Math.round(num));
                  setNotice(null);
                }}
                onBlur={() => {
                  const num = Number(telnetPortText);
                  if (!Number.isFinite(num) || num < 1 || num > 65535) setTelnetPortText(String(telnetPort || 23));
                }} />
            </CardBlock>
          </Group>
        </>
      )}
      {isCurrentTargetConnected && modalPeripherals && (
        <Group id="conn-machine-peripherals">
          <Row title="气泵" subtitle={modalPeripherals.airAssistLabel || "未知"} />
          <Row title="功率映射" subtitle={modalPeripherals.speedMap || "未知"} />
          {modalPeripherals.speedMapWarning && <CardBlock id="conn-speed-map-warning" role="note">{modalPeripherals.speedMapWarning}</CardBlock>}
        </Group>
      )}
      {isCurrentTargetConnected && linkTarget && (
        <Group id="conn-link-check">
          <Row
            id="conn-link-check-goto"
            title="通信速度"
            subtitle={<span id="conn-link-check-result">{linkText || "还没测过"}</span>}
            value="去机器体检测一下"
            onClick={handleGotoAiCheckup}
            disabled={modalBusy}
            chevron
          />
        </Group>
      )}
    </Sheet>
  );
}
