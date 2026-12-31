/**
 * AI 中心二期（融合技术书 r109）纯逻辑模块：不依赖 React，便于单元测试。
 *
 * 1. 「待实机验收」清单：按风险从低到高列出软件已过、待真机核验的核心项，支持本地勾选备忘与
 *    一键生成脱敏验收提示语（绝不含密钥、令牌、真实设备地址、串口号或本机绝对路径）。
 * 2. 「AI 任务记录」：复用 `/api/workflow {action:"recent"}` 与桌面端 `/v1/approvals?status=all`，
 *    按 AI 来源统一整理最近生成的任务与审批记录（纯只读，不含批准或下发动作）。
 */
import { aiOriginLabel, isAiOrigin } from "../job/aiPreviewState.js";
import { kindLabel, sourceLabel, targetText } from "../job/approvalState.js";
import { normalizeWorkflowStatus } from "../../state/statusNormalize.js";
import { stripSecretsAndPaths } from "../../voiceState/aiBench.js";
import { approvalHistoryStatus, approvalListSummary } from "../../voiceState/diagnostics.js";
import { recentTaskLabel } from "../engrave/workbenchParams.js";

export const HARDWARE_ACCEPTANCE_STORAGE_KEY = "moss_ai_hardware_acceptance_v1";

/**
 * 待实机验收清单（对齐 `docs/integration/moss-hardware-acceptance-plan.md` 与 r107–r114 实机待验项）。
 * 仅作本机备忘与生成提示语，绝不直接向设备发送任何指令。
 */
export const HARDWARE_ACCEPTANCE_ITEMS = Object.freeze([
  Object.freeze({
    id: "hw-link-check",
    stage: "阶段 1 · 只读不出光",
    title: "激光机握手与通信速度体检",
    detail: "连接机器确认行程与软限位读回准确，在「设置 → 高级 › 机器体检」测完每秒指令行数并记住机器名。",
  }),
  Object.freeze({
    id: "hw-dryrun-estop",
    stage: "阶段 2 · 空跑不出光",
    title: "真机空跑、走边框与急停制动",
    detail: "开启空跑后，测试走边框和真机空跑，核对软限位拦截与顶栏「急停 0x18」即时停机（硬件急停在手边）。",
  }),
  Object.freeze({
    id: "hw-test-card-read",
    stage: "阶段 3 · 实机出光",
    title: "综合测试卡烧制与拍照读卡",
    detail: "人工确认材料、排风与护目镜后烧制综合测试卡，手机拍照读卡并按当前机器保存实测参数与中间调。",
  }),
  Object.freeze({
    id: "hw-dither-midtone",
    stage: "阶段 3 · 实机出光",
    title: "蛇形抖动与中间调成品效果",
    detail: "选一张灰阶照片实机雕刻，核对蛇形扫描是否减轻斜纹/竖纹以及中间调滑块深浅表现。",
  }),
  Object.freeze({
    id: "hw-voice-laser-chain",
    stage: "阶段 4 · 语音联动",
    title: "小智语音下单、桌面审批与中途急停",
    detail: "通过小智发起雕刻任务，核对桌面预览或严格模式审批卡弹出、正常执行以及语音/按钮中途急停。",
  }),
  Object.freeze({
    id: "hw-draw-ai-cloud",
    stage: "阶段 4 · 云端模型",
    title: "创作画板 AI 生图与一句话改图联调",
    detail: "填入真实 OpenRouter 密钥（按需计费），验证 6 类工艺预设自动落层、阈值重调与选区改图原位替换。",
  }),
]);

const KNOWN_ACCEPTANCE_IDS = new Set(HARDWARE_ACCEPTANCE_ITEMS.map((item) => item.id));

