import { useCallback, useEffect, useRef, useState } from "react";
import { applyMjpegQuickPreset } from "./cameraState.js";

export function useNetworkCameraForm(mjpeg, mjpegCaps, setActionError, mountedRef) {
  const mjpegUrlInputRef = useRef(null);

  // 局域网 MJPEG 表单受控状态（仅桌面主窗口可编辑；凭据保存后立即清空密码输入，地址变更清未存凭据）
  const [mjpegUrlInput, setMjpegUrlInput] = useState("");
  const [mjpegAuthOpen, setMjpegAuthOpen] = useState(false);
  const [mjpegCredMode, setMjpegCredMode] = useState("clear"); // keep | set | clear | corrupt
  const [mjpegUsername, setMjpegUsername] = useState("");
  const [mjpegPassword, setMjpegPassword] = useState("");
  const mjpegCredUrlRef = useRef("");
  const syncedMjpegRevRef = useRef(null);

  useEffect(() => {
    if (!mjpeg.settings) return;
    if (syncedMjpegRevRef.current === mjpeg.settings.revision) return;
    syncedMjpegRevRef.current = mjpeg.settings.revision;
    setMjpegUrlInput(mjpeg.settings.url || "");
    // 修复 I6：凭据损坏时进入显式 corrupt 态，禁止普通保存静默降级为匿名
    setMjpegCredMode(
      mjpeg.settings.corrupted
        ? "corrupt"
        : mjpeg.settings.has_credentials
          ? "keep"
          : "clear",
    );
    setMjpegUsername("");
    setMjpegPassword("");
    mjpegCredUrlRef.current = "";
    setMjpegAuthOpen(false);
  }, [mjpeg.settings]);

  const trimmedMjpegUrl = mjpegUrlInput.trim();
  const mjpegIsHttpsUrl = /^https:\/\//i.test(trimmedMjpegUrl);
  const mjpegHasSavedCreds = Boolean(mjpeg.settings?.has_credentials);
  const mjpegUrlChanged = trimmedMjpegUrl !== (mjpeg.settings?.url || "");
  const mjpegCorrupted = Boolean(mjpeg.settings?.corrupted);
  const mjpegCorruptUnresolved = Boolean(mjpegCorrupted && mjpegCredMode === "corrupt");
  const mjpegDirty = Boolean(
    mjpegCaps.canConfigure && (
      mjpegUrlChanged
      || mjpegCredMode === "set"
      || (mjpegCredMode === "clear" && (mjpegHasSavedCreds || mjpegCorrupted))
    ),
  );
  const mjpegBusy = mjpeg.isConnecting || mjpeg.isStreaming || mjpeg.isReconnecting;
  const mjpegCanConnect = mjpegCaps.canWatchShare
    ? true
    : Boolean(mjpeg.settings?.configured && !mjpegCorrupted && !mjpegDirty && !mjpeg.savingSettings);

  const { setShareLan: setMjpegShareLan, cancelAutoReconnect: cancelMjpegAutoReconnect } = mjpeg;
  const handleMjpegUrlChange = useCallback((value) => {
    setMjpegUrlInput(value);
    // 地址变化时立刻清空任何未保存账号密码并退出 set 态，同时清掉待使用手机分享授权与挂起自动重连（修复 B2 / B3）
    setMjpegUsername("");
    setMjpegPassword("");
    mjpegCredUrlRef.current = "";
    setMjpegShareLan(false);
    cancelMjpegAutoReconnect();
    const trimmed = value.trim();
    const savedUrl = mjpeg.settings?.url || "";
    const isHttps = /^https:\/\//i.test(trimmed);
    if (!isHttps) {
      setMjpegCredMode("clear");
      setMjpegAuthOpen(false);
      return;
    }
    if (trimmed !== savedUrl) {
      setMjpegCredMode("clear");
      return;
    }
    if (mjpegCorrupted) {
      setMjpegCredMode("corrupt");
    } else if (mjpegHasSavedCreds) {
      setMjpegCredMode("keep");
    } else {
      setMjpegCredMode("clear");
    }
  }, [setMjpegShareLan, cancelMjpegAutoReconnect, mjpeg.settings?.url, mjpegCorrupted, mjpegHasSavedCreds]);

  const handleApplyMjpegPreset = useCallback((preset) => {
    const nextUrl = applyMjpegQuickPreset(mjpegUrlInput, preset);
    handleMjpegUrlChange(nextUrl);
    const placeholder = "<device-ip>";
    const idx = nextUrl.indexOf(placeholder);
    if (idx >= 0) {
      setTimeout(() => {
        const inputEl = mjpegUrlInputRef.current;
        if (!inputEl) return;
        inputEl.focus();
        inputEl.setSelectionRange?.(idx, idx + placeholder.length);
      }, 0);
    }
  }, [handleMjpegUrlChange, mjpegUrlInput]);

  const saveMjpegFormConfig = useCallback(async () => {
    setActionError("");
    if (mjpegCredMode === "corrupt") {
      setActionError("已保存的摄像头凭据已损坏，请先显式选择「重新填写凭据」或「改用匿名保存」，或点击「清除配置」。");
      return null;
    }
    let credentials;
    if (mjpegCredMode === "set") {
      if (mjpegCredUrlRef.current !== trimmedMjpegUrl) {
        setMjpegUsername("");
        setMjpegPassword("");
        mjpegCredUrlRef.current = "";
        setMjpegCredMode(
          mjpegCorrupted && !mjpegUrlChanged
            ? "corrupt"
            : mjpegHasSavedCreds && !mjpegUrlChanged
              ? "keep"
              : "clear",
        );
        setActionError("视频地址已变更，为防止凭据错发给其他设备，请重新输入新地址的账号密码。");
        return null;
      }
      credentials = { action: "set", username: mjpegUsername, password: mjpegPassword };
    } else if (mjpegCredMode === "clear") {
      credentials = { action: "clear" };
    } else {
      credentials = { action: "keep" };
    }
    const saved = await mjpeg.saveConfig({
      url: mjpegUrlInput,
      credentials,
    });
    if (saved && mountedRef.current) {
      syncedMjpegRevRef.current = saved.revision;
      setMjpegUrlInput(saved.url || "");
      setMjpegCredMode(saved.corrupted ? "corrupt" : saved.has_credentials ? "keep" : "clear");
      setMjpegUsername("");
      setMjpegPassword("");
      mjpegCredUrlRef.current = "";
      setMjpegAuthOpen(false);
    }
    return saved;
  }, [
    mjpeg, mountedRef, setActionError,
    mjpegUrlInput,
    trimmedMjpegUrl,
    mjpegCredMode,
    mjpegUsername,
    mjpegPassword,
    mjpegCorrupted,
    mjpegHasSavedCreds,
    mjpegUrlChanged,
  ]);

  const handleSaveMjpegSettings = useCallback(async (event) => {
    event.preventDefault();
    await saveMjpegFormConfig();
  }, [saveMjpegFormConfig]);

  const handleSaveAndConnectMjpeg = useCallback(async () => {
    const saved = await saveMjpegFormConfig();
    if (saved && mountedRef.current) {
      await mjpeg.connect({ settingsOverride: saved });
    }
  }, [mjpeg, saveMjpegFormConfig, mountedRef]);

  const handleForgetMjpegSettings = useCallback(async () => {
    setActionError("");
    const saved = await mjpeg.forgetConfig();
    if (saved && mountedRef.current) {
      syncedMjpegRevRef.current = saved.revision;
      setMjpegUrlInput("");
      setMjpegCredMode("clear");
      setMjpegUsername("");
      setMjpegPassword("");
      mjpegCredUrlRef.current = "";
      setMjpegAuthOpen(false);
    }
  }, [mjpeg, mountedRef, setActionError]);

  return {
    handleSaveMjpegSettings,
    mjpegUrlInputRef,
    mjpegUrlInput,
    handleMjpegUrlChange,
    handleApplyMjpegPreset,
    mjpegAuthOpen,
    setMjpegAuthOpen,
    mjpegHasSavedCreds,
    mjpegCredMode,
    mjpegUrlChanged,
    mjpegIsHttpsUrl,
    mjpegCredUrlRef,
    trimmedMjpegUrl,
    setMjpegCredMode,
    mjpegUsername,
    setMjpegUsername,
    mjpegPassword,
    setMjpegPassword,
    mjpegCorrupted,
    mjpegCorruptUnresolved,
    mjpegDirty,
    mjpegBusy,
    handleSaveAndConnectMjpeg,
    handleForgetMjpegSettings,
    mjpegCanConnect,
  };
}
