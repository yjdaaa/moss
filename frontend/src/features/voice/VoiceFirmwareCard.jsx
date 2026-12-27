import React, { useCallback, useEffect, useRef, useState } from "react";
import { voiceApi } from "../../shared/voice/voiceApi.js";
import { showConfirm } from "../../ui/appDialog.js";
import { firmwareDeliveryView } from "../../shared/voice/voiceState.js";
import { useVoiceSurfaceVisible } from "../../components/VoiceLayout.jsx";

// NV17 固件 OTA（2026-10-15 用户决定：逐台确认推送）。导入自己编译的 ESP32 应用固件；
// 设备下次检查更新时自动下载刷写，上报新版本后才算升级完成。
// n213 ④（2026-12-04）：推送入口收拢到“已连接设备”每台的「推送…」里（仍逐台确认，见 voice-builtin/DevicePushPanel.jsx），
// 本卡只管导入、删除固件和推送记录，不再另列一份设备清单。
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

export default function VoiceFirmwareCard({ active = true, mode = "builtin" }) {
  const { data, error, message, busy, refresh, run, importFirmware, artifacts, records, remove } = useFirmware(active);
  return (
    <section className="voice-card firmware-card" id="voice-firmware-card">
      <p>导入自己编译的 ESP32 应用固件（编译输出里的应用 .bin，不是整片烧录包）。设备下次开机检查更新时会自动下载并刷写；只有设备之后上报了新版本才算升级完成。一次只推一台，先确认没问题再推下一台。</p>
      <p className="voice-muted" id="voice-firmware-push-hint">
        {mode === "builtin"
          ? "推送在上面“已连接设备”每台的「推送…」里：导入后选一台设备、点「推送固件」，会单独确认这一台。"
          : "要推送固件，先在页面顶部把运行方式切到“MOSS 内置服务”，再到“已连接设备”每台的「推送…」里操作。"}
      </p>
      {error && <p role="alert">{error}</p>}
      {message && <p role="status">{message}</p>}
      <div className="wakeword-actions">
        <button className="btn btn-hud-primary" type="button" disabled={busy} onClick={importFirmware}>导入固件…</button>
        <button className="btn btn-ghost" type="button" disabled={busy} onClick={() => void refresh(false)}>刷新</button>
      </div>

      <h3>已导入的固件</h3>
      {artifacts.length === 0 ? <p>还没有导入固件。</p> : (
        <ul aria-label="已导入的固件">
          {artifacts.map((item) => (
            <li key={item.sha256}>
              <b>{item.version}</b>{item.project ? ` · ${item.project}` : ""} · {(item.size / 1024).toFixed(0)} KB · SHA-256 <code>{item.sha256.slice(0, 16)}…</code>
              <button className="btn btn-ghost" type="button" disabled={busy} onClick={() => remove(item)}>删除</button>
            </li>
          ))}
        </ul>
      )}

      <h3>推送记录</h3>
      {records.length === 0 ? <p>暂无推送记录。</p> : (
        <ul aria-label="固件推送记录">
          {records.map((row) => {
            const view = firmwareDeliveryView(row, data?.now);
            return (
              <li key={row.delivery_id}>
                {row.device_id} · {row.firmware_version || "旧记录"} · {view.text} · SHA-256 <code>{row.artifact_sha256.slice(0, 12)}…</code>
                {view.cancellable && <button className="btn btn-ghost" type="button" disabled={busy}
                  onClick={() => run(() => voiceApi.firmwareManage({ action: "cancel", delivery_id: row.delivery_id }), "已取消推送")}>取消推送</button>}
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}
