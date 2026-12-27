/**
 * LB5 / LD 语音中心「AI 联调与测试 › 激光雕刻机测试」状态格式化、空跑确认文案与精简提示词纯函数（不依赖 React，便于单测）。
 * 严禁在输出中包含任何令牌、密钥、设备地址（IP / 串口号）或本机绝对路径。
 */

export const LASER_BENCH_PROMPT_MAX_LENGTH = 1500;
export const DRY_RUN_DEFAULT_MAX_FEED = 2000;
export const DRY_RUN_MIN_FEED = 300;
export const DRY_RUN_MAX_FEED = 5000;

export const DRY_RUN_CONFIRM_MESSAGE =
  "开启真机空跑模式后：不出光，所有移动限速，气泵照常开关（便于检查接线），急停照常可用，60 分钟后自动关闭。可随时手动关闭。确定开启吗？";

/**
 * 折算 200% 最大进给倍率后的实际下发 G-code `F` 上限（mm/min），与后端 `DryRunPolicy::effective_max_feed_mm_min` 一致。
 */
export function effectiveDryRunFeed(dryRunOrFeed) {
  if (dryRunOrFeed && typeof dryRunOrFeed === "object") {
    const explicit = Number(dryRunOrFeed.effective_max_feed_mm_min);
    if (Number.isFinite(explicit) && explicit > 0) return Math.round(explicit);
    const maxFeed = Number(dryRunOrFeed.max_feed_mm_min) || DRY_RUN_DEFAULT_MAX_FEED;
    return Math.max(1, Math.floor(maxFeed / 2));
  }
  const maxFeed = Number(dryRunOrFeed) || DRY_RUN_DEFAULT_MAX_FEED;
  return Math.max(1, Math.floor(maxFeed / 2));
}

/** 格式化空跑限速说明（同时给出实际下发 F 值与 200% 倍率上限）。 */
export function formatDryRunFeedSummary(dryRunOrFeed) {
  const maxFeed =
    dryRunOrFeed && typeof dryRunOrFeed === "object"
      ? Number(dryRunOrFeed.max_feed_mm_min) || DRY_RUN_DEFAULT_MAX_FEED
      : Number(dryRunOrFeed) || DRY_RUN_DEFAULT_MAX_FEED;
  const effFeed = effectiveDryRunFeed(dryRunOrFeed);
  return `实际下发 F${effFeed}（200% 倍率下不超过 ${maxFeed} mm/min）`;
}

/**
 * 各页面开刻 / 审批确认框顶部共用的空跑提示；关闭时返回空串（C1-3）。
 */
export function formatDryRunConfirmNotice(dryRun) {
  if (!dryRun?.enabled) return "";
  return `空跑模式：本次强制 S0 不出光（${formatDryRunFeedSummary(dryRun)}）`;
}

/**
 * 远端限速同步纯判定：输入框处于聚焦态时只跳过写回而不推进 `lastSyncedFeed`，
 * 避免失焦后下一次刷新因“已同步过”把远端新值吞掉（C1-3）。
 */
export function resolveDryRunFeedSync({ serverFeed, lastSyncedFeed, isFocused = false } = {}) {
  const normalized = Number(serverFeed) || DRY_RUN_DEFAULT_MAX_FEED;
  const prev = Number(lastSyncedFeed) || DRY_RUN_DEFAULT_MAX_FEED;
  if (normalized === prev) {
    return { shouldUpdateInput: false, nextFeedInput: null, nextLastSyncedFeed: prev };
  }
  if (isFocused) {
    return { shouldUpdateInput: false, nextFeedInput: null, nextLastSyncedFeed: prev };
  }
  return {
    shouldUpdateInput: true,
    nextFeedInput: String(normalized),
    nextLastSyncedFeed: normalized,
  };
}

/** 格式化空跑剩余时长（秒 → 中文短语）。 */
export function formatDryRunRemaining(remainingSeconds) {
  const secs = Math.max(0, Math.floor(Number(remainingSeconds) || 0));
  if (secs <= 0) return "已到期";
  if (secs < 60) return "不足 1 分钟";
  return `${Math.ceil(secs / 60)} 分钟`;
}

/** 生成卡片顶部的单行状态，例如“已连接 · 空跑关闭”或“已连接 · 空跑开启（实际下发 F900，200% 倍率下不超过 1800 mm/min · 剩余 58 分钟）”。 */
export function formatLaserBenchStatusLine({ connected = false, dryRun = null } = {}) {
  // 未连接只在 AI 中心顶部「当前雕刻机」那一处说，这里不重复
  const connText = connected ? "已连接 · " : "";
  if (dryRun?.enabled) {
    const feed = Number(dryRun.max_feed_mm_min) || DRY_RUN_DEFAULT_MAX_FEED;
    const effFeed = effectiveDryRunFeed(dryRun);
    return `${connText}空跑开启（实际下发 F${effFeed}，200% 倍率下不超过 ${feed} mm/min · 剩余 ${formatDryRunRemaining(dryRun.remaining_seconds)}）`;
  }
  return `${connText}空跑关闭`;
}

