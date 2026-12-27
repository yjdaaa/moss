import React, { useEffect, useState } from "react";
import { Smartphone, KeyRound, RefreshCw, Unlink } from "lucide-react";
import { FoldHeader } from "../../components/FoldHeader.jsx";
import { getJson, postJson } from "../../api/client.js";
import { showAlert, showConfirm } from "../../ui/appDialog.js";
import { clearAuthToken, isRemoteMode, remoteOriginLabel } from "../../shared/api/authSession.js";
import { clearRemoteOrigin, isAndroidDevice, normalizeRemoteOrigin, probeRemoteOrigin, saveRemoteOrigin } from "../../shared/api/remoteHost.js";
import { phoneLinkHostCopy } from "../../shared/lib/platform.js";

function formatRemainingTime(remainingMs) {
  const totalSec = Math.max(0, Math.ceil(remainingMs / 1000));
  const mins = Math.floor(totalSec / 60);
  const secs = totalSec % 60;
  return `${mins}:${String(secs).padStart(2, "0")}`;
}

/**
 * 偏好设置 → 手机连接（技术书 §9.8）。
 * - 电脑上：开关“允许手机连接”、显示本机地址、生成配对码；
 * - 手机 App 上：填写电脑地址连接 / 断开回到本机模式。
 */
export function PhoneLinkSection({ canEdit = true, onDraftChange = null }) {
  const inApp = typeof window !== "undefined" && Boolean(window.__TAURI__?.core?.invoke);
  if (isRemoteMode()) return <RemoteConnectedPanel />;
  if (inApp && isAndroidDevice()) return <ConnectToComputerPanel />;
  if (!canEdit) return null;
  return <ComputerHostPanel onDraftChange={onDraftChange} />;
}

