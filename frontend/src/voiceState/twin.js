// MOSS 全息机械眼与语音孪生的视图模型（官方 / 内置两条链路）。

import { maskLogLine } from "./diagnostics.js";

// ---------- MOSS 全息机械眼与语音孪生（2026-11-03；2026-11-17 删除自建链路） ----------

const SYMMETRIC_WAVE_WEIGHTS = [0.34, 0.50, 0.68, 0.84, 0.94, 1.0, 1.0, 0.94, 0.84, 0.68, 0.50, 0.34];
const THINKING_SCAN_BARS = [22, 34, 48, 62, 48, 34, 34, 48, 62, 48, 34, 22];
const PULSE_EVENT_BARS = [18, 30, 52, 74, 88, 64, 64, 88, 74, 52, 30, 18];
const ALERT_BARS = [42, 68, 42, 78, 42, 86, 86, 42, 78, 42, 68, 42];
const IDLE_BARS = [10, 12, 14, 16, 18, 20, 20, 18, 16, 14, 12, 10];
const WAITING_BARS = [8, 8, 12, 8, 8, 14, 14, 8, 8, 12, 8, 8];
const OFFLINE_BARS = [6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6];

function finiteNonNegativeInt(value, fallback = null) {
  if (value === null || value === undefined || value === "" || typeof value === "boolean") {
    return fallback;
  }
  const num = Number(value);
  if (!Number.isFinite(num) || num < 0) {
    return fallback;
  }
  return Math.trunc(num);
}

function sanitizeTwinLine(raw, maxLen = 140) {
  if (!raw) return "";
  const masked = maskLogLine(String(raw))
    .replace(/流式中间结果整句命中急停词（[^）]*）/g, "流式中间结果整句命中急停词")
    .replace(/开始播放本地歌曲：.+/g, "开始播放本地歌曲")
    .trim();
  return masked.length > maxLen ? `${masked.slice(0, maxLen)}…` : masked;
}

function sanitizeIdentifier(raw, maxLen = 48) {
  const clean = maskLogLine(String(raw || ""))
    .replace(/[\r\n\t]+/g, " ")
    .trim();
  return clean.length > maxLen ? `${clean.slice(0, maxLen)}…` : clean;
}

const MOSS_EYE_PALETTES = {
  offline: {
    coreStops: ["#e2e8f0", "#94a3b8", "#475569", "#1e293b", "#090d16"],
    glowStops: ["rgba(148, 163, 184, 0.14)", "rgba(71, 85, 105, 0.06)", "rgba(15, 23, 42, 0)"],
    accent: "#64748b",
    tempo: "dormant",
  },
  waiting: {
    coreStops: ["#ffffff", "#fef3c7", "#fbbf24", "#b45309", "#1c1004"],
    glowStops: ["rgba(251, 191, 36, 0.34)", "rgba(245, 158, 11, 0.14)", "rgba(251, 191, 36, 0)"],
    accent: "#fbbf24",
    tempo: "standby",
  },
  idle: {
    coreStops: ["#ffffff", "#ffc2cd", "#ff3b5c", "#990a1e", "#1e0005"],
    glowStops: ["rgba(255, 59, 92, 0.36)", "rgba(56, 189, 248, 0.16)", "rgba(255, 59, 92, 0)"],
    accent: "#ff3b5c",
    tempo: "cruise",
  },
  listening: {
    coreStops: ["#ffffff", "#bae6fd", "#38bdf8", "#0369a1", "#081426"],
    glowStops: ["rgba(56, 189, 248, 0.52)", "rgba(255, 59, 92, 0.24)", "rgba(56, 189, 248, 0)"],
    accent: "#38bdf8",
    tempo: "acoustic",
  },
  thinking: {
    coreStops: ["#ffffff", "#e9d5ff", "#a855f7", "#581c87", "#160526"],
    glowStops: ["rgba(168, 85, 247, 0.50)", "rgba(56, 189, 248, 0.24)", "rgba(168, 85, 247, 0)"],
    accent: "#a855f7",
    tempo: "neural",
  },
  pulse: {
    coreStops: ["#ffffff", "#ddd6fe", "#8b5cf6", "#4c1d95", "#130726"],
    glowStops: ["rgba(139, 92, 246, 0.52)", "rgba(255, 59, 92, 0.26)", "rgba(139, 92, 246, 0)"],
    accent: "#a78bfa",
    tempo: "neural",
  },
  speaking: {
    coreStops: ["#ffffff", "#ffe4e8", "#ff2a52", "#b80828", "#240007"],
    glowStops: ["rgba(255, 59, 92, 0.56)", "rgba(251, 113, 133, 0.28)", "rgba(255, 59, 92, 0)"],
    accent: "#ff3b5c",
    tempo: "stream",
  },
  alert: {
    coreStops: ["#ffffff", "#fef08a", "#f59e0b", "#dc2626", "#290602"],
    glowStops: ["rgba(245, 158, 11, 0.58)", "rgba(239, 68, 68, 0.30)", "rgba(245, 158, 11, 0)"],
    accent: "#f59e0b",
    tempo: "alert",
  },
  engraving: {
    coreStops: ["#ffffff", "#a7f3d0", "#10b981", "#047857", "#031c14"],
    glowStops: ["rgba(16, 185, 129, 0.54)", "rgba(56, 189, 248, 0.28)", "rgba(16, 185, 129, 0)"],
    accent: "#10b981",
    tempo: "laser",
  },
};

