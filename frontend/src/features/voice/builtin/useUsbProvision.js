import { useCallback, useEffect, useRef, useState } from "react";
import { showChoice } from "../../../ui/appDialog.js";
import { detectClientOs } from "../../../shared/lib/platform.js";
import { voiceApi } from "../../../shared/voice/voiceApi.js";
import { voiceErrorText } from "../../../shared/voice/voiceState.js";
import { useVoiceDirty, useVoiceSurfaceVisible } from "../../../ui/VoiceLayout.jsx";
import {
  USB_CHECKIN_POLL_MS,
  USB_CHECKIN_TIMEOUT_MS,
  applyPickedWifi,
  buildUsbProvisionWritePayload,
  canOpenWifiSettings,
  createDraftFromInspect,
  currentWifiFillNotice,
  deriveWsUrlForMoss,
  evaluateBoardCheckin,
  hostWifiProblem,
  formatUsbWriteConfirmText,
  isRecognizedXiaozhiInspect,
  pickDefaultUsbPort,
  pickedWifiNotice,
  validateUsbProvisionDraft,
} from "./usbProvisionModel.js";

const ESPRESSIF_USB_VID = 0x303a;
const PORT_AUTOSCAN_MS = 4_000;

// 仅在当前进程内存中记住最近一次成功写入的 Wi-Fi，方便连续给多台小智配网；关闭或刷新即清，不落盘
let lastWrittenWifiSession = null;

export function clearLastWrittenWifiSession() {
  lastWrittenWifiSession = null;
}

export const DEVICE_STATUS_LABELS = {
  allowed: "已允许",
  pending: "待允许",
  revoked: "已撤销",
};