/** 电脑端：本面板依赖仅本机可用的 `/api/system/lan-info`，拿不到（局域网浏览器访问）时不显示。 */
function ComputerHostPanel({ onDraftChange = null }) {
  const [info, setInfo] = useState(null);
  const [busy, setBusy] = useState(false);
  const [code, setCode] = useState(null);
  const [now, setNow] = useState(() => Date.now());
  const [staticPinInput, setStaticPinInput] = useState("");
  const [pinStatus, setPinStatus] = useState("");

  useEffect(() => {
    if (!code?.expiresAt) return undefined;
    setNow(Date.now());
    const timer = setInterval(() => {
      const tick = Date.now();
      setNow(tick);
      if (tick >= code.expiresAt) {
        clearInterval(timer);
      }
    }, 1000);
    return () => clearInterval(timer);
  }, [code?.expiresAt]);

  useEffect(() => {
    onDraftChange?.(Boolean(staticPinInput.trim()));
    return () => onDraftChange?.(false);
  }, [staticPinInput, onDraftChange]);

  const load = async () => {
    const res = await getJson("/api/system/lan-info");
    setInfo(res.ok && res.data?.success ? res.data.result : false);
  };

  useEffect(() => {
    void load();
  }, []);

  if (!info) return null;

  const toggle = async (enabled) => {
    setBusy(true);
    try {
      const res = await postJson("/api/settings", { lan_access: enabled });
      if (!(res.ok && res.data?.success)) {
        throw new Error(res.data?.result || res.data?.detail || `HTTP ${res.status}`);
      }
      await load();
      await showAlert(
        enabled
          ? phoneLinkHostCopy().enableAlert
          : "已保存。重新打开 MOSS 后，手机将无法再连接这台电脑。",
        { title: "需要重启 MOSS", tone: "info" },
      );
    } catch (error) {
      await showAlert(String(error?.message ?? error), { title: "保存失败", tone: "error" });
    } finally {
      setBusy(false);
    }
  };

  const generateCode = async () => {
    setBusy(true);
    try {
      const res = await postJson("/v1/auth/challenge", {});
      if (!(res.ok && res.data?.success)) {
        throw new Error(res.data?.result || `HTTP ${res.status}`);
      }
      setCode({ value: res.data.result.pairing_code, expiresAt: Date.now() + 300 * 1000 });
    } catch (error) {
      await showAlert(String(error?.message ?? error), { title: "生成配对码失败", tone: "error" });
    } finally {
      setBusy(false);
    }
  };

  const saveStaticPin = async () => {
    const trimmed = staticPinInput.trim();
    if (!/^\d{6}$/.test(trimmed)) {
      await showAlert("请输入 6 位纯数字作为固定配对码（例如 888888）", { title: "格式无效", tone: "warning" });
      return;
    }
    setBusy(true);
    setPinStatus("");
    try {
      const res = await postJson("/api/settings", { lan_static_pin: trimmed });
      if (!(res.ok && res.data?.success)) {
        throw new Error(res.data?.result || `HTTP ${res.status}`);
      }
      setStaticPinInput("");
      await load();
      setPinStatus("✓ 固定配对码已保存（长期有效）");
      setTimeout(() => setPinStatus(""), 4500);
    } catch (error) {
      await showAlert(String(error?.message ?? error), { title: "保存固定配对码失败", tone: "error" });
    } finally {
      setBusy(false);
    }
  };

  const clearStaticPin = async () => {
    setBusy(true);
    setPinStatus("");
    try {
      const res = await postJson("/api/settings", { lan_static_pin: "" });
      if (!(res.ok && res.data?.success)) {
        throw new Error(res.data?.result || `HTTP ${res.status}`);
      }
      await load();
      setPinStatus("已清除固定配对码");
      setTimeout(() => setPinStatus(""), 4000);
    } catch (error) {
      await showAlert(String(error?.message ?? error), { title: "清除失败", tone: "error" });
    } finally {
      setBusy(false);
    }
  };

  const revokePairedDevices = async () => {
    if (!(await showConfirm("撤销后，之前已配对的手机/局域网设备需要重新输入配对码才能连接。确定撤销吗？", {
      title: "撤销已配对设备",
      tone: "warning",
      danger: true,
      confirmText: "全部撤销",
    }))) return;
    setBusy(true);
    try {
      const res = await postJson("/api/settings", { lan_revoke_paired: true });
      if (!(res.ok && res.data?.success)) {
        throw new Error(res.data?.result || `HTTP ${res.status}`);
      }
      await load();
      setPinStatus("已撤销所有已配对设备");
      setTimeout(() => setPinStatus(""), 4000);
    } catch (error) {
      await showAlert(String(error?.message ?? error), { title: "撤销失败", tone: "error" });
    } finally {
      setBusy(false);
    }
  };

  const address = info.addresses?.[0] ? `${info.addresses[0]}:${info.port}` : null;
  const hostSummary = info.restart_required
    ? info.lan_access_saved
      ? "已开启（待重启生效）"
      : "已关闭（待重启生效）"
    : info.lan_access_active
      ? `${address || `端口 ${info.port}`}${Number(info.paired_devices_count) > 0 ? ` · 已配对 ${info.paired_devices_count} 台` : ""}`
      : "未开启";

  const codeRemainingMs = code ? code.expiresAt - now : 0;
  const codeActive = Boolean(code && codeRemainingMs > 0);
  const codeExpired = Boolean(code && codeRemainingMs <= 0);

  return (
    <div className="ob-fold settings-box-3">
      <FoldHeader variant="section" id="settings-phone-link" icon={Smartphone} title="手机连接" summary={hostSummary} defaultOpen={false} />
      <div className="settings-box-4">
        开启后，同一 Wi-Fi 下的手机 App 可连接这台电脑操作雕刻机（连接、预览、发送、急停）。配对成功后长期记住，重启无需重配。
      </div>
      <label className="phone-link-label">
        <input
          type="checkbox"
          checked={Boolean(info.lan_access_saved)}
          disabled={busy}
          onChange={(event) => void toggle(event.target.checked)}
        />
        <span>允许手机连接（重启生效）</span>
      </label>
      {info.restart_required && (
        <div className="phone-link-box">设置已保存，重启 MOSS 后生效。</div>
      )}
      {info.lan_access_active && (
        <>
          <div className="phone-link-box-2">
            手机 App 中填写的电脑地址：{" "}
            <span className="mono phone-link-text">{address || `本机 IP:${info.port}`}</span>
            {!address && <span className="phone-link-text-2">{phoneLinkHostCopy().missingIpHint}</span>}
          </div>

          <div className="phone-link-box-2" style={{ marginTop: "10px" }}>
            <div style={{ fontSize: "var(--ob-text-caption)", fontWeight: 600, marginBottom: "6px" }}>
              固定配对码（6 位数字，长期有效）：
              {info.static_pin_set && (
                <span style={{ color: "var(--green)", marginLeft: "6px" }}>● 已设置生效</span>
              )}
            </div>
            <div className="phone-link-row" style={{ flexWrap: "wrap", gap: "8px" }}>
              <input
                type="password"
                inputMode="numeric"
                maxLength={6}
                value={staticPinInput}
                onChange={(e) => setStaticPinInput(e.target.value.replace(/\D/g, ""))}
                onKeyDown={(e) => {
                  if (e.isComposing || e.keyCode === 229) return;
                  if (e.key === "Enter" && !busy && staticPinInput.length === 6) {
                    e.preventDefault();
                    void saveStaticPin();
                  }
                }}
                className="text-input phone-link-field"
                style={{ maxWidth: "210px" }}
                placeholder={info.static_pin_set ? "输入新 6 位数字可修改" : "例如 888888"}
                autoComplete="new-password"
                id="settings-lan-static-pin"
              />
              <button
                type="button"
                className="btn btn-hud-primary phone-link-btn"
                disabled={busy || staticPinInput.length !== 6}
                onClick={() => void saveStaticPin()}
                id="settings-lan-static-pin-save"
              >
                <span>保存固定码</span>
              </button>
              {info.static_pin_set && (
                <button
                  type="button"
                  className="btn btn-ghost phone-link-btn"
                  disabled={busy}
                  onClick={() => void clearStaticPin()}
                  id="settings-lan-static-pin-clear"
                >
                  <span>清除固定码</span>
                </button>
              )}
              {pinStatus && <span className="settings-text">{pinStatus}</span>}
            </div>
          </div>

          <div className="phone-link-row" style={{ marginTop: "10px", flexWrap: "wrap", gap: "8px" }}>
            <button type="button" className="btn btn-ghost phone-link-btn" disabled={busy} onClick={() => void generateCode()}>
              <KeyRound size={13} />
              <span>{codeExpired ? "重新生成临时配对码 (5分钟)" : "生成临时配对码 (5分钟)"}</span>
            </button>
            {codeActive && (
              <span className="mono phone-link-text-3">
                {code.value}
              </span>
            )}
            {Number(info.paired_devices_count) > 0 && (
              <button
                type="button"
                className="btn btn-ghost phone-link-btn"
                disabled={busy}
                onClick={() => void revokePairedDevices()}
                title="清除所有已记住的手机连接授权"
              >
                <span>撤销已配对设备 ({info.paired_devices_count}台)</span>
              </button>
            )}
          </div>
          {codeActive && (
            <div className="phone-link-box-3">
              剩余 {formatRemainingTime(codeRemainingMs)} 内在手机上输入，配对成功后自动记住。
            </div>
          )}
          {codeExpired && (
            <div className="phone-link-box-3" role="status" style={{ color: "var(--gold)" }}>
              临时配对码已满 5 分钟过期，请点击上方重新生成。
            </div>
          )}
        </>
      )}
    </div>
  );
}

