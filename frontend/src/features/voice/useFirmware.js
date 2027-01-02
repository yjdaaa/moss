import { useCallback, useEffect, useRef, useState } from "react";
import { voiceApi } from "../../shared/voice/voiceApi.js";
import { showConfirm } from "../../ui/appDialog.js";
import { useVoiceSurfaceVisible } from "../../ui/VoiceLayout.jsx";

export function useFirmware(active = true) {
  const surfaceVisible = useVoiceSurfaceVisible();
  const pollActive = Boolean(active && surfaceVisible);
  const [data, setData] = useState(null);
  const [error, setError] = useState("");
  const [message, setMessage] = useState("");
  const [busy, setBusy] = useState(false);
  const mountedRef = useRef(true);
  const pollSeqRef = useRef(0);
  const inFlightRef = useRef(false);

  const refresh = useCallback(async (fromPoll = false) => {
    if (fromPoll && inFlightRef.current) return;
    const seq = ++pollSeqRef.current;
    inFlightRef.current = true;
    try {
      const next = await voiceApi.firmwareStatus();
      if (!mountedRef.current || seq !== pollSeqRef.current) return;
      setData(next);
      setError("");
    } catch (e) {
      if (mountedRef.current && seq === pollSeqRef.current) setError(e.message);
    } finally {
      if (seq === pollSeqRef.current) inFlightRef.current = false;
    }
  }, []);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      pollSeqRef.current += 1;
      inFlightRef.current = false;
    };
  }, []);

  useEffect(() => {
    if (!pollActive) return undefined;
    void refresh(false);
    const timer = setInterval(() => {
      if (!document.hidden) void refresh(true);
    }, 5000);
    return () => {
      pollSeqRef.current += 1;
      inFlightRef.current = false;
      clearInterval(timer);
    };
  }, [pollActive, refresh]);

  const run = async (work, done) => {
    setBusy(true); setError(""); setMessage("");
    try {
      const next = await work();
      pollSeqRef.current += 1;
      inFlightRef.current = false;
      if (!mountedRef.current) return false;
      if (next) setData(next);
      if (done) setMessage(done);
      return true;
    } catch (e) {
      if (mountedRef.current) setError(e.message);
      return false;
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  };

  const importFirmware = async () => {
    setBusy(true); setError(""); setMessage("");
    try {
      const result = await voiceApi.firmwareImport();
      if (result) setMessage(`已导入固件 ${result.version}${result.project ? `（${result.project}）` : ""} · SHA-256 ${result.sha256.slice(0, 12)}…`);
      await refresh();
    } catch (e) { setError(e.message); } finally { setBusy(false); }
  };

  const artifacts = Array.isArray(data?.artifacts) ? data.artifacts : [];
  const records = Array.isArray(data?.records) ? data.records : [];
  const remove = async (artifact) => {
    const name = `${artifact.version}${artifact.project ? `（${artifact.project}）` : ""}`;
    if (!(await showConfirm(
      `将从 MOSS 删掉固件 ${name} 的文件，已经刷过它的设备不受影响；还有未完成的推送时删不掉，需先取消推送。删除后不能恢复，需要时重新导入。`,
      { title: "删除固件？", tone: "warning", danger: true, defaultFocus: "cancel", confirmText: `删除固件 ${artifact.version}` },
    ))) return;
    await run(() => voiceApi.firmwareManage({ action: "delete", sha256: artifact.sha256, confirmed: true }), "已删除固件");
  };

  return { data, error, message, busy, refresh, run, importFirmware, artifacts, records, remove, setMessage };
}
