/**
 * Pure view helpers for draw-lab job summary UI.
 * Keep React-free so Node can unit-test nearest-thickness labeling.
 */

export function isNearestThicknessMatch(summary) {
  return Boolean(summary && summary.match_type === "nearest_thickness");
}

export function sendBadgeLabel(summary) {
  if (!summary) return "等待预览";
  return summary.can_send === true ? "可确认发送" : "不可发送";
}

export function summaryAllowsConfirmSend(summary, nextActions) {
  return Boolean(
    summary?.can_send === true &&
      Array.isArray(nextActions) &&
      nextActions.includes("confirm_send"),
  );
}

export function thicknessDisplayRows(summary) {
  if (!summary) return [];
  if (isNearestThicknessMatch(summary)) {
    return [
      { label: "请求厚度", valueKey: "thickness_mm" },
      { label: "参数厚度", valueKey: "matched_thickness_mm" },
    ];
  }
  return [{ label: "厚度", valueKey: "thickness_mm" }];
}

export function nearestThicknessWarning(summary, formatWithUnit) {
  if (!isNearestThicknessMatch(summary)) return null;
  const format =
    typeof formatWithUnit === "function"
      ? formatWithUnit
      : (value, unit) => (value == null || value === "" ? "" : `${value} ${unit}`);
  return (
    `未找到请求厚度 ${format(summary.thickness_mm, "mm")} 的精确参数，已使用参数厚度 ` +
    `${format(summary.matched_thickness_mm, "mm")}；正式加工前请确认并建议小样测试。`
  );
}

/** Backend may emit the same nearest-thickness note; drop those synonyms once UI shows nearestWarning. */
export function isNearestThicknessSynonymWarning(text) {
  const value = String(text || "");
  if (!value) return false;
  return (
    value.includes("最近厚度") ||
    (value.includes("请求") && value.includes("参数") && value.includes("厚度")) ||
    (value.includes("未找到请求厚度") && value.includes("参数厚度"))
  );
}

/**
 * Single list for JobSummaryCard: at most one nearest-thickness note, then other warnings.
 * Prefer frontend nearestThicknessWarning wording when match_type is nearest_thickness.
 */
export function summaryDisplayWarnings(summary, formatWithUnit) {
  const backend = Array.isArray(summary?.warnings) ? summary.warnings.filter(Boolean) : [];
  const nearest = nearestThicknessWarning(summary, formatWithUnit);
  const list = nearest
    ? [nearest, ...backend.filter((item) => !isNearestThicknessSynonymWarning(item))]
    : [...backend];
  const airNotice = extractUploadedAirAssistNotice(summary);
  if (airNotice && !list.includes(airNotice)) {
    list.push(airNotice);
  }
  return list;
}

const LAYER_KIND_LABEL = {
  image: "图片雕刻",
  engrave: "矢量雕刻",
  cut: "切割",
};

/** 单层气泵状态短文案：`开(M8)` / `开(M7)` / `关`。 */
export function formatLayerAirLabel(layer) {
  if (layer?.air !== true) return "关";
  const raw = typeof layer?.air_command === "string" ? layer.air_command.trim().toUpperCase() : "";
  if (raw === "M7" || raw === "M8") return `开(${raw})`;
  return "开";
}

/** 单层刻法只读短文案。 */
export function formatLayerCraftLabel(layer) {
  const kind = typeof layer?.kind === "string" ? layer.kind : "";
  const mode = typeof layer?.mode === "string" ? layer.mode : "";
  if (kind === "image" || mode === "raster") return "光栅扫描";
  if (kind === "cut" || mode === "cut") return "轮廓切割";
  if (kind === "engrave" || mode === "vector") {
    return layer?.vector_style === "fill" ? "矢量填充" : "矢量轮廓";
  }
  return "自动";
}

/**
 * 整理 `artifacts.layers[]`（或 `job_summary.layers[]`）供画板摘要卡、发送确认框、审批卡、AI 预览窗、作业坞与孪生页共用。
 */