/**
 * 根据机械眼视觉状态返回核心球体渐变色与动态节奏配置（确定性纯函数）。
 */
export function mossEyeCorePalette(visualState = "idle") {
  return MOSS_EYE_PALETTES[visualState] || MOSS_EYE_PALETTES.idle;
}

/**
 * 生成 12 柱对称声波/指令脉冲高度（0..100，确定性纯函数，绝不生成随机假音频分贝）。
 * - `builtin` 的 `listening` / `speaking` 按真实 60ms PCM RMS 音量 `level` 缩放；
 * - `thinking` / `pulse` / `alert` / `idle` / `offline` 使用固定的状态几何图案。
 */
export function buildTwinWaveBars(visualState, level = 0) {
  const rawLevel = finiteNonNegativeInt(level, 0);
  const clamped = Math.max(0, Math.min(100, rawLevel));
  if ((visualState === "listening" || visualState === "speaking") && clamped > 0) {
    return SYMMETRIC_WAVE_WEIGHTS.map((weight) => Math.max(12, Math.min(100, Math.round(10 + clamped * 0.9 * weight))));
  }
  if (visualState === "listening" || visualState === "speaking") {
    return [14, 18, 22, 26, 30, 34, 34, 30, 26, 22, 18, 14];
  }
  if (visualState === "thinking") return [...THINKING_SCAN_BARS];
  if (visualState === "pulse") return [...PULSE_EVENT_BARS];
  if (visualState === "alert") return [...ALERT_BARS];
  if (visualState === "idle") return [...IDLE_BARS];
  if (visualState === "waiting") return [...WAITING_BARS];
  return [...OFFLINE_BARS];
}

function sessionPriority(state) {
  if (state === "speaking") return 4;
  if (state === "thinking") return 3;
  if (state === "listening") return 2;
  if (state === "idle") return 1;
  return 0;
}

function pickPrimarySession(sessions) {
  if (!Array.isArray(sessions) || sessions.length === 0) return null;
  return [...sessions].sort((a, b) => {
    const diff = sessionPriority(b?.state) - sessionPriority(a?.state);
    if (diff !== 0) return diff;
    return (finiteNonNegativeInt(b?.level, 0)) - (finiteNonNegativeInt(a?.level, 0));
  })[0];
}

/** 当前是否处于实时对话阶段（拾音 / 思考 / 播报），用于自动展开语音状态条。 */
export function isMossTwinConversing(visualState) {
  return visualState === "listening" || visualState === "thinking" || visualState === "speaking";
}

