import React, { useEffect, useRef, useState } from "react";
import { ArrowDown, ArrowUp, ChevronDown, ChevronUp } from "lucide-react";
import { showConfirm } from "../appDialog.js";
import { cameraDevicesView } from "../cameraState.js";
import { voiceApi } from "../voiceApi.js";
import { requestVoiceGoto } from "../voiceFocus.js";
import {
  VOICE_CAMERA_DEFAULT_OPTIONS,
  VOICE_CAMERA_SOURCE_LABELS,
  matchVoiceUsbCamera,
  moveVoiceCameraPriority,
  partitionExternalUsbDevices,
  sameCameraName,
  voiceCameraLastFrameText,
  voiceCameraPermissionView,
  voiceUsbBound,
  voiceErrorText,
} from "../voiceState.js";

const FRAME_TAG = { usb: "voice_usb", lan: "voice_lan" };

function Note({ note }) {
  if (!note) return null;
  return (
    <div className={`voice-hint voice-hint--${note.tone}`} role={note.tone === "ok" ? "status" : "alert"} data-voice-camera-note={note.tone}>
      {note.text}
    </div>
  );
}

/**
 * 「允许小智用这个摄像头」：`source` 为 `usb` 或 `lan`。
 * USB 沿用本页选中的那台（`usbLabel`），对不上时让用户选，绝不猜，也绝不选电脑内置摄像头。
 * 没插 USB 也能先打开；插上后的确认由页面层的 `usbWatch`（`useVoiceUsbWatch`）负责。
 */