/** 顶栏醒目空跑标记文案；关闭时返回空串。 */
export function formatDryRunBannerText(dryRun) {
  if (!dryRun?.enabled) return "";
  const effFeed = effectiveDryRunFeed(dryRun);
  // 顶栏只放实际下发的最快速度；设定值与 200% 倍率说明在 AI 中心的空跑开关处
  return `空跑模式（不出光 · 最快 ${effFeed} mm/min · 剩余 ${formatDryRunRemaining(dryRun.remaining_seconds)}）`;
}

function stripSecretsPathsAndAddrs(text) {
  return String(text ?? "")
    .replace(/\b(Bearer|Basic)\s+[A-Za-z0-9._~+/=-]{6,}/gi, "$1 [REDACTED]")
    .replace(/\b(?:sk|rk|pk)-[A-Za-z0-9_-]{16,}\b/g, "[REDACTED]")
    .replace(/(?:\/Users|\/home|\/var\/folders|\/private\/var|\/tmp)\/[^\s"'<>`,;)\]]+/g, "<path>")
    .replace(/\b[A-Za-z]:\\(?:Users|Documents and Settings|ProgramData|Temp|Windows)[^\s"'<>`,;)\]]*/gi, "<path>")
    .replace(/\/dev\/(?:cu|tty)\.[A-Za-z0-9._-]+/g, "<serial-port>")
    .replace(/\/dev\/tty(?:USB|ACM|S)\d+/g, "<serial-port>")
    .replace(/\bCOM\d{1,3}\b/gi, "<serial-port>")
    .replace(/\b(?:\d{1,3}\.){3}\d{1,3}\b/g, (ip) => (ip === "127.0.0.1" ? ip : "<device-ip>"));
}

/**
 * 生成可直接粘贴给 AI 代理的激光自主测试精简提示词。
 * 不重复项目规范，不包含令牌、绝对路径或设备地址。
 */
export function buildLaserBenchPrompt(options = {}) {
  const profile = options?.profile === "grbl" ? "grbl" : "fluidnc";
  const profileArg = profile === "grbl" ? " --profile grbl" : "";

  const prompt = [
    "# 激光雕刻机 AI 自主测试",
    "",
    "遵守 `AGENTS.md` 与 `docs/developer/safety.md`。",
    "",
    "## 前提",
    "- 代码同步：先 `git pull`，再跑 `node scripts/verify.mjs --finish`（快更后请用户重启 MOSS）；遇冲突或验证失败即停，汇报失败项和最后 30 行输出。",
    "- 跑 L0 前及每次改完后端代码后，先执行 `cargo build -p moss-host --release`（L0 直接复用已有 `moss-host` 二进制，不会自动重编，否则测的是旧程序）。",
    "- 权限与开关前提未满足时暂停并告知用户，不自行改连接或绕过开关。",
    "",
    "## 命令与用途",
    `- L0 模拟机全自动（隔离运行目录 + 回环模拟器，零硬件风险）：\`node scripts/laser-bench/laser-sim-bench.mjs${profileArg}\``,
    "- L1 真机只读核对（白名单仅握手与状态查询，前提：用户已在 App 连接机器）：`node scripts/laser-bench/laser-readonly-check.mjs`",
    "- L2 真机空跑（后端强制不出光、限速；前提：用户已在 App 连接机器并在「AI 中心 › AI 测试与验收 › 激光雕刻机测试」打开空跑开关；出光永远由用户手动）：`node scripts/laser-bench/laser-dryrun-bench.mjs`",
    "- 归档位置：`<runtime>/laser-bench/{sim,readonly,dryrun}-<run-id>/`，字段见 `scripts/laser-bench/README.md`。",
    "",
    "## 流程",
    "如果你支持子代理，按以下角色分工；不支持就由你自己按同样的阶段顺序执行。",
    "1. 诊断（只测不改）：按前提依次运行 L0 / L1 / L2，输出按严重程度排序的问题清单（安全类最高），附证据与怀疑的代码位置。",
    "2. 对症修复：一次只处理一个问题，交给修复子代理，只给该问题证据与相关文件，做最小改动并补测试。",
    "3. 独立复测：由未参与修复的一方重跑对应测试与单测；改动涉及 MOSS 本体时，L0 先重编 `cargo build -p moss-host --release`，L1 / L2 先跑 `node scripts/verify.mjs --finish` 快更并请用户重启 MOSS，等用户确认且核对空跑开关已重新打开（重启后默认关闭）再复测；纯脚本或测试改动免快更重启。确认问题消除且无回归再保留，否则撤回。",
    "4. 提交前审查：由未参与修复的审查子代理只看 diff，确认无误后再本地提交。",
    "",
    "最多 3 轮。",
    "",
    "## 汇报",
    "- 开头先给出 L0 / L1 / L2 各自是否执行（未执行注明原因，如未连接机器、未开空跑开关），以及「问题总数」与「不变量违反（安全类）数量」。",
    "- 随后列出通过率、问题清单与证据、每轮修复与复测结论，以及仍需用户决定的项。",
    "",
    "## 收尾",
    "- 提醒用户到「AI 中心 › AI 测试与验收 › 激光雕刻机测试」关闭空跑开关（虽然 60 分钟后会自动关闭）。",
  ].join("\n");

  return stripSecretsPathsAndAddrs(prompt);
}