export function formatLayerSummaryRows(layers) {
  if (!Array.isArray(layers) || layers.length === 0) return [];
  const valid = layers.filter((item) => item && typeof item === "object");
  if (valid.length === 0) return [];
  return valid.map((layer, idx) => {
    const kind = typeof layer.kind === "string" && LAYER_KIND_LABEL[layer.kind]
      ? layer.kind
      : layer.mode === "cut"
        ? "cut"
        : layer.mode === "raster"
          ? "image"
          : "engrave";
    const label = (typeof layer.label === "string" && layer.label.trim()) || LAYER_KIND_LABEL[kind] || "图层";
    const craftLabel = formatLayerCraftLabel({ ...layer, kind });
    const scale = Number(layer.power_scale) > 0 ? Number(layer.power_scale) : 1000;
    const rawPct = Number(layer.power_percent);
    const rawPower = Number(layer.power);
    const powerPercent = Number.isFinite(rawPct) && rawPct > 0
      ? Number(rawPct.toFixed(1))
      : Number.isFinite(rawPower) && rawPower > 0
        ? Number(((rawPower * 100) / scale).toFixed(1))
        : null;
    const powerText = powerPercent !== null ? `${powerPercent}%` : "—";
    const feedNum = Number(layer.feed_rate ?? layer.speed);
    const feedRate = Number.isFinite(feedNum) && feedNum > 0 ? Math.round(feedNum) : null;
    const feedText = feedRate !== null ? `${feedRate} mm/min` : "—";
    const passesNum = Number(layer.passes);
    const passes = Number.isFinite(passesNum) && passesNum > 0 ? Math.round(passesNum) : 1;
    const passesText = `${passes} 遍`;
    const air = layer.air === true;
    const rawCmd = typeof layer.air_command === "string" ? layer.air_command.trim().toUpperCase() : "";
    const airCommand = air && (rawCmd === "M7" || rawCmd === "M8") ? rawCmd : null;
    const airText = formatLayerAirLabel({ air, air_command: airCommand });
    const startLine = Array.isArray(layer.lines) && Number.isFinite(Number(layer.lines[0]))
      ? Math.max(0, Math.floor(Number(layer.lines[0])))
      : null;
    const endLine = Array.isArray(layer.lines) && Number.isFinite(Number(layer.lines[1]))
      ? Math.max(0, Math.floor(Number(layer.lines[1])))
      : null;
    const index = Number.isInteger(layer.index) && layer.index > 0 ? layer.index : idx + 1;
    return {
      index,
      total: valid.length,
      kind,
      label,
      craftLabel,
      powerPercent,
      powerText,
      feedRate,
      feedText,
      passes,
      passesText,
      air,
      airCommand,
      airText,
      isCut: kind === "cut",
      startLine,
      endLine,
      paramsText: `功率 ${powerText} · ${feedText} · ${passesText} · 气泵 ${airText}`,
      summaryText: `${label}（${craftLabel}）：功率 ${powerText} · ${feedText} · ${passesText} · 气泵 ${airText}`,
    };
  });
}

/** 提取用户上传 G-code 含 M7/M8 但固件未报告/无气泵时的 `air_assist_notice` 提示。 */
export function extractUploadedAirAssistNotice(source) {
  if (!source || typeof source !== "object") return "";
  const candidates = [
    source.air_assist_notice,
    source.artifacts?.air_assist_notice,
    source.confirmation_snapshot?.air_assist_notice,
    source.send_result?.air_assist_notice,
    source.draw_lab?.job_summary?.air_assist_notice,
  ];
  for (const item of candidates) {
    if (typeof item === "string" && item.trim()) return item.trim();
  }
  return "";
}

/**
 * 按发送端 `prepare_gcode_lines` 已发行数 `linesSent` 定位当前执行的图层（`lines: [start_line, end_line)` 0-based）。
 * - `linesSent <= 0` 或仍在首层之前（文件头阶段）返回第 1 层；
 * - `linesSent` 落在 `[start_line + 1, end_line]` 时返回该层（第 `start_line` 行已实际发出）；
 * - 全部层体发完进入收尾时返回最后一层。
 */
export function resolveActiveLayerAtPreparedLine(layers, linesSent) {
  const rows = formatLayerSummaryRows(layers);
  if (rows.length === 0) return null;
  const hasRanges = rows.every((row) => row.startLine !== null && row.endLine !== null && row.endLine >= row.startLine);
  if (!hasRanges) return null;
  const sent = Math.max(0, Math.floor(Number(linesSent) || 0));
  const probe = sent > 0 ? sent - 1 : 0;
  let active = rows[rows.length - 1];
  if (probe < rows[0].startLine) {
    active = rows[0];
  } else {
    const matched = rows.find((row) => probe >= row.startLine && probe < row.endLine);
    if (matched) active = matched;
  }
  return {
    ...active,
    progressText: `第 ${active.index} / ${rows.length} 层 · ${active.label}（${active.craftLabel}）· 气泵 ${active.airText}`,
  };
}