/** 手机 App（本机模式）：填写电脑地址并切换到“连接电脑”模式。 */
function ConnectToComputerPanel() {
  const [input, setInput] = useState("");
  const [busy, setBusy] = useState(false);

  const connect = async () => {
    const origin = normalizeRemoteOrigin(input);
    if (!origin) {
      await showAlert("请填写电脑 MOSS 显示的地址，例如 192.168.1.20:9666", { title: "地址格式不正确", tone: "warning" });
      return;
    }
    setBusy(true);
    try {
      await probeRemoteOrigin(origin);
      saveRemoteOrigin(origin);
      window.location.reload();
    } catch (error) {
      await showAlert(String(error?.message ?? error), { title: "连接失败", tone: "error" });
      setBusy(false);
    }
  };

  return (
    <div className="ob-fold settings-box-3">
      <FoldHeader variant="section" id="settings-phone-link" icon={Smartphone} title="连接电脑 MOSS" summary="本机独立模式" defaultOpen={false} />
      <div className="settings-box-4">
        连接后手机使用电脑上的数据（材料库、任务记录），通过电脑操作雕刻机；手机上材料与设置只读。
        需要电脑开着 MOSS 并在“偏好设置 → 手机连接”中允许手机连接，手机与电脑在同一个 WiFi。
      </div>
      <div className="phone-link-row">
        <input
          type="text"
          inputMode="url"
          className="text-input phone-link-field"
          value={input}
          placeholder="例如 192.168.1.20:9666"
          onChange={(event) => setInput(event.target.value)}
          onKeyDown={(e) => {
            if (e.isComposing || e.keyCode === 229) return;
            if (e.key === "Enter" && !busy && input.trim()) {
              e.preventDefault();
              void connect();
            }
          }}
        />
        <button type="button" className="btn btn-hud-primary phone-link-btn" disabled={busy} onClick={() => void connect()}>
          <RefreshCw size={13} />
          <span>{busy ? "连接中…" : "连接"}</span>
        </button>
      </div>
    </div>
  );
}

/** 已连接电脑：显示地址，可断开回到手机本机模式。 */
function RemoteConnectedPanel() {
  const disconnect = async () => {
    const ok = await showConfirm("断开后手机改用自己内置的 MOSS（数据与电脑不互通）。确定断开吗？", {
      title: "断开电脑连接",
      tone: "warning",
      confirmText: "断开",
    });
    if (!ok) return;
    clearAuthToken();
    clearRemoteOrigin();
    window.location.reload();
  };

  return (
    <div className="ob-fold settings-box-3">
      <FoldHeader variant="section" id="settings-phone-link" icon={Smartphone} title="连接电脑 MOSS" summary={`已连 ${remoteOriginLabel()}`} defaultOpen />
      <div className="settings-box-4">
        已连接电脑：<span className="mono phone-link-text">{remoteOriginLabel()}</span>
        <br />
        材料、校准参数和系统设置只读，请在电脑上修改；以下其他设置项已隐藏。
      </div>
      <button type="button" className="btn btn-ghost phone-link-btn" onClick={() => void disconnect()}>
        <Unlink size={13} />
        <span>断开，改用手机本机模式</span>
      </button>
    </div>
  );
}