/**
 * 语音中心顶部「MOSS 全息语音孪生舱」按链路自适应的视图（确定性纯函数）。
 * - `builtin`：同步 60ms 真实 PCM 振幅 `level`、会话阶段、识别字数、已播句数与工具调用；
 * - `official`：同步官方云端 MCP 握手状态、累计 JSON-RPC 消息帧数与远端工具调用脉冲。
 * 其他取值（含 2026-11-17 删除的 `self_hosted`）按官方链路显示。
 * 内置状态还没读到（检测中）或读取失败（`builtinError`，或停着时最近一次刷新失败）都不能说成“未启动”，
 * 只有后端明确报告没在运行才算。
 */
export function mossEyeTwinView({
  mode = "official",
  status = null,
  builtinStatus = null,
  builtinError = "",
  mcpStatus = null,
  approvalCount = 0,
} = {}) {
  const normalizedMode = mode === "builtin" ? "builtin" : "official";
  const approvals = finiteNonNegativeInt(approvalCount, 0);
  const approvalAlert = approvals > 0;

  if (normalizedMode === "builtin") {
    const running = Boolean(builtinStatus?.running);
    const serviceState = running
      ? "running"
      : builtinError || builtinStatus?.poll_error
        ? "error"
        : builtinStatus
          ? "stopped"
          : "loading";
    const sessions = Array.isArray(builtinStatus?.sessions) ? builtinStatus.sessions : [];
    const events = Array.isArray(builtinStatus?.events) ? builtinStatus.events : [];
    const primary = pickPrimarySession(sessions);
    const rawState = primary?.state || "idle";
    const activeAudio = running && sessions.length > 0 && (rawState === "listening" || rawState === "speaking");
    const level = activeAudio ? Math.max(0, Math.min(100, finiteNonNegativeInt(primary?.level, 0))) : 0;
    const activeTool = sanitizeIdentifier(primary?.active_tool, 48);
    const emotion = sanitizeIdentifier(primary?.emotion, 24);
    const utteranceChars = finiteNonNegativeInt(primary?.utterance_chars, 0);
    const spokenSentences = finiteNonNegativeInt(primary?.spoken_sentences, 0);

    let visualState = "offline";
    if (running) {
      if (sessions.length > 0 && rawState === "speaking") visualState = "speaking";
      else if (sessions.length > 0 && rawState === "thinking") visualState = "thinking";
      else if (sessions.length > 0 && rawState === "listening") visualState = "listening";
      else if (approvalAlert) visualState = "alert";
      else if (sessions.length === 0) visualState = "waiting";
      else visualState = "idle";
    } else if (approvalAlert) {
      visualState = "alert";
    }

    let headline = {
      loading: "正在检测内置服务状态…",
      error: "读取内置服务状态失败 · 是否在运行未知",
      stopped: "内置服务未启动 · 小智未连接",
    }[serviceState];
    if (running) {
      if (sessions.length === 0) {
        headline = "内置服务运行中 · 等待小智连接";
      } else if (rawState === "speaking") {
        headline = "MOSS 正在说话";
      } else if (rawState === "thinking") {
        headline = activeTool ? `正在执行 · ${activeTool}` : "正在思考回答";
      } else if (rawState === "listening") {
        headline = level > 0 ? "正在听你说话" : "麦克风已开启 · 请说话";
      } else if (approvalAlert) {
        headline = `等待电脑批准 (${approvals} 项)`;
      } else {
        headline = `小智已连接 (${sessions.length} 台) · 随时唤醒`;
      }
    }

    const latestEvent = sanitizeTwinLine(events[0]?.text);
    const subline = latestEvent
      || (running
        ? `当前模式：${builtinStatus?.mode === "chat" ? "AI 对话" : "回声测试"}`
        : serviceState === "error"
          ? sanitizeTwinLine(builtinError || builtinStatus?.poll_error)
          : serviceState === "loading"
            ? "读到状态后，这里显示小智当前的对话状态与音量"
            : "启动内置语音服务后，这里显示小智当前的对话状态与音量");

    const progressValue = spokenSentences > 0
      ? `已播 ${spokenSentences} 句`
      : activeTool
        ? activeTool
        : emotion
          ? `情绪 ${emotion}`
          : !running
            ? { loading: "检测中", error: "读取失败", stopped: "未运行" }[serviceState]
            : sessions.length === 0
              ? "等待连接"
              : "待命";

    return {
      mode: "builtin",
      serviceState,
      visualState,
      sourceBadge: "内置语音",
      sourceLabel: "本机实时语音对话",
      level,
      approvalAlert,
      approvalCount: approvals,
      activePolling: running && sessions.some((s) => s?.state === "listening" || s?.state === "thinking" || s?.state === "speaking"),
      headline,
      subline,
      bars: buildTwinWaveBars(visualState, level),
      metrics: [
        { label: "在线小智", value: serviceState === "loading" || serviceState === "error" ? "—" : `${sessions.length} 台` },
        { label: "实时振幅", value: activeAudio ? `${level}%` : "0% (静音)" },
        { label: "本轮识别", value: utteranceChars > 0 ? `${utteranceChars} 字` : "—" },
        { label: "播报/路由", value: progressValue },
      ],
    };
  }

  // official 官方链路
  const configured = Boolean(status?.mcp_endpoint || mcpStatus?.configured);
  const bridgeConnected = Boolean(status?.bridge?.connected ?? mcpStatus?.connected);
  const mcpTools = Array.isArray(status?.mcp?.tools) ? status.mcp.tools : [];
  const latestCalledTool = [...mcpTools].filter((t) => finiteNonNegativeInt(t?.calls, 0) > 0).sort((a, b) => (Number(b?.last_at) || 0) - (Number(a?.last_at) || 0))[0];
  const messagesCount = finiteNonNegativeInt(mcpStatus?.messages_count, 0);
  const rawLastRequest = String(mcpStatus?.last_request || (latestCalledTool ? `tools/call: ${latestCalledTool.name}` : "")).trim();
  const lastRequest = sanitizeTwinLine(rawLastRequest, 72);
  const lastRequestTime = sanitizeIdentifier(mcpStatus?.last_request_time, 16);
  const hasToolCall = lastRequest.startsWith("tools/call:");
  const toolName = hasToolCall ? sanitizeIdentifier(lastRequest.slice("tools/call:".length), 48) : "";
  const recentEvent = Array.isArray(mcpStatus?.recent_events) && mcpStatus.recent_events[0]
    ? sanitizeTwinLine(mcpStatus.recent_events[0])
    : "";
  const rawToolsCount = finiteNonNegativeInt(mcpStatus?.tools_count, null);
  const enabledToolsCount = rawToolsCount !== null
    ? rawToolsCount
    : mcpTools.length > 0
      ? mcpTools.filter((t) => t?.enabled !== false).length
      : null;

  let visualState = "offline";
  if (approvalAlert) {
    visualState = "alert";
  } else if (configured && bridgeConnected) {
    visualState = hasToolCall ? "pulse" : "idle";
  }

  let headline = "尚未填写官方接入点";
  if (approvalAlert) {
    headline = `收到受控操作 · ${approvals} 项待电脑批准`;
  } else if (!configured) {
    headline = "尚未填写官方接入点 · 请在下方配置";
  } else if (!bridgeConnected) {
    headline = "小智接入点未连接 · 正在等待连接";
  } else if (hasToolCall) {
    headline = `收到小智指令 · ${toolName}`;
  } else {
    headline = "小智云端连接正常 · 等待语音指令";
  }

  const subline = recentEvent
    || "日常对话在小智云端处理；调用雕刻机工具时在此同步显示";

  return {
    mode: "official",
    visualState,
    sourceBadge: "官方小智",
    sourceLabel: "小智云端接入点",
    level: 0,
    approvalAlert,
    approvalCount: approvals,
    activePolling: false,
    headline,
    subline,
    bars: buildTwinWaveBars(visualState, 0),
    metrics: [
      { label: "云端网关", value: bridgeConnected ? "已握手在线" : configured ? "连接中断" : "未配置" },
      { label: "指令帧数", value: `${messagesCount} 帧` },
      { label: "最近指令", value: lastRequest ? `${lastRequest}${lastRequestTime ? ` (${lastRequestTime})` : ""}` : "暂无调用" },
      { label: "可用工具", value: enabledToolsCount !== null ? `${enabledToolsCount} 项` : "—" },
    ],
  };
}

