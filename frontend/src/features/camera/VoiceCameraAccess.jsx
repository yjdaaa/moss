import React, { useEffect, useRef, useState } from "react";
import { ArrowDown, ArrowUp, ChevronRight } from "lucide-react";
import { CardBlock, Check, IconButton, LinkButton, PickerSelect, Row, Warn } from "../../ui/index.js";
import { showConfirm } from "../../ui/appDialog.js";
import { cameraDevicesView } from "./cameraState.js";
import { voiceApi } from "../../shared/voice/voiceApi.js";
import { requestVoiceGoto } from "../../shared/lib/voiceRoutePaths.js";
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
} from "../../shared/voice/voiceState.js";

const FRAME_TAG = { usb: "voice_usb", lan: "voice_lan" };

function Note({ note }) {
  if (!note) return null;
  const tone = note.tone === "bad" ? "error" : note.tone === "warn" ? "warn" : "info";
  return (
    <Warn tone={tone} data-voice-camera-note={note.tone}>
      {note.text}
    </Warn>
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
    // 插着别的外置时不能沿用旧编号：用户看着的是现在这台
    if (!allowed && !pickedId && external.length === 0) {
      await openWithoutDevice(cameras.usb_device_id ? usbName : "", result.permission);
      return;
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

  /** 一台外置都没插时先打开：以前选过的沿用那台，从没选过的等插上再问。 */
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
    <CardBlock className="m-camera-stack" id={`${idPrefix}-row`}>
      <Check
        id={`${idPrefix}-enabled`}
        checked={allowed}
        disabled={busy || (!allowed && lanMissing)}
        onChange={(next) => void access.run(() => (next ? allow() : revoke()))}
        label="允许小智用这个摄像头"
      />
      {!allowed && lanMissing ? (
        <p className="m-camera-note">先在上面填写并保存视频地址，再打开。</p>
      ) : null}
      {bound ? (
        <p className="m-camera-note" id="camera-usb-voice-device">
          小智用的是「{usbName}」{" "}
          {canReplace ? (
            <LinkButton
              id="camera-usb-voice-replace"
              disabled={busy}
              onClick={() => void access.run(() => allowUsb())}
            >
              改用当前选的这台
            </LinkButton>
          ) : null}
        </p>
      ) : null}
      {pending ? (
        <p className="m-camera-note" id="camera-usb-voice-pending" role="status">{pending.text}</p>
      ) : null}
      {selectable.length > 0 ? (
        <Row
          title={<label htmlFor="camera-usb-voice-choice">给小智用哪一台</label>}
          trailing={(
            <PickerSelect
              id="camera-usb-voice-choice"
              title="给小智用哪一台"
              className="m-camera-select"
              value=""
              placeholder="请选择"
              disabled={busy}
              options={[
                { value: "", label: "请选择", disabled: true },
                ...selectable.map((item) => ({ value: item.id, label: item.name })),
              ]}
              onSelect={(id) => { void access.run(() => allowUsb(id)); }}
            />
          )}
        />
      ) : null}
      {allowed && unavailable ? (
        <p className="m-camera-note" id={`${idPrefix}-unavailable`}>
          {unavailable}{" "}
          {!access.toolOff && onNavigate ? (
            <LinkButton data-voice-camera-goto-vision onClick={openVision}>
              去选看图模型
            </LinkButton>
          ) : null}
        </p>
      ) : null}
      {source === "lan" && allowed && lanConfigured && access.lanStatus?.ready === false && access.lanStatus.reason ? (
        <p className="m-camera-note" id="camera-mjpeg-voice-reason">{access.lanStatus.reason}</p>
      ) : null}
      <Note note={note || usbWatch?.note} />
      {lastFrame ? <p className="m-camera-note" id={`${idPrefix}-last-frame`}>{lastFrame}</p> : null}
    </CardBlock>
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
    <div id="camera-voice-preferences">
      <Row
        title={<label htmlFor="camera-voice-default">小智默认用哪个摄像头</label>}
        trailing={(
          <PickerSelect
            id="camera-voice-default"
            title="小智默认用哪个摄像头"
            className="m-camera-select"
            value={cameras.default_source}
            disabled={busy}
            options={VOICE_CAMERA_DEFAULT_OPTIONS
              .filter((item) => usable(item.value) || item.value === cameras.default_source)
              .map((item) => ({
                value: item.value,
                label: `${item.label}${usable(item.value) ? "" : "（未允许）"}`,
              }))}
            onSelect={(next) => save({ default_source: next })}
          />
        )}
      />
      <div className={`m-disclosure${open ? " is-open" : ""}`}>
        <button
          type="button"
          id="camera-voice-more"
          className="m-disclosure-btn"
          aria-expanded={open}
          onClick={() => setOpen((prev) => !prev)}
        >
          <span className="m-disclosure-title">更多选项</span>
          <ChevronRight className="m-disclosure-chev" aria-hidden="true" />
        </button>
        {open ? (
          <div className="m-disclosure-body">
            <div className="m-camera-stack">
              <Check
                id="camera-voice-fallback"
                checked={cameras.auto_fallback_unavailable}
                disabled={busy}
                onChange={(checked) => save({
                  auto_fallback_unavailable: checked,
                  priority_order: checked ? cameras.priority_order : [],
                })}
                label="默认的用不了时，自动换下一个（会先说一声）"
              />
              {cameras.auto_fallback_unavailable ? (
                <ol className="m-camera-order" id="camera-voice-order">
                  {cameras.priority_order.map((key, index) => (
                    <li key={key} data-source={key}>
                      <span>{index + 1}. {VOICE_CAMERA_SOURCE_LABELS[key]}</span>
                      {[[-1, "上移", ArrowUp], [1, "下移", ArrowDown]].map(([delta, text, Icon]) => (
                        <IconButton
                          key={text}
                          size="sm"
                          label={`${text} ${VOICE_CAMERA_SOURCE_LABELS[key]}`}
                          disabled={busy || !cameras.priority_order[index + delta]}
                          onClick={() => save({ priority_order: moveVoiceCameraPriority(cameras.priority_order, index, delta) })}
                        >
                          <Icon aria-hidden="true" />
                        </IconButton>
                      ))}
                    </li>
                  ))}
                </ol>
              ) : null}
              <Row
                title={<label htmlFor="camera-voice-allowed">哪些小智可以用</label>}
                trailing={(
                  <PickerSelect
                    id="camera-voice-allowed"
                    title="哪些小智可以用"
                    className="m-camera-select"
                    value={limited ? "some" : "all"}
                    disabled={busy || rows.length === 0}
                    options={[
                      { value: "all", label: "所有已允许的小智" },
                      { value: "some", label: "只限下面勾选的" },
                    ]}
                    onSelect={(next) => save({ allowed_devices: next === "all" ? [] : rows.map((item) => item.id) })}
                  />
                )}
              />
              {limited ? rows.map((item) => {
                const checked = cameras.allowed_devices.includes(item.id);
                // 名单清空等于全部放行，所以最后一台不能取消
                const last = checked && cameras.allowed_devices.length === 1;
                return (
                  <Check
                    key={item.id}
                    data-voice-camera-device={item.id}
                    checked={checked}
                    disabled={busy || last}
                    title={last ? "至少留一台；要全部允许，请在上面选「所有已允许的小智」" : undefined}
                    onChange={() => save({
                      allowed_devices: checked
                        ? cameras.allowed_devices.filter((id) => id !== item.id)
                        : [...cameras.allowed_devices, item.id],
                    })}
                    label={item.title}
                  />
                );
              }) : null}
            </div>
          </div>
        ) : null}
      </div>
      {error ? (
        <CardBlock>
          <Warn tone="error" id="camera-voice-preferences-error">{error}</Warn>
        </CardBlock>
      ) : null}
    </div>
  );
}