export function VoiceCameraSwitch({ source, access, usbWatch = null, usbLabel = "", lanConfigured = false, onNavigate }) {
  const [note, setNote] = useState(null);
  const [choices, setChoices] = useState(null);
  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return () => { mountedRef.current = false; };
  }, []);
  // 换了一台摄像头，之前那次的提示和待选列表就不再适用
  useEffect(() => {
    setNote(null);
    setChoices(null);
  }, [usbLabel]);

  const { cameras, unavailable, busy } = access;
  const field = `${source}_enabled`;
  const allowed = cameras[field];
  // 页面上换成了另一台外置 USB 时才给「改用」；只读一次设备列表，不亮灯也不弹授权
  const [canReplace, setCanReplace] = useState(false);
  const bound = source === "usb" && voiceUsbBound(cameras);
  const maybeOther = bound && Boolean(usbLabel) && !sameCameraName(usbLabel, cameras.usb_device_name);
  useEffect(() => {
    setCanReplace(false);
    if (!maybeOther) return undefined;
    let alive = true;
    voiceApi.voiceCameraDevices().then((result) => {
      const { device } = matchVoiceUsbCamera(result?.devices, usbLabel);
      if (alive) setCanReplace(Boolean(device) && device.id !== cameras.usb_device_id);
    }, () => {});
    return () => { alive = false; };
  }, [maybeOther, usbLabel, cameras.usb_device_id]);
  const idPrefix = source === "usb" ? "camera-usb-voice" : "camera-mjpeg-voice";
  const say = (tone, text) => {
    if (mountedRef.current) setNote({ tone, text });
  };
  const openVision = () => {
    requestVoiceGoto({ tab: "models", group: "vision" });
    onNavigate?.("/voice");
  };

  const commit = async (patch) => {
    try {
      await access.save(patch);
      say("ok", "已允许小智用这个摄像头");
    } catch (error) {
      say("bad", `没有打开：${voiceErrorText(error)}`);
    }
  };

  const allowLan = async () => {
    const ok = await showConfirm(
      "你让小智看东西时，它会从局域网摄像头拍一张，交给当前的看图模型。照片只在内存里，不存盘。",
      { title: "允许小智用局域网摄像头？", tone: "warning", confirmText: "允许" },
    );
    if (ok) await commit({ lan_enabled: true });
  };

  const allowUsb = async (pickedId = "") => {
    setNote(null);
    usbWatch.clearNote();
    const result = await usbWatch.check();
    if (!mountedRef.current) return;
    if (["unsupported", "restricted", "denied"].includes(result.permission)) {
      say("bad", `没有打开：${voiceCameraPermissionView(result.permission).guide}`);
      return;
    }
    if (result.error) {
      say("bad", `没有打开：${result.error}`);
      return;
    }
    const { external } = partitionExternalUsbDevices(result.devices);
    if (!allowed && !pickedId) {
      const savedId = cameras.usb_device_id;
      const reopen = savedId ? !external.some((item) => item.id === savedId) : external.length === 0;
      if (reopen) {
        await openWithoutDevice(savedId ? usbName : "", result.permission);
        return;
      }
    }
    const match = pickedId
      ? { device: external.find((item) => item.id === pickedId) || null, reason: "gone" }
      : matchVoiceUsbCamera(result.devices, usbLabel);
    if (!match.device) {
      if (match.reason === "builtin") {
        say("warn", "当前选的是电脑内置或虚拟摄像头，不给小智用。请在上面换成外置 USB 摄像头。");
      } else if (external.length > 0) {
        setChoices(external);
        say("warn", "认不准是哪一台，请在下面选给小智用的摄像头。");
      } else {
        say("warn", "这台已经拔掉了，插好后再选。");
      }
      return;
    }
    if (await usbWatch.bind(match.device, result.permission, "允许小智用这个 USB 摄像头？") && mountedRef.current) setChoices(null);
  };

  /** 摄像头没插着时先打开：以前选过的沿用那台，从没选过的等插上再问。 */
  const openWithoutDevice = async (savedName, permission) => {
    if (savedName && permission !== "authorized") {
      const ok = await showConfirm(
        `「${savedName}」插回后就给小智用。\n\n接下来系统会问是否允许 MOSS 使用摄像头。`,
        { title: "允许小智用这个 USB 摄像头？", tone: "warning", confirmText: "允许" },
      );
      if (!ok || !mountedRef.current) return;
      if (!(await usbWatch.requestPermission())) return;
    }
    usbWatch.forgetDeclined();
    try {
      await access.save({ usb_enabled: true });
    } catch (error) {
      say("bad", `没有打开：${voiceErrorText(error)}`);
    }
  };

  const revoke = async () => {
    setChoices(null);
    usbWatch?.clearNote();
    try {
      await access.save({ [field]: false });
      say("ok", "已关闭，小智不会再用这个摄像头");
    } catch (error) {
      say("bad", `没有关掉：${voiceErrorText(error)}`);
    }
  };

  const allow = source === "usb" ? allowUsb : allowLan;
  const pending = usbWatch?.pending || null;
  const selectable = choices || pending?.external || [];
  const lanMissing = source === "lan" && !lanConfigured;
  const usbName = cameras.usb_device_name || "已选定的 USB 摄像头";
  const lastFrame = access.lastHostFrame?.source_tag === FRAME_TAG[source] ? voiceCameraLastFrameText(access.lastHostFrame) : "";

  return (
    <div className="camera-voice-access" id={`${idPrefix}-row`}>
      <label className="camera-voice-toggle">
        <input
          type="checkbox"
          id={`${idPrefix}-enabled`}
          checked={allowed}
          disabled={busy || (!allowed && lanMissing)}
          onChange={(e) => {
            const next = e.target.checked;
            void access.run(() => (next ? allow() : revoke()));
          }}
        />
        <span>允许小智用这个摄像头</span>
      </label>
      {!allowed && lanMissing && <p className="camera-usb-note">先在上面填写并保存视频地址，再打开。</p>}
      {bound && (
        <p className="camera-usb-note" id="camera-usb-voice-device">
          小智用的是「{usbName}」
          {canReplace && (
            <button type="button" className="voice-link-btn" id="camera-usb-voice-replace" disabled={busy} onClick={() => void access.run(() => allowUsb())}>
              改用当前选的这台
            </button>
          )}
        </p>
      )}
      {pending && <p className="camera-usb-note" id="camera-usb-voice-pending" role="status">{pending.text}</p>}
      {selectable.length > 0 && (
        <label className="camera-usb-field">
          <span>给小智用哪一台</span>
          <select
            id="camera-usb-voice-choice"
            className="text-input camera-usb-select"
            value=""
            disabled={busy}
            onChange={(e) => {
              const id = e.target.value;
              void access.run(() => allowUsb(id));
            }}
          >
            <option value="" disabled>请选择</option>
            {selectable.map((item) => (
              <option key={item.id} value={item.id}>{item.name}</option>
            ))}
          </select>
        </label>
      )}
      {allowed && unavailable && (
        <p className="camera-usb-note" id={`${idPrefix}-unavailable`}>
          {unavailable}
          {!access.toolOff && onNavigate && (
            <button type="button" className="voice-link-btn" data-voice-camera-goto-vision onClick={openVision}>去选看图模型</button>
          )}
        </p>
      )}
      {source === "lan" && allowed && lanConfigured && access.lanStatus?.ready === false && access.lanStatus.reason && (
        <p className="camera-usb-note" id="camera-mjpeg-voice-reason">{access.lanStatus.reason}</p>
      )}
      <Note note={note || usbWatch?.note} />
      {lastFrame && <p className="camera-usb-note" id={`${idPrefix}-last-frame`}>{lastFrame}</p>}
    </div>
  );
}

