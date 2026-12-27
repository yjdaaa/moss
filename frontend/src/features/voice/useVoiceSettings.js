import { listenWindowHidden } from "../../shared/lib/windowHidden.js";
import { useCallback, useEffect, useRef, useState } from "react";
import { showConfirm, showAlert } from "../../ui/appDialog.js";
import { voiceApi } from "../../shared/voice/voiceApi.js";
import { SETTINGS_GROUPS, VOICE_POLL_MS, modeConfirmText, voiceErrorText } from "../../shared/voice/voiceState.js";

function settingsForm(status) {
  const settings = status?.settings || {};
  return {
    builtin_ws_port: String(settings.builtin_ws_port || 8000),
    builtin_http_port: String(settings.builtin_http_port || 8003),
    builtin_mqtt_enabled: String(settings.builtin_mqtt_enabled === true),
    builtin_mqtt_port: String(settings.builtin_mqtt_port || 1883),
    builtin_udp_port: String(settings.builtin_udp_port || 8888),
    // 带令牌的地址不回填，只显示脱敏后的当前值；留空表示不改
    official_mcp_endpoint: "",
  };
}

export function useVoiceSettings(active, path) {
  const [status, setStatus] = useState(null);
  const [loadError, setLoadError] = useState("");
  const [busy, setBusy] = useState("");
  const [form, setForm] = useState(null);
  const [baseline, setBaseline] = useState(null);
  const mounted = useRef(true);
  const statusSeqRef = useRef(0);
  const statusInFlightRef = useRef(false);
  const refresh = useCallback(async ({ fromPoll = false } = {}) => {
    if (fromPoll && statusInFlightRef.current) return;
    const seq = ++statusSeqRef.current;
    statusInFlightRef.current = true;
    try {
      const next = await voiceApi.status();
      if (!mounted.current || seq !== statusSeqRef.current) return;
      setStatus(next);
      setLoadError("");
      setForm((current) => current || settingsForm(next));
      setBaseline((current) => current || settingsForm(next));
    } catch (error) {
      if (mounted.current && seq === statusSeqRef.current) setLoadError(voiceErrorText(error));
    } finally {
      if (seq === statusSeqRef.current) statusInFlightRef.current = false;
    }
  }, []);

  useEffect(() => {
    mounted.current = true;
    if (!active) return;
    void refresh();
    const poll = () => {
      if (!document.hidden) void refresh({ fromPoll: true });
    };
    const timer = setInterval(poll, VOICE_POLL_MS);
    document.addEventListener("visibilitychange", poll);
    return () => {
      mounted.current = false;
      statusSeqRef.current += 1;
      statusInFlightRef.current = false;
      clearInterval(timer);
      document.removeEventListener("visibilitychange", poll);
    };
  }, [active, refresh]);

  useEffect(() => {
    const clear = () => setForm((prev) => prev?.official_mcp_endpoint ? { ...prev, official_mcp_endpoint: "" } : prev);
    const tray = listenWindowHidden(clear);
    const onVisibility = () => { if (document.hidden) clear(); };
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      tray.stop();
      document.removeEventListener("visibilitychange", onVisibility);
      clear();
    };
  }, [path]);

  const previousPath = useRef(path);
  useEffect(() => {
    if (previousPath.current !== path && status) {
      const fresh = settingsForm(status);
      setForm(fresh);
      setBaseline(fresh);
    }
    previousPath.current = path;
  }, [path, status]);

  const mode = status?.mode;
  const toggleStrict = async () => {
    if (!status?.strict) return;
    const enabled = !status.strict.enabled;
    const ok = await showConfirm(
      enabled
        ? "开启后，小智、局域网与网关要求运动或出光时只生成待批准请求，必须在电脑上批准才执行；急停、取消与降低倍率不受影响。确定开启？"
        : "关闭后立即生效：语音与局域网在模型带上确认参数时就能直接让机器运动、出光，没有桌面批准。确定关闭？",
      {
        title: enabled ? "开启严格模式？" : "关闭严格模式？",
        tone: enabled ? "warning" : "error",
        danger: !enabled,
        confirmText: enabled ? "开启" : "关闭",
      },
    );
    if (!ok) return;
    try {
      const result = await voiceApi.strictSet(enabled, true);
      const text = result?.needs_restart
        ? `已写入 ${result.env_file}。这次运行仍保持原状态，重启 MOSS 后生效。`
        : enabled
          ? "严格模式已开启，立即生效。"
          : "严格模式已关闭，立即生效。";
      await showAlert(text, { title: "严格模式", tone: result?.needs_restart ? "warning" : "success" });
      await refresh();
    } catch (error) {
      await showAlert(voiceErrorText(error), { title: "设置失败", tone: "error" });
    }
  };
  const run = useCallback(
    async (label, action, { quiet = false } = {}) => {
      setBusy(label);
      try {
        const result = await action();
        if (result) {
          statusSeqRef.current += 1;
          statusInFlightRef.current = false;
        }
        if (result && result.mode && result.settings) setStatus(result);
        else if (result?.status?.mode) setStatus(result.status);
        return result;
      } catch (error) {
        if (!quiet) await showAlert(voiceErrorText(error), { title: `${label}失败`, tone: "error" });
        return null;
      } finally {
        setBusy("");
      }
    },
    [],
  );
  const switchMode = async (target) => {
    if (busy) return;
    if (target === mode) return true;
    let changes;
    try {
      changes = (await voiceApi.modeChanges(target))?.changes || [];
    } catch (error) {
      await showAlert(voiceErrorText(error), { title: "无法切换", tone: "warning" });
      return;
    }
    const { title, message } = modeConfirmText(target, changes);
    if (!(await showConfirm(message, { title, tone: "warning", confirmText: "确认切换" }))) return;
    const switched = await run("切换运行方式", () => voiceApi.setMode(target));
    return Boolean(switched);
  };

  const changeSetting = (key, value) => setForm((current) => ({ ...current, [key]: value }));

  // 保存一组后只重置这组字段，其他组未保存的填写保留
  const settingsSaved = (group, next) => {
    statusSeqRef.current += 1;
    statusInFlightRef.current = false;
    setStatus(next);
    const fresh = settingsForm(next);
    const keys = SETTINGS_GROUPS[group].keys;
    setBaseline(fresh);
    setForm((current) => {
      const merged = { ...current };
      for (const key of keys) merged[key] = fresh[key];
      return merged;
    });
  };

  return { status, mode, loadError, form, baseline, changeSetting, settingsSaved, busy, setBusy,
    run, refresh, toggleStrict, switchMode };
}