/** 脱敏：复用 `stripSecretsAndPaths`，先拦带盘符路径防正斜杠盘符残留，再补全带前缀密钥、MAC、串口/by-id、其余绝对路径与非回环 IPv4/IPv6。 */
export function sanitizeAcceptanceText(text) {
  const preDriveClean = String(text ?? "").replace(
    /(?<![A-Za-z])[A-Za-z]:(?:\\\\|\\|\/)[^\s"'<>`,;)\]]+/g,
    "<path>",
  );
  return stripSecretsAndPaths(preDriveClean)
    .replace(/\b([A-Za-z0-9_]*(?:api[_-]?key|token|secret|password)\s*[:=]\s*["']?)(?!\[REDACTED\])[^\s"',;&})\]]+/gi, "$1[REDACTED]")
    .replace(/\b(?:sk|rk|pk|or)[_-][A-Za-z0-9_-]{12,}\b/g, "[REDACTED]")
    .replace(/\bAIza[0-9A-Za-z_-]{16,}\b/g, "[REDACTED]")
    .replace(/\b(?:[0-9A-Fa-f]{2}[:-]){5}[0-9A-Fa-f]{2}\b/g, "<device-id>")
    .replace(/\/dev\/serial\/by-(?:id|path)\/[^\s"'<>`,;)\]]+/g, "<serial-port>")
    .replace(/\/dev\/(?:cu|tty)[A-Za-z0-9._-]+/g, "<serial-port>")
    .replace(/\bCOM\d{1,3}\b/gi, "<serial-port>")
    .replace(/(?:\/opt|\/media)\/[^\s"'<>`,;)\]]+/g, "<path>")
    .replace(/\[(?:[0-9A-Fa-f]{0,4}:){2,7}[0-9A-Fa-f]{0,4}\](?::\d{1,5})?/g, (addr) => (
      /^\[::1\](?::\d{1,5})?$/.test(addr) ? addr : "<device-ip>"
    ))
    .replace(/(?<![A-Za-z0-9_:])(?:[0-9A-Fa-f]{1,4}:){3,7}[0-9A-Fa-f]{1,4}(?![A-Za-z0-9_:])/g, "<device-ip>")
    .replace(/(?<![A-Za-z0-9_:])(?:[0-9A-Fa-f]{1,4}:)+:(?:[0-9A-Fa-f]{1,4}(?::[0-9A-Fa-f]{1,4})*)?(?![A-Za-z0-9_:])/g, "<device-ip>")
    .replace(/(?<![A-Za-z0-9_:])::(?:[0-9A-Fa-f]{1,4}:)*[0-9A-Fa-f]{1,4}(?![A-Za-z0-9_:])/g, (addr) => (
      addr === "::1" ? addr : "<device-ip>"
    ))
    .replace(/\b(?:\d{1,3}\.){3}\d{1,3}(?::\d{1,5})?\b/g, (ip) => (
      /^127\.0\.0\.1(?::\d{1,5})?$/.test(ip) ? ip : "<device-ip>"
    ));
}

/** 读取本地保存的待实机验收勾选记录；容忍空值与损坏 JSON，只保留已知条目。 */
export function readHardwareAcceptanceChecks(storage = globalThis.localStorage) {
  try {
    const raw = storage?.getItem?.(HARDWARE_ACCEPTANCE_STORAGE_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object") return {};
    const clean = {};
    for (const key of Object.keys(parsed)) {
      if (KNOWN_ACCEPTANCE_IDS.has(key) && parsed[key] === true) {
        clean[key] = true;
      }
    }
    return clean;
  } catch {
    return {};
  }
}

/** 写入待实机验收勾选记录；存储不可用时静默降级。 */
export function writeHardwareAcceptanceChecks(checks, storage = globalThis.localStorage) {
  const clean = {};
  if (checks && typeof checks === "object") {
    for (const key of Object.keys(checks)) {
      if (KNOWN_ACCEPTANCE_IDS.has(key) && checks[key] === true) {
        clean[key] = true;
      }
    }
  }
  try {
    storage?.setItem?.(HARDWARE_ACCEPTANCE_STORAGE_KEY, JSON.stringify(clean));
  } catch {
    // 隐私模式或存储受限时只在当前内存保持
  }
  return clean;
}

/** 汇总待实机验收进度。 */
export function summarizeHardwareAcceptance(checks = {}) {
  const map = checks && typeof checks === "object" ? checks : {};
  const total = HARDWARE_ACCEPTANCE_ITEMS.length;
  const done = HARDWARE_ACCEPTANCE_ITEMS.filter((item) => map[item.id] === true).length;
  const remaining = total - done;
  return {
    total,
    done,
    remaining,
    allDone: remaining === 0,
    summaryText: remaining === 0
      ? `本轮 ${total} 项均已勾选（改动代码后需重验）`
      : `待实机验收 · 剩余 ${remaining} / ${total} 项`,
  };
}

/**
 * 生成可直接发给 AI 助手的「实机验收引导提示语」。
 * - `scope`: `"pending"`（仅未勾选项，若全勾完自动退回全部）或 `"all"`；
 * - 明确写入安全前提与结果状态要求，且对用户备注和整体输出强制脱敏。
 */
export function buildHardwareAcceptancePrompt(checks = {}, { scope = "pending", note = "" } = {}) {
  const map = checks && typeof checks === "object" ? checks : {};
  const pendingItems = HARDWARE_ACCEPTANCE_ITEMS.filter((item) => map[item.id] !== true);
  const useAll = scope === "all" || pendingItems.length === 0;
  const targetItems = useAll ? HARDWARE_ACCEPTANCE_ITEMS : pendingItems;
  const cleanNote = sanitizeAcceptanceText(String(note || "").trim()).slice(0, 240);

  const lines = [
    "# MOSS 实机验收协助引导",
    "",
    "请严格遵守仓库根目录 `AGENTS.md`、`docs/developer/safety.md` 与 `docs/integration/moss-hardware-acceptance-plan.md` 的顺序与安全边界。",
    "",
    "## 硬性安全前提",
    "- 只读查询、生成与预览可以直接协助；**任何运动、走边框、出光、发送 G-code、急停实测、刷写固件或会产生云端模型费用的调用，每次执行前必须停下来先取得我的当次明确同意，上一次同意不延续。**",
    "- 确认我在设备旁、硬件急停开关伸手可及；涉及出光项必须先提醒确认材料放稳、排风开启与护目镜到位。",
    "- 任一步出现异常（撞机、异响、冒烟、状态显示未知），立即提醒物理急停/断电并记录现象，不重试。",
    "- 不要把真实设备 IP、串口号、令牌、API 密钥或本机绝对路径写进汇报或提交物，统一用 `<device-ip>` / `<serial-port>` / `<token>` / `<path>` 占位。",
    "",
    `## 本次验收范围（${useAll ? `全部 ${targetItems.length} 项` : `未勾选的 ${targetItems.length} 项`}）`,
    ...targetItems.map((item, idx) => `${idx + 1}. [${item.stage}] **${item.title}**：${item.detail}`),
  ];

  if (cleanNote) {
    lines.push("", `## 现场补充说明`, `- ${cleanNote}`);
  }

  lines.push(
    "",
    "## 执行与汇报方式",
    "- 按从低风险到高风险的顺序逐项推进，每次只带我做当前这一项：先说清楚前提、操作和预期现象，等我确认并反馈结果后再进下一项。",
    "- 缺硬件或我选择跳过的项标为 `unverified` 并写原因，绝不用模拟器结果顶替实机通过；实测通过标 `PASS`，异常标 `FAIL` 并记录版本、设备型号、现象与错误码原文。",
  );

  return sanitizeAcceptanceText(lines.join("\n"));
}

/** AI 任务记录 · 来源筛选项（覆盖 workflow `origin` 与审批 `source`）。 */
export const AI_RECORD_SOURCES = Object.freeze([
  Object.freeze({ id: "all", label: "全部来源" }),
  Object.freeze({ id: "voice", label: "MOSS 语音" }),
  Object.freeze({ id: "mcp_bridge", label: "小智（MCP）" }),
  Object.freeze({ id: "gateway", label: "小智网关" }),
  Object.freeze({ id: "lan", label: "局域网配对" }),
]);

export const AI_RECORD_TABS = Object.freeze([
  Object.freeze({ id: "all", label: "全部" }),
  Object.freeze({ id: "workflows", label: "AI 任务" }),
  Object.freeze({ id: "approvals", label: "审批记录" }),
]);

const WORKFLOW_STATUS_VIEW = {
  collecting: { label: "整理中", tone: "off" },
  preview_ready: { label: "待确认预览", tone: "warn" },
  preparing: { label: "准备中", tone: "info" },
  pending: { label: "等待中", tone: "off" },
  sending: { label: "加工中", tone: "info" },
  running: { label: "加工中", tone: "info" },
  completed: { label: "已完成", tone: "ok" },
  failed: { label: "失败", tone: "bad" },
  cancelled: { label: "已取消", tone: "warn" },
  feedback_recorded: { label: "已记反馈", tone: "ok" },
};

/** 归一化 AI workflow 的展示状态：与后端 `is_workflow_result_unknown` 对齐，避免将结果未知误标成普通失败。 */
export function workflowRecordStatus(record) {
  const rawStatus = String(record?.status || "").trim().toLowerCase();
  const sendPhase = String(record?.send_result?.phase || "").trim().toLowerCase();
  if (
    (rawStatus === "failed" && sendPhase === "result_unknown")
    || sendPhase === "result_unknown"
    || rawStatus === "unknown"
  ) {
    return { key: "unknown", label: "状态未知", tone: "warn" };
  }
  const normalized = normalizeWorkflowStatus(rawStatus);
  const hit = WORKFLOW_STATUS_VIEW[normalized];
  if (hit) return { key: normalized, ...hit };
  return { key: normalized || "unknown", label: rawStatus || "未知", tone: "off" };
}

/** 紧凑时间格式化（秒级时间戳 → `HH:MM` 或 `M/D HH:MM`）。 */
export function formatAiRecordTime(epochSeconds, nowMs = Date.now()) {
  const sec = Number(epochSeconds);
  if (!Number.isFinite(sec) || sec <= 0) return "—";
  const date = new Date(sec * 1000);
  const pad = (n) => String(n).padStart(2, "0");
  const sameDay = new Date(nowMs).toDateString() === date.toDateString();
  return sameDay
    ? `${pad(date.getHours())}:${pad(date.getMinutes())}`
    : `${date.getMonth() + 1}/${date.getDate()} ${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

/** 从 `/api/workflow {action:"recent"}` 提取 AI 来源任务（只读展示，绝不输出本机路径或真实 IP）。 */
export function normalizeAiWorkflowRecords(workflows) {
  if (!Array.isArray(workflows)) return [];
  const rows = [];
  for (const wf of workflows) {
    if (!wf || typeof wf !== "object" || typeof wf.workflow_id !== "string" || !wf.workflow_id) continue;
    if (!isAiOrigin(wf.origin)) continue;
    const status = workflowRecordStatus(wf);
    const ts = Number(wf.updated_at ?? wf.created_at) || 0;
    const label = recentTaskLabel(wf);
    const input = wf.input && typeof wf.input === "object" ? wf.input : {};
    const material = String(input.material || wf.material || wf.confirmation_snapshot?.material || "").trim();
    const thickness = Number(input.thickness_mm ?? wf.thickness_mm);
    const materialText = material
      ? `${material}${Number.isFinite(thickness) && thickness > 0 ? ` ${thickness}mm` : ""}`
      : "";
    const detailNote = typeof wf.send_result?.message === "string" && wf.send_result.message.trim()
      ? sanitizeAcceptanceText(wf.send_result.message.trim())
      : typeof wf.error === "string" && wf.error.trim()
        ? sanitizeAcceptanceText(wf.error.trim())
        : "";
    rows.push({
      id: `wf:${wf.workflow_id}`,
      rawId: wf.workflow_id,
      recordType: "workflow",
      typeLabel: "AI 任务",
      source: wf.origin,
      sourceLabel: aiOriginLabel(wf.origin),
      title: sanitizeAcceptanceText(label || wf.workflow_id),
      materialText,
      status,
      timestamp: ts,
      targetLabel: "",
      detailNote,
    });
  }
  return rows.sort((a, b) => b.timestamp - a.timestamp);
}

/** 从桌面端 `GET /v1/approvals?status=all` 提取只读审批记录（复用既有状态与原因格式化）。 */
export function normalizeAiApprovalRecords(approvals) {
  if (!Array.isArray(approvals)) return [];
  const rows = [];
  for (const item of approvals) {
    if (!item || typeof item !== "object" || typeof item.approval_id !== "string" || !item.approval_id) continue;
    const statusInfo = approvalHistoryStatus(item);
    const code = String(item.outcome?.error_code || "").trim();
    const message = String(item.outcome?.message || "").trim();
    const reason = !item.outcome || item.outcome.success ? ""
      : message && message !== code ? message
      : code === "user_rejected" ? "用户已拒绝"
      : code === "controller_busy" ? "控制器正忙"
      : code === "result_unknown" ? "执行结果未知，请先核实"
      : code ? "请展开详情查看错误码" : "";
    const ts = Number(item.updated_at ?? item.decided_at ?? item.created_at) || 0;
    const src = typeof item.source === "string" && item.source ? item.source : "unknown";
    const summaryText = typeof item.summary === "string" && item.summary.trim()
      ? sanitizeAcceptanceText(item.summary.trim())
      : kindLabel(item.kind);
    rows.push({
      id: `apr:${item.approval_id}`,
      rawId: item.approval_id,
      recordType: "approval",
      typeLabel: `审批 · ${kindLabel(item.kind)}`,
      source: src,
      sourceLabel: sourceLabel(src, item.session_id || ""),
      title: item.kind !== "home_control" ? summaryText
        : summaryText.includes("/api/services/") ? kindLabel(item.kind)
        : summaryText.replace(/（[a-z_]+\.[a-z0-9_]+）$/i, "").trim() || kindLabel(item.kind),
      fullSummary: summaryText,
      errorCode: sanitizeAcceptanceText(code),
      materialText: "",
      status: { key: String(item.status || "unknown"), label: statusInfo.text, tone: statusInfo.tone },
      timestamp: ts,
      targetLabel: item.target?.label || item.target?.mode ? targetText(item.target) : "",
      targetRecord: typeof item.target_record === "string" ? item.target_record : "",
      detailNote: reason ? sanitizeAcceptanceText(reason) : "",
    });
  }
  return rows.sort((a, b) => b.timestamp - a.timestamp);
}

/** 合并并按视图标签与 AI 来源筛选最近任务和审批记录。 */
export function buildAiRecordsView({
  workflows = [],
  approvals = [],
  approvalsLimit = 0,
  approvalsError = "",
  approvalsAvailable = true,
  tab = "all",
  source = "all",
} = {}) {
  const wfRows = normalizeAiWorkflowRecords(workflows);
  const aprRows = approvalsAvailable ? normalizeAiApprovalRecords(approvals) : [];
  const pool = tab === "workflows"
    ? wfRows
    : tab === "approvals"
      ? aprRows
      : [...wfRows, ...aprRows].sort((a, b) => b.timestamp - a.timestamp);
  const items = source && source !== "all"
    ? pool.filter((item) => item.source === source)
    : pool;
  const pendingApprovals = aprRows.filter((item) => item.status.key === "pending").length;
  const approvalNote = !approvalsAvailable
    ? "审批记录仅在电脑端桌面窗口可见"
    : approvalListSummary(aprRows.length, approvalsLimit, approvalsError);
  return {
    items,
    counts: {
      workflows: wfRows.length,
      approvals: aprRows.length,
      all: wfRows.length + aprRows.length,
      pendingApprovals,
      filtered: items.length,
    },
    approvalNote,
  };
}
