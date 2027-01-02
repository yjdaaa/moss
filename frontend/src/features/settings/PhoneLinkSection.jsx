import React, { useCallback, useEffect, useRef, useState } from "react";
import { Smartphone, KeyRound, RefreshCw, Unlink } from "lucide-react";
import { FoldHeader } from "../../ui/FoldHeader.jsx";
import { Button, Check, Pill, Warn } from "../../ui/index.js";
import { getJson, postJson } from "../../api/client.js";
import { showAlert, showConfirm } from "../../ui/appDialog.js";
import { clearAuthToken, isRemoteMode, remoteOriginLabel } from "../../shared/api/authSession.js";
import { clearRemoteOrigin, isAndroidDevice, normalizeRemoteOrigin, probeRemoteOrigin, saveRemoteOrigin } from "../../shared/api/remoteHost.js";
import { phoneLinkHostCopy } from "../../shared/lib/platform.js";
import "./settings-sections.css";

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

  const revision = useRef(0);
  const load = useCallback(async () => {
    const request = ++revision.current;
    const res = await getJson("/api/system/lan-info");
    if (request === revision.current && res.ok && res.data?.success) setInfo(res.data.result);
  }, []);

  useEffect(() => {
    void load();
    return () => { revision.current += 1; };
  }, [load]);

  useEffect(() => {
    if (!info?.static_pin_set) return undefined;
    const timer = setInterval(() => {
      if (!document.hidden) void load();
    }, 30000);
    return () => clearInterval(timer);
  }, [info?.static_pin_set, load]);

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
      setPinStatus("✓ 固定配对码已保存");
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
    <div className="m-ui m-card m-fold m-settings-card">
      <FoldHeader variant="section" id="settings-phone-link" icon={Smartphone} title="手机连接" summary={hostSummary} defaultOpen={false} />
      <div className="m-settings-body">
        <p className="m-settings-desc">
          开启后，同一 Wi-Fi 下的手机 App 可连接这台电脑操作雕刻机（连接、预览、发送、急停）。手机连续 90 天未使用需重新配对。
        </p>

        <Check
          checked={Boolean(info.lan_access_saved)}
          disabled={busy}
          onChange={(checked) => void toggle(checked)}
          label="允许手机连接（重启生效）"
        />

        {info.restart_required && (
          <Warn tone="warn">设置已保存，重启 MOSS 后生效。</Warn>
        )}

        {info.lan_access_active && (
          <>
            <div className="m-settings-address-box">
              <span className="m-settings-address-label">手机 App 中填写的电脑地址</span>
              <span className="m-mono m-settings-address-val">{address || `本机 IP:${info.port}`}</span>
              {!address && <span className="m-settings-hint">{phoneLinkHostCopy().missingIpHint}</span>}
            </div>

            <div className="m-settings-block">
              <div className="m-settings-block-head">
                <span>固定配对码（6 位数字，90 天有效）</span>
                {info.static_pin_expires_at && (
                  <Pill tone={info.static_pin_set && !info.static_pin_paused_until ? "ok" : "warn"}>
                    {new Date(info.static_pin_expires_at * 1000).toLocaleDateString()} {info.static_pin_set ? "到期" : "已过期"}
                  </Pill>
                )}
              </div>
              {info.static_pin_paused_until && (
                <Warn tone="warn" role="status">输错次数过多，固定码暂停至 {new Date(info.static_pin_paused_until * 1000).toLocaleTimeString()}。可用临时码。</Warn>
              )}
              <div className="m-settings-row">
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
                  className="m-settings-input m-settings-input--pin m-mono"
                  placeholder={info.static_pin_set ? "输入新 6 位数字可修改" : "例如 888888"}
                  autoComplete="new-password"
                  id="settings-lan-static-pin"
                />
                <Button
                  size="sm"
                  variant="pri"
                  disabled={busy || staticPinInput.length !== 6}
                  onClick={() => void saveStaticPin()}
                  id="settings-lan-static-pin-save"
                >
                  保存固定码
                </Button>
                {(info.static_pin_set || info.static_pin_expires_at) && (
                  <Button
                    size="sm"
                    variant="sec"
                    disabled={busy}
                    onClick={() => void clearStaticPin()}
                    id="settings-lan-static-pin-clear"
                  >
                    清除固定码
                  </Button>
                )}
              </div>
              {pinStatus && <span className="m-settings-status-ok" role="status">{pinStatus}</span>}
            </div>

            <div className="m-settings-block">
              <div className="m-settings-block-head">
                <span>临时配对码与已配对设备</span>
              </div>
              <div className="m-settings-row">
                <Button
                  size="sm"
                  variant="sec"
                  icon={<KeyRound aria-hidden="true" />}
                  disabled={busy}
                  onClick={() => void generateCode()}
                >
                  {codeExpired ? "重新生成临时配对码 (5分钟)" : "生成临时配对码 (5分钟)"}
                </Button>
                {codeActive && (
                  <span className="m-mono m-phone-code-display" aria-label="临时配对码">
                    {code.value}
                  </span>
                )}
                {Number(info.paired_devices_count) > 0 && (
                  <Button
                    size="sm"
                    variant="sec"
                    className="m-settings-danger-btn"
                    disabled={busy}
                    onClick={() => void revokePairedDevices()}
                    title="清除所有已记住的手机连接授权"
                  >
                    撤销已配对设备 ({info.paired_devices_count}台)
                  </Button>
                )}
              </div>
              {codeActive && (
                <p className="m-settings-hint">
                  剩余 {formatRemainingTime(codeRemainingMs)} 内在手机上输入，配对成功后自动记住。
                </p>
              )}
              {codeExpired && (
                <Warn tone="warn" role="status">
                  临时配对码已满 5 分钟过期，请点击上方重新生成。
                </Warn>
              )}
            </div>
          </>
        )}
      </div>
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
    <div className="m-ui m-card m-fold m-settings-card">
      <FoldHeader variant="section" id="settings-phone-link" icon={Smartphone} title="连接电脑 MOSS" summary="本机独立模式" defaultOpen={false} />
      <div className="m-settings-body">
        <p className="m-settings-desc">
          连接后手机使用电脑上的数据（材料库、任务记录），通过电脑操作雕刻机；手机上材料与设置只读。
          需要电脑开着 MOSS 并在“偏好设置 → 手机连接”中允许手机连接，手机与电脑在同一个 WiFi。
        </p>
        <div className="m-settings-row">
          <input
            type="text"
            inputMode="url"
            className="m-settings-input m-mono"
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
          <Button
            size="sm"
            variant="pri"
            icon={<RefreshCw aria-hidden="true" />}
            disabled={busy}
            onClick={() => void connect()}
          >
            {busy ? "连接中…" : "连接"}
          </Button>
        </div>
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
    <div className="m-ui m-card m-fold m-settings-card">
      <FoldHeader variant="section" id="settings-phone-link" icon={Smartphone} title="连接电脑 MOSS" summary={`已连 ${remoteOriginLabel()}`} defaultOpen />
      <div className="m-settings-body">
        <div className="m-settings-address-box">
          <span className="m-settings-address-label">已连接电脑</span>
          <span className="m-mono m-settings-address-val">{remoteOriginLabel()}</span>
          <span className="m-settings-hint">材料、校准参数和系统设置只读，请在电脑上修改；以下其他设置项已隐藏。</span>
        </div>
        <div className="m-settings-row">
          <Button
            size="sm"
            variant="sec"
            icon={<Unlink aria-hidden="true" />}
            onClick={() => void disconnect()}
          >
            断开，改用手机本机模式
          </Button>
        </div>
      </div>
    </div>
  );
}
