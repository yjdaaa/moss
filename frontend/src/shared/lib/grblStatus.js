// GRBL / FluidNC 实时状态报告纯解析（供工作台与数字孪生共用，零 DOM 与业务状态依赖）。

const PIN_DEFINITIONS = {
  E: { label: "急停按钮 (E)", blocking: true },
  F: { label: "故障输入 (F)", blocking: true },
  D: { label: "安全门 (D)", blocking: true },
  X: { label: "X 轴限位 (X)", blocking: false },
  Y: { label: "Y 轴限位 (Y)", blocking: false },
  Z: { label: "Z 轴限位 (Z)", blocking: false },
  P: { label: "对刀探针 (P)", blocking: false },
  H: { label: "进给保持 (H)", blocking: false },
  R: { label: "软复位 (R)", blocking: false },
  S: { label: "循环启动 (S)", blocking: false },
};

const STATE_META = {
  Idle: { label: "空闲就绪 (Idle)", tone: "ok" },
  Run: { label: "加工运行 (Run)", tone: "info" },
  Jog: { label: "点动移轴 (Jog)", tone: "info" },
  Home: { label: "回零寻位 (Home)", tone: "info" },
  Hold: { label: "暂停保持 (Hold)", tone: "warn" },
  Door: { label: "安全门开 (Door)", tone: "bad" },
  Alarm: { label: "报警锁定 (Alarm)", tone: "bad" },
  Check: { label: "校验模式 (Check)", tone: "info" },
  Sleep: { label: "休眠态 (Sleep)", tone: "off" },
};

function parseTriplet(str) {
  if (!str) return null;
  const parts = str.split(",").map((s) => Number(s.trim()));
  if (parts.length < 2 || !Number.isFinite(parts[0]) || !Number.isFinite(parts[1])) {
    return null;
  }
  return {
    x: parts[0],
    y: parts[1],
    z: Number.isFinite(parts[2]) ? parts[2] : 0,
  };
}

/**
 * 解析 GRBL / FluidNC 的 `<State|MPos:...|WPos:...|Bf:...|FS:...|Pn:...|Ov:...|SD:...>` 报文。
 * 兼容传入完整对象（如 `{ state, raw, pins, planner_free, rx_buffer_free }`）或原始状态行字符串。
 */
export function parseGrblStatusReport(input, fallbackSummary = "") {
  let raw = "";
  if (typeof input === "string") {
    raw = input.trim();
  } else if (input && typeof input === "object") {
    raw = typeof input.raw === "string" ? input.raw.trim() : "";
  }

  // 从文本中提取 `<...>` 段
  const match = raw.match(/<([^>]+)>/);
  const inner = match ? match[1] : "";

  if (!inner && (!input || typeof input !== "object" || !input.state)) {
    return {
      online: false,
      state: "Offline",
      stateLabel: "未连接 / 无报文",
      tone: "off",
      mpos: null,
      wpos: null,
      wco: null,
      bf: null,
      fs: null,
      ov: null,
      pins: { raw: "", active: [] },
      sd: null,
      raw: raw || fallbackSummary || "",
    };
  }

  const fields = inner ? inner.split("|") : [];
  const rawState = (fields[0] || input?.state || "Unknown").trim();
  const baseState = rawState.split(":")[0];
  const meta = STATE_META[baseState] || { label: rawState || "未知状态", tone: "warn" };

  let mpos = null;
  let wpos = null;
  let wco = null;
  let bf = null;
  let fs = null;
  let ov = null;
  let pinsRaw = typeof input?.pins === "string" ? input.pins : "";
  let sd = null;

  for (let i = 1; i < fields.length; i++) {
    const f = fields[i].trim();
    if (f.startsWith("MPos:")) {
      mpos = parseTriplet(f.slice(5));
    } else if (f.startsWith("WPos:")) {
      wpos = parseTriplet(f.slice(5));
    } else if (f.startsWith("WCO:")) {
      wco = parseTriplet(f.slice(4));
    } else if (f.startsWith("Bf:")) {
      const parts = f.slice(3).split(",");
      const plannerFree = Number(parts[0]);
      const rxBufferFree = Number(parts[1]);
      if (Number.isFinite(plannerFree) || Number.isFinite(rxBufferFree)) {
        bf = {
          plannerFree: Number.isFinite(plannerFree) ? plannerFree : null,
          rxBufferFree: Number.isFinite(rxBufferFree) ? rxBufferFree : null,
        };
      }
    } else if (f.startsWith("FS:")) {
      const parts = f.slice(3).split(",");
      const feedRate = Number(parts[0]);
      const spindlePower = Number(parts[1]);
      fs = {
        feedRate: Number.isFinite(feedRate) ? feedRate : 0,
        spindlePower: Number.isFinite(spindlePower) ? spindlePower : 0,
      };
    } else if (f.startsWith("F:")) {
      const feedRate = Number(f.slice(2));
      if (Number.isFinite(feedRate)) {
        fs = { feedRate, spindlePower: fs?.spindlePower ?? 0 };
      }
    } else if (f.startsWith("Ov:")) {
      const parts = f.slice(3).split(",").map((v) => Number(v.trim()));
      if (parts.length >= 3 && parts.every(Number.isFinite)) {
        ov = { feed: parts[0], rapid: parts[1], spindle: parts[2] };
      }
    } else if (f.startsWith("Pn:")) {
      pinsRaw = f.slice(3).trim();
    } else if (f.startsWith("SD:")) {
      const sdBody = f.slice(3).trim();
      const comma = sdBody.indexOf(",");
      if (comma !== -1) {
        const pct = Number(sdBody.slice(0, comma));
        sd = {
          percent: Number.isFinite(pct) ? pct : null,
          path: sdBody.slice(comma + 1).trim(),
        };
      } else {
        sd = { percent: null, path: sdBody };
      }
    }
  }

  if (!bf && input && typeof input === "object") {
    if (Number.isFinite(input.planner_free) || Number.isFinite(input.rx_buffer_free)) {
      bf = {
        plannerFree: Number.isFinite(input.planner_free) ? input.planner_free : null,
        rxBufferFree: Number.isFinite(input.rx_buffer_free) ? input.rx_buffer_free : null,
      };
    }
  }

  if (!wpos && mpos && wco) {
    wpos = {
      x: mpos.x - wco.x,
      y: mpos.y - wco.y,
      z: mpos.z - wco.z,
    };
  }
  if (!mpos && wpos && wco) {
    mpos = {
      x: wpos.x + wco.x,
      y: wpos.y + wco.y,
      z: wpos.z + wco.z,
    };
  }

  const activePins = [];
  const seenPin = new Set();
  for (const ch of pinsRaw) {
    const code = ch.toUpperCase();
    if (seenPin.has(code)) continue;
    seenPin.add(code);
    const def = PIN_DEFINITIONS[code] || { label: `引脚 (${code})`, blocking: false };
    activePins.push({ code, label: def.label, blocking: def.blocking });
  }

  return {
    online: true,
    state: rawState,
    baseState,
    stateLabel: meta.label,
    tone: meta.tone,
    mpos,
    wpos,
    wco,
    bf,
    fs,
    ov,
    pins: {
      raw: pinsRaw,
      active: activePins,
      hasBlockingPin: activePins.some((p) => p.blocking),
    },
    sd,
    raw: raw || `<${rawState}>`,
  };
}