/** 小智 USB 配网向导的状态与动作钩子（插线 → 选 Wi-Fi → 填密码写入 → 配好报到）。 */
export function useUsbProvision({ serviceStatus, onSetStatus }) {
  const surfaceVisible = useVoiceSurfaceVisible();
  const surfaceVisibleRef = useRef(surfaceVisible);
  surfaceVisibleRef.current = surfaceVisible;
  const [step, setStep] = useState(0);
  const [advancedOpen, setAdvancedOpen] = useState(false);
  const [ports, setPorts] = useState([]);
  const [laserBusy, setLaserBusy] = useState(false);
  const [selectedPort, setSelectedPort] = useState("");
  const [busy, setBusy] = useState("");
  const [busyElapsedSec, setBusyElapsedSec] = useState(0);
  const [errText, setErrText] = useState("");
  const [noticeText, setNoticeText] = useState("");
  const [inspectData, setInspectData] = useState(null);
  const [draft, setDraft] = useState(() => createDraftFromInspect(null, serviceStatus));
  const [pendingWrite, setPendingWrite] = useState(null);
  const [startingService, setStartingService] = useState(false);
  const [checkin, setCheckin] = useState(null);
  const [lastWifi, setLastWifi] = useState(() => lastWrittenWifiSession);
  // 本机 Wi-Fi 读取：不占后端配网锁，与读板子 / 写入互不阻塞，单独记忙碌状态
  const [wifiBusy, setWifiBusy] = useState("");
  const [wifiNotice, setWifiNotice] = useState(null);
  const [wifiScan, setWifiScan] = useState(null);
  const wifiSeqRef = useRef(0);
  const ssidInputRef = useRef(null);
  // 去系统设置后切回 MOSS 时要自动重查的动作（wifi_current / wifi_scan）
  const pendingRecheckRef = useRef("");
  const lastWifiActionRef = useRef("wifi_current");
  // macOS 第一次“还没问过”时系统会自己弹授权框，不再叠一个 MOSS 弹窗
  const systemPromptSeenRef = useRef(false);
  const queryHostWifiRef = useRef(null);
  const wifiBusyRef = useRef("");
  wifiBusyRef.current = wifiBusy;

  const mountedRef = useRef(true);
  const inFlightRef = useRef(false);
  const silentPortsInFlightRef = useRef(false);
  const requestSeqRef = useRef(0);
  const userPickedPortRef = useRef(false);
  const cardRef = useRef(null);
  const portSelectRef = useRef(null);
  const portsRef = useRef(ports);
  portsRef.current = ports;
  const busyRef = useRef(busy);
  busyRef.current = busy;
  const inspectDataRef = useRef(inspectData);
  inspectDataRef.current = inspectData;
  const selectedPortRef = useRef(selectedPort);
  selectedPortRef.current = selectedPort;
  const serviceStatusRef = useRef(serviceStatus);
  serviceStatusRef.current = serviceStatus;
  const otaTouchedRef = useRef(false);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      inFlightRef.current = false;
      silentPortsInFlightRef.current = false;
      requestSeqRef.current += 1;
    };
  }, []);

  // 读取 / 写入期间按秒更新分阶段提示
  useEffect(() => {
    if (busy !== "inspect" && busy !== "write") {
      setBusyElapsedSec(0);
      return;
    }
    setBusyElapsedSec(0);
    const timer = window.setInterval(() => {
      setBusyElapsedSec((prev) => prev + 1);
    }, 1000);
    return () => window.clearInterval(timer);
  }, [busy]);

  // 服务状态晚于卡片挂载返回时，若尚未读取板子且用户未手动改过 OTA，同步填入默认本机地址
  useEffect(() => {
    const suggested = serviceStatus?.ota_ip_url || serviceStatus?.ota_url || "";
    if (!suggested || inspectData || otaTouchedRef.current) return;
    setDraft((prev) => (prev.otaUrl ? prev : { ...prev, otaUrl: suggested }));
  }, [serviceStatus?.ota_ip_url, serviceStatus?.ota_url, inspectData]);

  const otaIpUrlsKey = Array.isArray(serviceStatus?.ota_ip_urls)
    ? serviceStatus.ota_ip_urls.join("|")
    : "";

  // 服务端端口或本机 OTA 地址变更后，撤销旧端口计算出的待确认写入状态
  useEffect(() => {
    setPendingWrite(null);
  }, [
    serviceStatus?.ws_port,
    serviceStatus?.http_port,
    serviceStatus?.ota_ip_url,
    serviceStatus?.ota_url,
    otaIpUrlsKey,
  ]);

  // 跳转触发 lazy 展开时，若首次聚焦被“扫描中禁用”的串口选框，待扫描完成解锁后把焦点交回串口选框
  useEffect(() => {
    if (!busy && ports.length > 0 && cardRef.current && document.activeElement === cardRef.current) {
      portSelectRef.current?.focus({ preventScroll: true });
    }
  }, [busy, ports.length]);

  const resetBoardDraft = useCallback(() => {
    otaTouchedRef.current = false;
    setInspectData(null);
    setPendingWrite(null);
    setCheckin(null);
    setNoticeText("");
    setDraft(createDraftFromInspect(null, serviceStatusRef.current));
    setStep(0);
  }, []);

  const loadPorts = useCallback(
    async ({ silent = false } = {}) => {
      if (silent) {
        if (inFlightRef.current || silentPortsInFlightRef.current) return;
        silentPortsInFlightRef.current = true;
      } else {
        if (inFlightRef.current) return;
        inFlightRef.current = true;
        setBusy("ports");
        setErrText("");
        setPendingWrite(null);
      }
      const seq = silent ? requestSeqRef.current : ++requestSeqRef.current;
      try {
        const res = await voiceApi.usbProvision({ action: "ports" });
        if (!mountedRef.current || requestSeqRef.current !== seq) return;
        if (silent && inFlightRef.current) return;
        const list = Array.isArray(res?.ports) ? res.ports : [];
        const prevPort = selectedPortRef.current;
        const prevPortNames = new Set(portsRef.current.map((p) => p.port_name));
        const prevPortItem = list.find((p) => p.port_name === prevPort && !p.is_laser_port);
        // 后台发现新插上的乐鑫原生 USB 口且用户未手动指定别的串口时，自动切过去
        const newlyPluggedEsp =
          silent &&
          !userPickedPortRef.current &&
          (!prevPortItem || prevPortItem.vid !== ESPRESSIF_USB_VID) &&
          list.some(
            (p) =>
              p.vid === ESPRESSIF_USB_VID &&
              !p.is_laser_port &&
              !prevPortNames.has(p.port_name),
          );
        const nextPort =
          prevPortItem && !newlyPluggedEsp ? prevPort : pickDefaultUsbPort(list);
        setPorts(list);
        setLaserBusy(Boolean(res?.laser_busy));
        setSelectedPort(nextPort);
        if (nextPort !== prevPort) {
          if (inspectDataRef.current) {
            resetBoardDraft();
          } else {
            // 尚未读取板子时切口或后台新插上串口，保留用户已先填好的 Wi-Fi / 密码 / OTA 草稿
            setPendingWrite(null);
            setCheckin(null);
          }
        }
      } catch (error) {
        if (silent || !mountedRef.current || requestSeqRef.current !== seq) return;
        setNoticeText("");
        setErrText(voiceErrorText(error));
      } finally {
        if (silent) {
          silentPortsInFlightRef.current = false;
        } else if (requestSeqRef.current === seq) {
          inFlightRef.current = false;
          if (mountedRef.current) setBusy("");
        }
      }
    },
    [resetBoardDraft],
  );

  useEffect(() => {
    void loadPorts();
  }, [loadPorts]);

  const baselineDraft = inspectData ? createDraftFromInspect(inspectData, serviceStatus) : null;
  const usbDirty = inspectData
    ? JSON.stringify(draft) !== JSON.stringify(baselineDraft)
    : Boolean(draft.newSsid.trim() || draft.newPassword);
  useVoiceDirty(usbDirty);

  // 还没检测到任何串口且尚未读取板子时，每 4 秒后台扫一次（仅在当前分组展开可见时运行）
  useEffect(() => {
    if (!surfaceVisible || ports.length > 0 || inspectData || busy) return;
    const timer = window.setInterval(() => {
      if (document.visibilityState === "hidden" || !surfaceVisibleRef.current) return;
      void loadPorts({ silent: true });
    }, PORT_AUTOSCAN_MS);
    return () => window.clearInterval(timer);
  }, [surfaceVisible, ports.length, inspectData, busy, loadPorts]);

  const loadPortsRef = useRef(loadPorts);
  loadPortsRef.current = loadPorts;

  const updateDraft = useCallback((updater) => {
    setPendingWrite(null);
    setDraft(updater);
  }, []);

  const selectPort = (nextPort) => {
    userPickedPortRef.current = true;
    setSelectedPort(nextPort);
    if (inspectDataRef.current) {
      resetBoardDraft();
    } else {
      setPendingWrite(null);
      setCheckin(null);
    }
    setErrText("");
  };

  const inspectBoard = async () => {
    if (!selectedPort || busy || inFlightRef.current) return;
    inFlightRef.current = true;
    const seq = ++requestSeqRef.current;
    setBusy("inspect");
    setErrText("");
    setNoticeText("");
    setPendingWrite(null);
    setCheckin(null);
    try {
      const res = await voiceApi.usbProvision({
        action: "inspect",
        port: selectedPort,
      });
      if (!mountedRef.current || requestSeqRef.current !== seq) return;
      otaTouchedRef.current = true;
      setInspectData(res);
      setDraft(createDraftFromInspect(res, serviceStatusRef.current));
      setNoticeText("已读取小智板子当前配置（原 Wi-Fi 密码不回显）。");
      if (isRecognizedXiaozhiInspect(res)) {
        setStep(1);
      }
    } catch (error) {
      if (!mountedRef.current || requestSeqRef.current !== seq) return;
      setNoticeText("");
      setErrText(voiceErrorText(error));
    } finally {
      if (requestSeqRef.current === seq) {
        inFlightRef.current = false;
        if (mountedRef.current) setBusy("");
      }
    }
  };

  const recognizedXiaozhi = isRecognizedXiaozhiInspect(inspectData);

  const requestWrite = () => {
    if (!inspectData || busy || laserBusy) return;
    if (!recognizedXiaozhi) {
      setPendingWrite(null);
      setNoticeText("");
      setErrText("该设备分区表与配置区中未检出小智固件特征，已阻止写入以防误刷其他开发板。");
      return;
    }
    const validationError = validateUsbProvisionDraft(draft);
    if (validationError) {
      setPendingWrite(null);
      setNoticeText("");
      setErrText(validationError);
      return;
    }
    const wsUrl = deriveWsUrlForMoss(draft.otaUrl, serviceStatus);
    const payload = buildUsbProvisionWritePayload({
      port: selectedPort,
      inspectData,
      draft,
      wsUrl,
    });
    const confirmLines = formatUsbWriteConfirmText({ port: selectedPort, inspectData, payload })
      .split("\n")
      .map((line) => line.trim())
      .filter((line) => line && !line.startsWith("写入后小智将自动重启生效"));
    setErrText("");
    setNoticeText("");
    setPendingWrite({ payload, confirmLines });
  };

  const confirmWrite = async () => {
    if (!pendingWrite || !inspectData || busy || laserBusy || inFlightRef.current) return;
    inFlightRef.current = true;
    const seq = ++requestSeqRef.current;
    const { payload } = pendingWrite;
    const preSessionIds = Array.isArray(serviceStatusRef.current?.sessions)
      ? serviceStatusRef.current.sessions.map((s) => s?.session_id).filter(Boolean)
      : [];
    setPendingWrite(null);
    setCheckin(null);
    setBusy("write");
    setErrText("");
    setNoticeText("");
    try {
      const res = await voiceApi.usbProvision(payload);
      if (!mountedRef.current || requestSeqRef.current !== seq) return;
      setInspectData(res);
      setDraft(createDraftFromInspect(res, serviceStatusRef.current));
      if (payload.patch?.new_wifi?.ssid) {
        lastWrittenWifiSession = {
          ssid: payload.patch.new_wifi.ssid,
          password: payload.patch.new_wifi.password || "",
        };
        setLastWifi(lastWrittenWifiSession);
      }
      const notes = ["已写入 NVS 并回读校验无误，小智板子正在重启，几秒后会连上 Wi-Fi 并向 MOSS 报到。"];
      if (res?.auto_allow_skipped) notes.push(res.auto_allow_skipped);
      if (res?.reset_warning) {
        notes.push(`配置已写好，但板子没能自动重启（${res.reset_warning}），请手动按一下 RST 键。`);
      }
      setNoticeText(notes.join(" "));
      let latestStatus = serviceStatusRef.current;
      let statusFetched = false;
      try {
        const nextStatus = await voiceApi.builtinStatus();
        if (mountedRef.current && requestSeqRef.current === seq && nextStatus) {
          latestStatus = nextStatus;
          statusFetched = true;
          if (typeof onSetStatus === "function") onSetStatus(nextStatus);
        }
      } catch {
        // 忽略后台状态刷新失败
      }
      if (!mountedRef.current || requestSeqRef.current !== seq) return;
      const mac = String(res?.device?.mac_address || "").toLowerCase();
      const pointsToMoss = Boolean(deriveWsUrlForMoss(payload.patch?.ota_url, latestStatus));
      if (mac && pointsToMoss) {
        // 合并写前与写后瞬间的在线会话：写入刚复位时服务端可能还留着旧 TCP 半开会话，不能误判为新上线
        const postSessionIds = Array.isArray(latestStatus?.sessions)
          ? latestStatus.sessions.map((s) => s?.session_id).filter(Boolean)
          : [];
        const mergedPreSessions = Array.from(new Set([...preSessionIds, ...postSessionIds]));
        const matched = Array.isArray(latestStatus?.devices)
          ? latestStatus.devices.find((d) => String(d?.device_id || "").toLowerCase() === mac)
          : null;
        // 写后状态拉取失败时用当前秒数抬高基线，避免老设备 bind_usb_voice_device 刷新的 last_seen 被误判为新 OTA 报到
        const baselineLastSeen = statusFetched
          ? Number(matched?.last_seen || 0)
          : Math.max(Number(matched?.last_seen || 0), Date.now() / 1000);
        setCheckin({
          mac,
          chip: res?.device?.chip || "",
          baselineLastSeen,
          preSessionIds: mergedPreSessions,
          retrySeq: 0,
          timedOut: false,
        });
      }
      setStep(3);
    } catch (error) {
      if (!mountedRef.current || requestSeqRef.current !== seq) return;
      setNoticeText("");
      setErrText(voiceErrorText(error));
    } finally {
      if (requestSeqRef.current === seq) {
        inFlightRef.current = false;
        if (mountedRef.current) setBusy("");
      }
    }
  };

  const startBuiltinService = async () => {
    if (startingService) return;
    setStartingService(true);
    setErrText("");
    try {
      const next = await voiceApi.builtinStart();
      if (!mountedRef.current) return;
      if (next && typeof onSetStatus === "function") onSetStatus(next);
      // 启动服务后如果刚才写过板子，清零超时并重新开启 20 秒报到跟踪
      setCheckin((prev) =>
        prev ? { ...prev, retrySeq: (prev.retrySeq || 0) + 1, timedOut: false } : prev,
      );
    } catch (error) {
      if (!mountedRef.current) return;
      setErrText(`启动内置语音服务失败：${voiceErrorText(error)}`);
    } finally {
      if (mountedRef.current) setStartingService(false);
    }
  };

  const focusSsidInput = () => {
    window.setTimeout(() => ssidInputRef.current?.focus(), 0);
  };

  const problemNotice = (problem, text) => ({
    tone: "warn",
    text,
    settingsTarget: canOpenWifiSettings(detectClientOs()) ? problem.target : "",
    recheck: true,
  });

  const openWifiSettings = async (target) => {
    try {
      await voiceApi.usbProvision({ action: "open_wifi_settings", target });
      if (!mountedRef.current) return;
      pendingRecheckRef.current = lastWifiActionRef.current;
      setWifiNotice({
        tone: "ok",
        text: "已打开系统设置。打开权限或 Wi-Fi 后切回 MOSS，会自动重新检查。",
        recheck: true,
      });
    } catch (error) {
      if (!mountedRef.current) return;
      setWifiNotice({ tone: "bad", text: voiceErrorText(error), recheck: true });
    }
  };

  const offerSystemSettings = async (problem) => {
    const manualText = `${problem.message} 现在可以先手动输入 Wi-Fi 名称。`;
    if (!canOpenWifiSettings(detectClientOs())) {
      setWifiNotice({ tone: "warn", text: manualText, recheck: true });
      focusSsidInput();
      return;
    }
    const choice = await showChoice(problem.message, {
      title: problem.title,
      tone: "warning",
      confirmText: "去系统设置打开",
      cancelText: "手动输入",
    });
    if (!mountedRef.current) return;
    if (choice === "confirm") {
      await openWifiSettings(problem.target);
      return;
    }
    setWifiNotice(
      problemNotice(problem, "已改为手动输入。之后想让 MOSS 自动读取，可以随时去系统设置打开。"),
    );
    if (choice === "cancel") focusSsidInput();
  };

  const queryHostWifi = async (action, { auto = false } = {}) => {
    if (wifiBusy) return;
    lastWifiActionRef.current = action;
    const seq = ++wifiSeqRef.current;
    setWifiBusy(action);
    setWifiNotice(null);
    let problem = null;
    try {
      const res = await voiceApi.usbProvision({ action });
      if (!mountedRef.current || wifiSeqRef.current !== seq) return;
      problem = hostWifiProblem(res, null);
      if (problem?.permission === "not_determined" && !systemPromptSeenRef.current) {
        systemPromptSeenRef.current = true;
        pendingRecheckRef.current = action;
        setWifiNotice(
          problemNotice(problem, "请在系统弹出的授权框里点“允许”，MOSS 会自动重新读取。"),
        );
        return;
      }
      if (!problem) {
        const chip = inspectData?.device?.chip;
        if (action === "wifi_current") {
          if (res?.current?.ssid) {
            updateDraft((prev) => applyPickedWifi(prev, res.current));
            setWifiNotice({ tone: "ok", text: currentWifiFillNotice(res.current, chip) });
          } else {
            setWifiNotice({
              tone: "warn",
              text: res?.hint || "没读到电脑当前连接的 Wi-Fi，请手动输入。",
            });
          }
        } else {
          const list = Array.isArray(res?.networks) ? res.networks : [];
          setWifiScan(list);
          if (res?.hint) setWifiNotice({ tone: list.length ? "ok" : "warn", text: res.hint });
        }
      }
    } catch (error) {
      if (!mountedRef.current || wifiSeqRef.current !== seq) return;
      problem = hostWifiProblem(null, error);
      if (!problem) setWifiNotice({ tone: "bad", text: voiceErrorText(error) });
    } finally {
      if (wifiSeqRef.current === seq && mountedRef.current) setWifiBusy("");
    }
    if (!problem || !mountedRef.current) return;
    if (auto) {
      setWifiNotice(problemNotice(problem, `还没读到 Wi-Fi 名称。${problem.message}`));
    } else {
      await offerSystemSettings(problem);
    }
  };
  queryHostWifiRef.current = queryHostWifi;

  useEffect(() => {
    const onBack = () => {
      if (document.visibilityState === "hidden") return;
      const action = pendingRecheckRef.current;
      if (action) {
        if (wifiBusyRef.current) return;
        pendingRecheckRef.current = "";
        void queryHostWifiRef.current?.(action, { auto: true });
        return;
      }
      if (!surfaceVisibleRef.current) return;
      if (!busyRef.current && !inFlightRef.current && !inspectDataRef.current && !wifiBusyRef.current) {
        void loadPortsRef.current?.({ silent: true });
      }
    };
    window.addEventListener("focus", onBack);
    document.addEventListener("visibilitychange", onBack);
    return () => {
      window.removeEventListener("focus", onBack);
      document.removeEventListener("visibilitychange", onBack);
    };
  }, []);

  const checkinView = evaluateBoardCheckin(serviceStatus, checkin);
  const checkinPolling = Boolean(
    checkin && checkinView && (checkinView.phase === "waiting" || checkinView.phase === "ota_seen"),
  );
  const checkinRetrySeq = checkin?.retrySeq || 0;

  useEffect(() => {
    if (!checkinPolling) return;
    let cancelled = false;
    let pollBusy = false;
    const pollOnce = async () => {
      if (cancelled || pollBusy || document.visibilityState === "hidden") return;
      pollBusy = true;
      try {
        const next = await voiceApi.builtinStatus({ lite: true });
        if (!cancelled && mountedRef.current && next && typeof onSetStatus === "function") {
          onSetStatus(next);
        }
      } catch {
        // 忽略偶发轮询失败，等下个节拍再查
      } finally {
        pollBusy = false;
      }
    };
    const timeoutId = window.setTimeout(() => {
      if (!cancelled && mountedRef.current) {
        setCheckin((prev) => (prev ? { ...prev, timedOut: true } : null));
      }
    }, USB_CHECKIN_TIMEOUT_MS);
    const intervalId = window.setInterval(() => {
      void pollOnce();
    }, USB_CHECKIN_POLL_MS);
    return () => {
      cancelled = true;
      window.clearTimeout(timeoutId);
      window.clearInterval(intervalId);
    };
  }, [checkinPolling, checkinRetrySeq, onSetStatus]);

  const retryCheckin = async () => {
    if (!checkin) return;
    setCheckin((prev) =>
      prev ? { ...prev, retrySeq: (prev.retrySeq || 0) + 1, timedOut: false } : null,
    );
    try {
      const next = await voiceApi.builtinStatus({ lite: true });
      if (mountedRef.current && next && typeof onSetStatus === "function") {
        onSetStatus(next);
      }
    } catch {
      // 轮询会继续重试
    }
  };

  const pickScannedWifi = (network) => {
    updateDraft((prev) => applyPickedWifi(prev, network));
    setWifiNotice(pickedWifiNotice(network));
  };

  const useLastWrittenWifi = () => {
    if (!lastWifi?.ssid) return;
    updateDraft((prev) => ({
      ...prev,
      newSsid: lastWifi.ssid,
      newPassword: lastWifi.password || "",
    }));
    setWifiNotice({
      tone: "ok",
      text: `已填入本次刚配过的“${lastWifi.ssid}”及其密码（仅保存在本次内存中，关闭 MOSS 即清除）。`,
    });
  };

  const clearLastWifi = () => {
    clearLastWrittenWifiSession();
    setLastWifi(null);
  };

  const resetSavedSlots = () => {
    if (!inspectData) return;
    const fresh = createDraftFromInspect(inspectData, serviceStatus);
    updateDraft((prev) => ({ ...prev, savedSlots: fresh.savedSlots }));
  };

  return {
    step, setStep, advancedOpen, setAdvancedOpen, ports, laserBusy, selectedPort, selectPort,
    busy, busyElapsedSec, errText, noticeText, inspectData, draft, pendingWrite, setPendingWrite,
    startingService, lastWifi, wifiBusy, wifiNotice, wifiScan, setWifiScan, ssidInputRef,
    lastWifiActionRef, cardRef, portSelectRef, otaTouchedRef, resetBoardDraft, loadPorts,
    updateDraft, inspectBoard, recognizedXiaozhi, requestWrite, confirmWrite, startBuiltinService,
    openWifiSettings, queryHostWifi, checkinView, checkinPolling, retryCheckin, pickScannedWifi,
    useLastWrittenWifi, clearLastWifi, resetSavedSlots,
  };
}
