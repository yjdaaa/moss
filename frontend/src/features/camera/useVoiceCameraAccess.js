import { useCallback, useEffect, useRef, useState } from "react";
import { isVoiceCenterAvailable, voiceApi } from "../../shared/voice/voiceApi.js";
import { extractVoiceCameraStatus, extractVoiceCamerasConfig, voiceCamerasForm } from "../../shared/voice/voiceState.js";

/**
 * 摄像头页上“给小智用”的设置（只在桌面主窗口可用，其余环境 `access` 为 null）。
 * 每次只提交改动的那几项，看图来源与留图由后端保留已保存的值。
 * `unavailable` 是现在看不了图的原因（没有看图模型、工具被关掉等），与小智说出来的是同一句。
 * `lanRevision` 是局域网视频地址的版本号，改了地址就重读一次可用状态。
 */
export function useVoiceCameraAccess({ enabled, lanRevision }) {
  const available = enabled && isVoiceCenterAvailable();
  const [state, setState] = useState(null);
  const [busy, setBusy] = useState(false);
  const mountedRef = useRef(true);
  const busyRef = useRef(false);
  // 读取和写入都换号，回来时号已变的读取作废：刚关掉的开关不能被旧响应改回去
  const epochRef = useRef(0);

  const apply = useCallback((vision) => {
    const status = extractVoiceCameraStatus(vision);
    setState({
      unavailable: vision.unavailable_reason || "",
      toolOff: vision.resolved_target?.kind === "disabled",
      cameras: voiceCamerasForm(extractVoiceCamerasConfig(vision)),
      lanStatus: status.lanStatus,
      lastHostFrame: status.lastHostFrame,
    });
  }, []);

  const refresh = useCallback(async () => {
    const epoch = ++epochRef.current;
    const vision = await voiceApi.visionStatus().catch(() => null);
    if (!mountedRef.current || epoch !== epochRef.current || !vision?.settings) return;
    apply(vision);
  }, [apply]);

  useEffect(() => {
    mountedRef.current = true;
    if (!available) return undefined;
    void refresh();
    const onVisibility = () => {
      if (!document.hidden && !busyRef.current) void refresh();
    };
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      mountedRef.current = false;
      document.removeEventListener("visibilitychange", onVisibility);
    };
  }, [available, lanRevision, refresh]);

  /** 同一时间只做一件事：确认、系统授权和保存期间，其余开关都不能点。 */
  const run = useCallback(async (task) => {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy(true);
    try {
      await task();
    } finally {
      busyRef.current = false;
      if (mountedRef.current) setBusy(false);
    }
  }, []);

  /** 保存 `voice_cameras` 里改动的几项。失败时抛出后端原因。 */
  const save = useCallback(async (patch) => {
    epochRef.current += 1;
    try {
      const next = await voiceApi.visionSave({ voice_cameras: patch });
      if (mountedRef.current) apply(next);
      epochRef.current += 1;
    } catch (error) {
      void refresh();
      throw error;
    }
  }, [apply, refresh]);

  return available && state ? { ...state, busy, run, save } : null;
}