/**
 * 左侧全局导航栏（SideNav）左上角 MOSS 光学机械眼的「硬件 + 加工 + 语音 + 审批」多维实时状态推导。
 * - 外环（`hardwareState`）：反映激光硬件握手连接与 G-code 加工任务（`engraving` / `online` / `fault` / `unprobed`）；
 * - 内核（`visualState`）：反映安全警戒、实时语音拾音/思考/播报、MCP 工具脉冲与激光雕刻聚焦。
 */
export function globalEyeSensorView({
  mcpStatus = null,
  voiceStatus = null,
  approvalCount = 0,
  connectionStatus = null,
  activeJobs = [],
} = {}) {
  const approvals = finiteNonNegativeInt(approvalCount, 0);
  const jobs = Array.isArray(activeJobs) ? activeJobs.filter(Boolean) : [];
  const hasUncertainJob = jobs.some((job) => Boolean(job?.unknown || job?.state === "unknown"));
  const activeJobCount = jobs.length;
  const primaryJob = jobs[0] || null;
  const rawJobPercent = finiteNonNegativeInt(primaryJob?.percent, null);
  const jobProgress = rawJobPercent !== null ? Math.max(0, Math.min(100, rawJobPercent)) : null;

  let hardwareState = "unprobed";
  let hwLabel = "";
  if (hasUncertainJob) {
    hardwareState = "fault";
    hwLabel = "雕刻机任务连接状态未知（请现场确认）";
  } else if (activeJobCount > 0) {
    hardwareState = "engraving";
    hwLabel = jobProgress !== null ? `雕刻机加工中 ${jobProgress}%` : `雕刻机加工进行中（${activeJobCount} 项）`;
  } else if (connectionStatus?.connected) {
    hardwareState = "online";
    hwLabel = "雕刻机已连接";
  } else if (connectionStatus?.checkedAt) {
    hardwareState = "fault";
    hwLabel = "雕刻机未连接";
  }

  const withHwSuffix = (baseLabel) => (hwLabel ? `${baseLabel} · ${hwLabel}` : baseLabel);
  const engravingBadge = jobProgress !== null ? `正在发送 ${jobProgress}%` : "正在发送加工";

  if (approvals > 0) {
    return {
      visualState: "alert",
      hardwareState,
      jobProgress,
      level: 0,
      shortBadge: `待批准 (${approvals})`,
      label: withHwSuffix(`MOSS 警戒：${approvals} 个请求等待批准`),
    };
  }
  if (hasUncertainJob) {
    return {
      visualState: "alert",
      hardwareState,
      jobProgress,
      level: 0,
      shortBadge: "雕刻机连接异常",
      label: "MOSS 警戒：雕刻机任务连接异常，请在机器旁确认停稳",
    };
  }

  const mode = voiceStatus?.mode || "official";
  if (mode === "builtin") {
    const phase = voiceStatus?.phase || null;
    const level = Math.max(0, Math.min(100, finiteNonNegativeInt(voiceStatus?.level, 0)));
    const sessions = finiteNonNegativeInt(voiceStatus?.device_sessions, null);
    if (phase === "speaking") {
      return {
        visualState: "speaking",
        hardwareState,
        jobProgress,
        level,
        shortBadge: activeJobCount > 0 ? `播报中 · ${engravingBadge}` : `正在播报 ${level}%`,
        label: withHwSuffix(`MOSS 正在播报（振幅 ${level}%）`),
      };
    }
    if (phase === "thinking") {
      return {
        visualState: "thinking",
        hardwareState,
        jobProgress,
        level: 0,
        shortBadge: activeJobCount > 0 ? `思考中 · ${engravingBadge}` : "正在思考",
        label: withHwSuffix("MOSS 正在思考 / 调用工具"),
      };
    }
    if (phase === "listening") {
      return {
        visualState: "listening",
        hardwareState,
        jobProgress,
        level,
        shortBadge: activeJobCount > 0 ? `拾音中 · ${engravingBadge}` : `正在拾音 ${level}%`,
        label: withHwSuffix(`MOSS 正在倾听（振幅 ${level}%）`),
      };
    }
    if (activeJobCount > 0) {
      const voiceNote =
        sessions !== null && sessions > 0
          ? ` · 内置服务运行中 · 小智已连接（${sessions} 台）`
          : sessions === 0
            ? " · 内置服务已启动（小智未连接）"
            : " · 内置服务未启动";
      return {
        visualState: "engraving",
        hardwareState,
        jobProgress,
        level: jobProgress !== null ? Math.max(25, jobProgress) : 60,
        shortBadge: engravingBadge,
        label: `${hwLabel}${voiceNote}`,
      };
    }
    if (sessions !== null && sessions > 0) {
      return {
        visualState: "idle",
        hardwareState,
        jobProgress,
        level: 0,
        shortBadge: hardwareState === "online" ? "雕刻机·小智已连" : sessions > 1 ? `小智已连 (${sessions}台)` : "小智已连",
        label:
          hardwareState === "online"
            ? `雕刻机已连接 · 内置服务运行中 · 小智已连接（${sessions} 台）`
            : withHwSuffix(`内置服务运行中 · 小智已连接（${sessions} 台）`),
      };
    }
    if (sessions === 0) {
      return {
        visualState: hardwareState === "online" ? "idle" : "waiting",
        hardwareState,
        jobProgress,
        level: 0,
        shortBadge: hardwareState === "online" ? "雕刻机·服务已启" : "内置服务已启",
        label:
          hardwareState === "online"
            ? "雕刻机已连接 · 内置服务已启动 · 小智未连接"
            : withHwSuffix("内置服务已启动 · 小智未连接"),
      };
    }
    if (hardwareState === "online") {
      return {
        visualState: "idle",
        hardwareState,
        jobProgress,
        level: 0,
        shortBadge: "雕刻机已连",
        label: "雕刻机已连接 · 内置服务未启动 · 小智未连接",
      };
    }
    return {
      visualState: "offline",
      hardwareState,
      jobProgress,
      level: 0,
      shortBadge: hardwareState === "fault" ? "雕刻机未连接" : "未连接 · 待机",
      label: withHwSuffix("内置服务未启动 · 小智未连接"),
    };
  }

  const connected = Boolean(mcpStatus?.connected);
  const lastReq = sanitizeTwinLine(mcpStatus?.last_request, 72);
  if (connected && lastReq.startsWith("tools/call:")) {
    return {
      visualState: "pulse",
      hardwareState,
      jobProgress,
      level: 0,
      shortBadge: activeJobCount > 0 ? `执行指令 · ${engravingBadge}` : "收到小智指令",
      label: withHwSuffix(`小智最近调用：${sanitizeIdentifier(lastReq.slice("tools/call:".length), 48)}`),
    };
  }
  if (activeJobCount > 0) {
    return {
      visualState: "engraving",
      hardwareState,
      jobProgress,
      level: jobProgress !== null ? Math.max(25, jobProgress) : 60,
      shortBadge: engravingBadge,
      label: `${hwLabel} · ${connected ? "官方小智已连接" : "官方小智未连接"}`,
    };
  }
  if (!connected) {
    if (hardwareState === "online") {
      return {
        visualState: "idle",
        hardwareState,
        jobProgress,
        level: 0,
        shortBadge: "雕刻机已连",
        label: "雕刻机已连接 · 官方小智未连接",
      };
    }
    return {
      visualState: "offline",
      hardwareState,
      jobProgress,
      level: 0,
      shortBadge: hardwareState === "fault" ? "雕刻机未连接" : "未连接 · 待机",
      label: withHwSuffix("官方小智未连接"),
    };
  }
  return {
    visualState: "idle",
    hardwareState,
    jobProgress,
    level: 0,
    shortBadge: hardwareState === "online" ? "雕刻机·官方小智" : "官方小智已连",
    label: withHwSuffix("官方小智 MCP 桥已连接"),
  };
}