/** 有主机摄像头可用时才出现：默认用哪个，以及收起来的少用选项。 */
export function VoiceCameraPreferences({ access }) {
  const { cameras, busy } = access;
  const [open, setOpen] = useState(false);
  const [devices, setDevices] = useState(null);
  const [error, setError] = useState("");
  const hasHostCamera = voiceUsbBound(cameras) || cameras.lan_enabled;

  // 展开时才读一次小智列表；平时不为它发请求
  useEffect(() => {
    if (!open) return undefined;
    let alive = true;
    voiceApi.builtinStatus({ lite: true }).then(
      (status) => { if (alive) setDevices(cameraDevicesView(status).devices); },
      (err) => { if (alive) setError(`小智列表没读到：${voiceErrorText(err)}`); },
    );
    return () => { alive = false; };
  }, [open]);

  if (!hasHostCamera) return null;

  const save = (patch) => void access.run(async () => {
    setError("");
    try {
      await access.save(patch);
    } catch (err) {
      setError(`没有保存：${voiceErrorText(err)}`);
    }
  });
  const usable = (value) => value === "ask" || value === "xiaozhi" || (value === "usb" ? voiceUsbBound(cameras) : cameras[`${value}_enabled`]);
  const known = devices || [];
  // 名单里已经不在列表的设备也要列出来，否则没法取消
  const rows = [
    ...known.map((item) => ({ id: item.deviceId, title: item.title })),
    ...cameras.allowed_devices.filter((id) => !known.some((item) => item.deviceId === id)).map((id) => ({ id, title: id })),
  ];
  const limited = cameras.allowed_devices.length > 0;

  return (
    <div className="camera-voice-access" id="camera-voice-preferences">
      <label className="camera-usb-field">
        <span>小智默认用哪个摄像头</span>
        <select
          id="camera-voice-default"
          className="text-input camera-usb-select"
          value={cameras.default_source}
          disabled={busy}
          onChange={(e) => save({ default_source: e.target.value })}
        >
          {VOICE_CAMERA_DEFAULT_OPTIONS.filter((item) => usable(item.value) || item.value === cameras.default_source).map((item) => (
            <option key={item.value} value={item.value}>{item.label}{usable(item.value) ? "" : "（未允许）"}</option>
          ))}
        </select>
      </label>
      <button
        type="button"
        id="camera-voice-more"
        className="camera-mjpeg-auth-toggle"
        aria-expanded={open}
        onClick={() => setOpen((prev) => !prev)}
      >
        <span>更多选项</span>
        {open ? <ChevronUp size={14} aria-hidden="true" /> : <ChevronDown size={14} aria-hidden="true" />}
      </button>
      {open && (
        <>
          <label className="camera-voice-toggle">
            <input
              type="checkbox"
              id="camera-voice-fallback"
              checked={cameras.auto_fallback_unavailable}
              disabled={busy}
              onChange={(e) => save({
                auto_fallback_unavailable: e.target.checked,
                priority_order: e.target.checked ? cameras.priority_order : [],
              })}
            />
            <span>默认的用不了时，自动换下一个（会先说一声）</span>
          </label>
          {cameras.auto_fallback_unavailable && (
            <ol className="camera-voice-order" id="camera-voice-order">
              {cameras.priority_order.map((key, index) => (
                <li key={key} data-source={key}>
                  <span>{index + 1}. {VOICE_CAMERA_SOURCE_LABELS[key]}</span>
                  {[[-1, "上移", ArrowUp], [1, "下移", ArrowDown]].map(([delta, text, Icon]) => (
                    <button
                      key={text}
                      type="button"
                      className="camera-icon-btn"
                      aria-label={`${text} ${VOICE_CAMERA_SOURCE_LABELS[key]}`}
                      disabled={busy || !cameras.priority_order[index + delta]}
                      onClick={() => save({ priority_order: moveVoiceCameraPriority(cameras.priority_order, index, delta) })}
                    >
                      <Icon size={13} aria-hidden="true" />
                    </button>
                  ))}
                </li>
              ))}
            </ol>
          )}
          <label className="camera-usb-field">
            <span>哪些小智可以用</span>
            <select
              id="camera-voice-allowed"
              className="text-input camera-usb-select"
              value={limited ? "some" : "all"}
              disabled={busy || rows.length === 0}
              onChange={(e) => save({ allowed_devices: e.target.value === "all" ? [] : rows.map((item) => item.id) })}
            >
              <option value="all">所有已允许的小智</option>
              <option value="some">只限下面勾选的</option>
            </select>
          </label>
          {limited && rows.map((item) => {
            const checked = cameras.allowed_devices.includes(item.id);
            // 名单清空等于全部放行，所以最后一台不能取消
            const last = checked && cameras.allowed_devices.length === 1;
            return (
              <label className="camera-voice-toggle" key={item.id} title={last ? "至少留一台；要全部允许，请在上面选「所有已允许的小智」" : undefined}>
                <input
                  type="checkbox"
                  data-voice-camera-device={item.id}
                  checked={checked}
                  disabled={busy || last}
                  onChange={() => save({
                    allowed_devices: checked
                      ? cameras.allowed_devices.filter((id) => id !== item.id)
                      : [...cameras.allowed_devices, item.id],
                  })}
                />
                <span>{item.title}</span>
              </label>
            );
          })}
        </>
      )}
      {error && <div className="voice-hint voice-hint--bad" role="alert" id="camera-voice-preferences-error">{error}</div>}
    </div>
  );
}
