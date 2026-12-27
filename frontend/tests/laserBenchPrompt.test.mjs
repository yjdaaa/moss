import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { getViteSsrServer } from "./_viteSsr.mjs";

import {
  DRY_RUN_CONFIRM_MESSAGE,
  DRY_RUN_DEFAULT_MAX_FEED,
  DRY_RUN_MAX_FEED,
  DRY_RUN_MIN_FEED,
  LASER_BENCH_PROMPT_MAX_LENGTH,
  buildLaserBenchPrompt,
  formatDryRunBannerText,
  formatDryRunRemaining,
  formatLaserBenchStatusLine,
} from "../src/shared/device/laserBenchPrompt.js";

const TEST_DIR = path.dirname(fileURLToPath(import.meta.url));
const FRONTEND_ROOT = path.resolve(TEST_DIR, "..");

test("LB5/LD: buildLaserBenchPrompt 内容精简、指向 AI 中心开关位置、完整覆盖 L0/L1/L2 且零敏感泄露", () => {
  const prompt = buildLaserBenchPrompt();
  assert.ok(
    prompt.length > 200 && prompt.length <= LASER_BENCH_PROMPT_MAX_LENGTH,
    `提示词长度须在 (200, ${LASER_BENCH_PROMPT_MAX_LENGTH}] 内，当前 ${prompt.length}`,
  );
  // 开头引用项目规范，不重复堆砌内部实现细节
  assert.match(prompt, /遵守 `AGENTS\.md` 与 `docs\/developer\/safety\.md`/);
  assert.doesNotMatch(prompt, /launch_send_job_for|FakeGrbl|sim_guard\.rs/);

  // 代码同步前提、L0 构建前提与三条命令/路径
  assert.match(prompt, /git pull/);
  assert.match(prompt, /node scripts\/verify\.mjs --finish/);
  assert.match(prompt, /最后 30 行/);
  assert.match(prompt, /cargo build -p moss-host --release/);
  assert.match(prompt, /node scripts\/laser-bench\/laser-sim-bench\.mjs/);
  assert.match(prompt, /node scripts\/laser-bench\/laser-readonly-check\.mjs/);
  assert.match(prompt, /node scripts\/laser-bench\/laser-dryrun-bench\.mjs/);
  assert.match(prompt, /AI 中心 › AI 测试与验收 › 激光雕刻机测试/);
  assert.match(prompt, /打开空跑开关/);
  assert.doesNotMatch(prompt, /偏好设置/);
  assert.match(prompt, /出光永远由用户手动/);
  assert.match(prompt, /<runtime>\/laser-bench\/\{sim,readonly,dryrun\}-<run-id>\//);
  assert.match(prompt, /scripts\/laser-bench\/README\.md/);

  // 汇报开头：L0/L1/L2 执行情况 + 问题数 + 安全类问题数
  assert.match(prompt, /L0 \/ L1 \/ L2 各自是否执行/);
  assert.match(prompt, /问题总数/);
  assert.match(prompt, /不变量违反（安全类）数量/);

  // 子代理 4 角色分工、复测前快更重启复查空跑开关、最多 3 轮与收尾关开关
  assert.match(prompt, /如果你支持子代理，按以下角色分工；不支持就由你自己按同样的阶段顺序执行/);
  assert.match(prompt, /1\. 诊断（只测不改）/);
  assert.match(prompt, /2\. 对症修复/);
  assert.match(prompt, /3\. 独立复测[\s\S]*verify\.mjs --finish[\s\S]*重启 MOSS[\s\S]*空跑开关[\s\S]*纯脚本或测试改动免快更重启/);
  assert.match(prompt, /4\. 提交前审查/);
  assert.match(prompt, /最多 3 轮/);
  assert.match(prompt, /## 收尾[\s\S]*AI 中心 › AI 测试与验收 › 激光雕刻机测试[\s\S]*关闭空跑开关/);

  // 绝不含令牌、绝对路径或真实设备地址
  assert.doesNotMatch(prompt, /\bBearer\s+[A-Za-z0-9._~+/=-]{6,}/i);
  assert.doesNotMatch(prompt, /\bsk-[A-Za-z0-9_-]{16,}\b/);
  assert.doesNotMatch(prompt, /\/Users\/|\/home\/|[A-Z]:\\Users\\/i);
  assert.doesNotMatch(prompt, /\/dev\/(?:cu|tty)\.|COM\d+/i);
  assert.doesNotMatch(prompt, /\b(?:10|172|192)\.\d{1,3}\.\d{1,3}\.\d{1,3}\b/);

  const grblPrompt = buildLaserBenchPrompt({ profile: "grbl" });
  assert.match(grblPrompt, /laser-sim-bench\.mjs --profile grbl/);
  assert.ok(grblPrompt.length <= LASER_BENCH_PROMPT_MAX_LENGTH);
});

test("LB5: 空跑状态行、顶栏标记文案与开启前确认提示符合约定", () => {
  assert.equal(DRY_RUN_DEFAULT_MAX_FEED, 2000);
  assert.equal(DRY_RUN_MIN_FEED, 300);
  assert.equal(DRY_RUN_MAX_FEED, 5000);
  assert.match(DRY_RUN_CONFIRM_MESSAGE, /不出光/);
  assert.match(DRY_RUN_CONFIRM_MESSAGE, /限速/);
  assert.match(DRY_RUN_CONFIRM_MESSAGE, /急停照常可用/);
  assert.match(DRY_RUN_CONFIRM_MESSAGE, /60 分钟后自动关闭/);

  assert.equal(formatDryRunRemaining(3540), "59 分钟");
  assert.equal(formatDryRunRemaining(25), "不足 1 分钟");
  assert.equal(formatLaserBenchStatusLine({ connected: true, dryRun: { enabled: false } }), "已连接 · 空跑关闭");
  assert.equal(formatLaserBenchStatusLine({ connected: false, dryRun: { enabled: false } }), "空跑关闭", "未连接只在 AI 中心顶部说一次");
  assert.equal(
    formatLaserBenchStatusLine({
      connected: true,
      dryRun: { enabled: true, max_feed_mm_min: 1800, remaining_seconds: 3480 },
    }),
    "已连接 · 空跑开启（实际下发 F900，200% 倍率下不超过 1800 mm/min · 剩余 58 分钟）",
  );
  assert.equal(formatDryRunBannerText({ enabled: false }), "");
  assert.equal(
    formatDryRunBannerText({ enabled: true, max_feed_mm_min: 1800, remaining_seconds: 3480 }),
    "空跑模式（不出光 · 最快 900 mm/min · 剩余 58 分钟）",
  );
});

test("LD: 激光测试卡片挪入语音中心 AI 联调与测试分组（全链路可见、只读隐藏开关）、偏好设置不再出现且顶栏保留空跑标记", async () => {
  const server = await getViteSsrServer();
  const { LaserBenchSection } = await server.ssrLoadModule("/src/features/voice/LaserBenchSection.jsx");
    const { AiBenchAssistantCard } = await server.ssrLoadModule("/src/features/voice/builtin/AiBenchAssistantCard.jsx");
    const { SettingsHome } = await server.ssrLoadModule("/src/features/settings/SettingsHome.jsx");
    const { ShellTopBar } = await server.ssrLoadModule("/src/app/ShellChrome.jsx");

    // 1) embedded 模式关闭态渲染：只含 3 样核心元素（状态行、空跑开关与限速、复制按钮），不含 L0/L1/L2 分级与多余按钮
    const offHtml = renderToStaticMarkup(
      React.createElement(LaserBenchSection, {
        embedded: true,
        canEdit: true,
        connectionStatus: { connected: true },
        initialDryRun: { enabled: false, max_feed_mm_min: 2000, remaining_seconds: 0 },
      }),
    );
    assert.match(offHtml, /id="voice-laser-bench-box"/);
    assert.match(offHtml, /空跑/);
    assert.match(offHtml, /复制测试说明/);
    assert.match(offHtml, /id="voice-laser-bench-status"[^>]*>已连接 · 空跑关闭</);
    assert.match(offHtml, /id="voice-laser-dry-run-toggle"/);
    assert.match(offHtml, /允许 AI 真机空跑测试/);
    assert.match(offHtml, /id="voice-laser-dry-run-feed"/);
    assert.match(offHtml, /空跑限速/);
    assert.match(offHtml, /约 33 mm\/s/);
    assert.match(offHtml, /id="voice-laser-bench-copy-btn"/);
    assert.match(offHtml, /复制提示词/);
    assert.doesNotMatch(offHtml, /settings-laser-bench-levels|L0 模拟机全自动|L1 真机只读核对|L2 真机空跑|查看记录/);
    const actionButtons = (offHtml.match(/<button\b[^>]*>/g) || []).filter((tag) => !tag.includes('role="switch"'));
    assert.equal(actionButtons.length, 1, `卡片内只应有一个操作按钮，实际 ${actionButtons.length} 个`);

    // 2) 开启态渲染：显示剩余时间
    const onHtml = renderToStaticMarkup(
      React.createElement(LaserBenchSection, {
        embedded: true,
        canEdit: true,
        connectionStatus: { connected: true },
        initialDryRun: { enabled: true, max_feed_mm_min: 1500, remaining_seconds: 2400 },
      }),
    );
    assert.match(onHtml, /id="voice-laser-dry-run-remaining"[\s\S]*?剩余 40 分钟/);
    assert.match(onHtml, /已连接 · 空跑开启（实际下发 F750，200% 倍率下不超过 1500 mm\/min · 剩余 40 分钟）/);

    // 2b) 未连接激光机：关闭态禁用空跑开关、呈现 is-disabled 灰态连接按钮只在 AI 中心顶部留一个（r136）；已开启态即使中途断连仍允许随时关闭
    const disconnectedOffHtml = renderToStaticMarkup(
      React.createElement(LaserBenchSection, {
        embedded: true,
        canEdit: true,
        connectionStatus: { connected: false },
        initialDryRun: { enabled: false, max_feed_mm_min: 2000, remaining_seconds: 0 },
        onOpenConnection: () => {},
      }),
    );
    assert.match(disconnectedOffHtml, /class="m-advanced-switch-wrap is-locked"/);
    assert.match(disconnectedOffHtml, /id="voice-laser-dry-run-toggle"[^>]*disabled=""/);
    assert.doesNotMatch(disconnectedOffHtml, />连接设备<|未连接 ·/);
    assert.match(disconnectedOffHtml, /id="voice-laser-bench-hint"[^>]*>请先连接激光雕刻机后再开启真机空跑/);

    const disconnectedOnHtml = renderToStaticMarkup(
      React.createElement(LaserBenchSection, {
        embedded: true,
        canEdit: true,
        connectionStatus: { connected: false },
        initialDryRun: { enabled: true, max_feed_mm_min: 2000, remaining_seconds: 1200 },
      }),
    );
    assert.doesNotMatch(disconnectedOnHtml, /id="voice-laser-dry-run-toggle"[^>]*disabled=""/);
    assert.match(disconnectedOnHtml, /id="voice-laser-bench-hint"[^>]*>当前未连接激光机，可随时关闭空跑/);

    // 3) 只读客户端（canEdit=false）：仍显示状态行与复制提示词按钮，隐藏空跑开关与限速输入框
    const readonlyHtml = renderToStaticMarkup(
      React.createElement(LaserBenchSection, {
        embedded: true,
        canEdit: false,
        connectionStatus: { connected: true },
        initialDryRun: { enabled: false, max_feed_mm_min: 2000, remaining_seconds: 0 },
      }),
    );
    assert.match(readonlyHtml, /id="voice-laser-bench-status"[^>]*>(?:<span>)?已连接 · 空跑关闭</);
    assert.match(readonlyHtml, /id="voice-laser-bench-copy-btn"/);
    assert.doesNotMatch(readonlyHtml, /id="voice-laser-dry-run-toggle"/);
    assert.doesNotMatch(readonlyHtml, /id="voice-laser-dry-run-feed"/);

    // 4) 开关开启必须经 showConfirm 二次确认
    const sectionSrc = readFileSync(path.join(FRONTEND_ROOT, "src/features/voice/LaserBenchSection.jsx"), "utf8");
    assert.match(sectionSrc, /showConfirm\s*\(\s*DRY_RUN_CONFIRM_MESSAGE/);

    // 5) 偏好设置不再渲染激光测试卡片或空跑开关，完整过程记录保持不变
    const settingsHtml = renderToStaticMarkup(
      React.createElement(SettingsHome, { section: "advanced" }),
    );
    assert.match(settingsHtml, /id="settings-process-trace-section"/, "完整过程记录保持不变");
    assert.doesNotMatch(
      settingsHtml,
      /settings-laser-bench-section|voice-laser-bench-box|dry-run-toggle|允许 AI 真机空跑测试/,
      "偏好设置中不再出现激光测试卡片与空跑开关",
    );

    // 6) 语音中心 AI 联调与测试分组（#voice-group-ai-bench-hub）：
    //    - builtin 模式：语音部分在前，激光雕刻机测试子块在后；
    //    - official（非 builtin）模式：只渲染激光雕刻机测试子块，摘要相应调整，不依赖 builtin.status。
    const builtinHubHtml = renderToStaticMarkup(
      React.createElement(AiBenchAssistantCard, {
        mode: "builtin",
        builtin: {
          status: {
            debug_inject: { enabled: false, active: false },
            sessions: [],
            bench_recordings: { corpus_count: 13, total_recordings: 0, speaker_count: 0, complete_speaker_count: 0 },
          },
        },
        connectionStatus: { connected: true },
        dryRunStatus: { enabled: false, max_feed_mm_min: 2000, remaining_seconds: 0 },
      }),
    );
    assert.match(builtinHubHtml, /id="voice-group-ai-bench-hub"/);
    assert.match(builtinHubHtml, /id="voice-debug-inject-switch"/);
    const voiceFoldIdx = builtinHubHtml.indexOf('id="voice-bench-recordings-fold"');
    const laserBoxIdx = builtinHubHtml.indexOf('id="voice-laser-bench-box"');
    assert.ok(voiceFoldIdx > 0 && laserBoxIdx > voiceFoldIdx, "builtin 下语音部分须在前、激光雕刻机测试子块须在后");

    const officialHubHtml = renderToStaticMarkup(
      React.createElement(AiBenchAssistantCard, {
        mode: "official",
        builtin: { status: null },
        connectionStatus: { connected: false },
        dryRunStatus: { enabled: false, max_feed_mm_min: 2000, remaining_seconds: 0 },
      }),
    );
    assert.match(officialHubHtml, /id="voice-group-ai-bench-hub"/);
    assert.match(officialHubHtml, /激光雕刻机测试 · 空跑关闭/, "非 builtin 模式摘要须调整为激光状态");
    assert.match(officialHubHtml, /id="voice-laser-bench-box"/);
    assert.doesNotMatch(
      officialHubHtml,
      /voice-ai-bench-checklist|voice-ai-bench-prompt-actions|voice-bench-recordings-fold|voice-debug-inject-switch/,
      "非桌面或状态未就绪时官方模式下不渲染语音联调子块",
    );

    // n259：桌面端官方小智模式下同样渲染调试开关、已用次数与“模型测试可用，真小智测试要先启动语音”，不增加新按钮/新开关，不渲染小智联调提示词与录音台
    const officialDesktopDebugHtml = renderToStaticMarkup(
      React.createElement(AiBenchAssistantCard, {
        mode: "official",
        builtin: {
          status: {
            running: false,
            debug_inject: {
              enabled: true,
              active: true,
              port: 18009,
              token_file_rel: "debug/voice-debug.token",
              quota: { unit: "upstream_requests", limit: 100, reserved: 14, remaining: 86 },
            },
          },
        },
        connectionStatus: { connected: false },
        dryRunStatus: { enabled: false, max_feed_mm_min: 2000, remaining_seconds: 0 },
      }),
    );
    assert.match(officialDesktopDebugHtml, /id="voice-debug-inject-switch"/);
    assert.match(officialDesktopDebugHtml, /id="voice-debug-inject-quota"[^>]*>已用 14\/100</);
    assert.match(officialDesktopDebugHtml, /模型测试可用，真小智测试要先启动语音/);
    assert.doesNotMatch(
      officialDesktopDebugHtml,
      /voice-ai-bench-checklist|voice-ai-bench-prompt-actions|voice-bench-recordings-fold/,
    );

    // builtin 模式下内置语音状态尚未返回或拉取失败时，显式给出加载/报错与重试入口而非静默退化（2026-12-15）
    const builtinLoadingHtml = renderToStaticMarkup(
      React.createElement(AiBenchAssistantCard, {
        mode: "builtin",
        builtin: { status: null, refresh: () => {} },
        connectionStatus: { connected: false },
        dryRunStatus: { enabled: false, max_feed_mm_min: 2000, remaining_seconds: 0 },
      }),
    );
    assert.match(builtinLoadingHtml, /id="voice-ai-bench-voice-loading"/);
    assert.match(builtinLoadingHtml, /小智语音联调（正在读取状态…）/);

    const builtinErrorHtml = renderToStaticMarkup(
      React.createElement(AiBenchAssistantCard, {
        mode: "builtin",
        builtin: { status: { error: "IPC 通道暂时不可用" }, refresh: () => {} },
        connectionStatus: { connected: false },
        dryRunStatus: { enabled: false, max_feed_mm_min: 2000, remaining_seconds: 0 },
      }),
    );
    assert.match(builtinErrorHtml, /id="voice-ai-bench-voice-error"[\s\S]*?IPC 通道暂时不可用/);
    assert.match(builtinErrorHtml, /id="voice-ai-bench-retry"/);
    assert.match(builtinErrorHtml, /小智语音联调状态读取失败/);

    // embedded：只输出内容，不带内层分组框与标题；摘要与警告色由外层组头用同一纯函数显示
    const embeddedHtml = renderToStaticMarkup(
      React.createElement(AiBenchAssistantCard, {
        embedded: true,
        mode: "official",
        connectionStatus: { connected: true },
        dryRunStatus: { enabled: true, max_feed_mm_min: 2000, remaining_seconds: 600 },
      }),
    );
    assert.match(embeddedHtml, /^<div class="m-advanced-stack" id="voice-ai-bench-card">/);
    assert.match(embeddedHtml, /id="voice-laser-bench-box"/);
    assert.doesNotMatch(embeddedHtml, /id="voice-group-ai-bench-hub"|AI 联调与测试/);
    const { aiBenchSummaryView } = await server.ssrLoadModule("/src/shared/voice/voiceState.js");
    assert.deepEqual(
      aiBenchSummaryView({ mode: "official", connectionStatus: { connected: false }, dryRunStatus: { enabled: false } }),
      { summary: "激光雕刻机测试 · 空跑关闭", tone: undefined, benchOrDryRunActive: false },
    );
    assert.equal(aiBenchSummaryView({ mode: "official", dryRunStatus: { enabled: true, max_feed_mm_min: 2000 } }).tone, "warn");
    const failedView = aiBenchSummaryView({ mode: "builtin", status: { error: "IPC" } });
    assert.match(failedView.summary, /状态读取失败/);
    assert.deepEqual([failedView.tone, failedView.benchOrDryRunActive], ["warn", false]);
    const benchView = aiBenchSummaryView({
      mode: "builtin",
      status: { sessions: [{ device_id: "d1", bench_window: { active: true } }] },
    });
    assert.deepEqual(benchView, { summary: "整体测试中（物理动作已锁定）", tone: "warn", benchOrDryRunActive: true });
    // 时间窗到期或刷新失败后不得再宣称已锁定，保持警告色；多台里有一台到期也按待确认处理
    const nowMs = 1_790_000_000_000;
    const windowAt = (id, seconds) => ({ device_id: id, bench_window: { active: true, expires_at: nowMs / 1000 + seconds } });
    const summaryOf = (status) => aiBenchSummaryView({ mode: "builtin", status, nowMs });
    const unconfirmed = { summary: "测试状态待确认（请展开检查）", tone: "warn", benchOrDryRunActive: true };
    assert.equal(summaryOf({ sessions: [windowAt("d1", 1)] }).summary, "整体测试中（物理动作已锁定）");
    assert.deepEqual(summaryOf({ sessions: [windowAt("d1", 0)] }), unconfirmed, "到期当刻即失效");
    assert.deepEqual(summaryOf({ sessions: [windowAt("d1", 600), windowAt("d2", -1)] }), unconfirmed);
    assert.deepEqual(summaryOf({ poll_error: "IPC", sessions: [windowAt("d1", 600)] }), unconfirmed);
    assert.doesNotMatch(summaryOf({ poll_error: "IPC", sessions: [{ device_id: "d1" }] }).summary, /待确认|已锁定/, "没有时间窗时不误报");
    // 展开后的横幅同步改口，仍保留「立即结束测试」
    const bannerHtml = renderToStaticMarkup(React.createElement(AiBenchAssistantCard, {
      embedded: true,
      mode: "builtin",
      builtin: { status: { poll_error: "IPC 超时", sessions: [{ device_id: "d1", bench_window: { active: true } }] } },
    }));
    assert.match(bannerHtml, /测试状态待确认<\/b>：状态刷新失败（IPC 超时）/);
    assert.doesNotMatch(bannerHtml, /整体测试中（物理动作已锁定）/);
    assert.match(bannerHtml, /id="voice-ai-bench-stop-d1"/);

    // 7) AI 中心平铺挂载联调内容（桌面内置与非内置两种分支），语音中心记录与诊断改为搬迁提示
    const aiCenterSrc = readFileSync(path.join(FRONTEND_ROOT, "src/pages/AiCenterPage.jsx"), "utf8");
    assert.match(aiCenterSrc, /id="voice-group-ai-testing"/);
    assert.match(aiCenterSrc, /<AiBenchAssistantCard/);
    const voicePageSrc = readFileSync(path.join(FRONTEND_ROOT, "src/pages/VoicePage.jsx"), "utf8");
    const recordsTab = voicePageSrc + readFileSync(path.join(FRONTEND_ROOT, "src/features/voice/DiagnosticPages.jsx"), "utf8");
    assert.doesNotMatch(recordsTab, /voice-ai-bench-moved/);
    assert.doesNotMatch(recordsTab, /<AiBenchAssistantCard/);

    // 8) 新外壳顶栏在空跑开启时显示醒目标记，关闭时不显示
    const navOn = renderToStaticMarkup(
      React.createElement(ShellTopBar, {
        activeTab: "home",
        onNavigate: () => {},
        connectionStatus: { connected: true },
        dryRunStatus: { enabled: true, max_feed_mm_min: 1800, remaining_seconds: 3000 },
      }),
    );
    assert.match(navOn, /id="nav-dry-run-badge"/);
    assert.match(navOn, /空跑，不出光/);
    assert.match(navOn, /空跑模式（不出光 · 最快 900 mm\/min · 剩余 50 分钟）/);

    const navOff = renderToStaticMarkup(
      React.createElement(ShellTopBar, {
        activeTab: "home",
        onNavigate: () => {},
        connectionStatus: { connected: true },
        dryRunStatus: { enabled: false, max_feed_mm_min: 1800, remaining_seconds: 0 },
      }),
    );
    assert.doesNotMatch(navOff, /id="nav-dry-run-badge"/);
});

test("C1-3：空跑提示覆盖 5 处确认框、限速显示实际下发 F 值、聚焦不吞远端同步、点射/走边框空跑回执", async () => {
  const promptMod = await import("../src/shared/device/laserBenchPrompt.js");
  const { workbenchConfirmSendPrompt } = await import("../src/shared/engrave/workbenchParams.js");
  const { buildMatrixConfirmPrompt } = await import("../src/features/materials/materialLabState.js");

  assert.equal(typeof promptMod.effectiveDryRunFeed, "function");
  assert.equal(typeof promptMod.formatDryRunConfirmNotice, "function");
  assert.equal(typeof promptMod.resolveDryRunFeedSync, "function");

  // 1. 有效限速为设置值折半（200% 倍率保护），确认提示明确写“空跑模式：本次强制 S0 不出光”
  assert.equal(promptMod.effectiveDryRunFeed({ max_feed_mm_min: 2000 }), 1000);
  assert.equal(promptMod.effectiveDryRunFeed({ max_feed_mm_min: 1800, effective_max_feed_mm_min: 900 }), 900);
  const dryRunOn = { enabled: true, max_feed_mm_min: 2000, effective_max_feed_mm_min: 1000, remaining_seconds: 1800 };
  const notice = promptMod.formatDryRunConfirmNotice(dryRunOn);
  assert.match(notice, /空跑模式：本次强制 S0 不出光/);
  assert.match(notice, /实际下发 F1000/);
  assert.match(notice, /2000 mm\/min/);
  assert.equal(promptMod.formatDryRunConfirmNotice({ enabled: false }), "");

  // 2. 聚焦时不推进 lastSyncedFeed，失焦后远端值照常同步（不吞同步）
  const whileFocused = promptMod.resolveDryRunFeedSync({
    serverFeed: 1400,
    lastSyncedFeed: 2000,
    isFocused: true,
  });
  assert.equal(whileFocused.shouldUpdateInput, false);
  assert.equal(whileFocused.nextLastSyncedFeed, 2000, "聚焦期间跳过同步不得改写 lastSyncedFeed");
  const afterBlur = promptMod.resolveDryRunFeedSync({
    serverFeed: 1400,
    lastSyncedFeed: whileFocused.nextLastSyncedFeed,
    isFocused: false,
  });
  assert.equal(afterBlur.shouldUpdateInput, true);
  assert.equal(afterBlur.nextFeedInput, "1400");
  assert.equal(afterBlur.nextLastSyncedFeed, 1400);

  // 3. 工作台与材料实验室开刻确认文案顶部醒目提示空跑
  const wbPrompt = workbenchConfirmSendPrompt({
    workflow: { artifacts: { gcode_sha256: "abc" } },
    material: "椴木",
    thickness: "3",
    targetLabel: "网络 10.0.0.1:23",
    dryRunStatus: dryRunOn,
  });
  assert.ok(
    wbPrompt.message.startsWith("空跑模式：本次强制 S0 不出光"),
    `工作台确认框首行应提示空跑：${wbPrompt.message}`,
  );
  const labPrompt = buildMatrixConfirmPrompt({
    preview: { material: "椴木", thickness_mm: 3, width_mm: 40, height_mm: 30, cell_count: 9, power_min: 100, power_max: 600, speed_min: 500, speed_max: 2000 },
    material: "椴木",
    thickness: "3",
    mode: "raster",
    targetLabel: "网络 10.0.0.1:23",
    dryRunStatus: dryRunOn,
  });
  assert.ok(
    labPrompt.message.startsWith("空跑模式：本次强制 S0 不出光"),
    `材料实验室确认框首行应提示空跑：${labPrompt.message}`,
  );

  // 4. 画板 SendConfirmDialog、AiPreviewCenter、ApprovalCenter、LaserBenchSection 渲染与接线检查
  const server = await getViteSsrServer();
  const { SendConfirmDialog } = await server.ssrLoadModule("/src/features/draw/SendConfirmDialog.jsx");
    const { LaserBenchSection } = await server.ssrLoadModule("/src/features/voice/LaserBenchSection.jsx");
    const drawConfirmHtml = renderToStaticMarkup(
      React.createElement(SendConfirmDialog, {
        summary: { actual_width_mm: 40, actual_height_mm: 20, can_send: true, material: "椴木" },
        target: "网络 10.0.0.1:23",
        busy: false,
        sendAllowed: true,
        dryRunStatus: dryRunOn,
      }),
    );
    assert.match(drawConfirmHtml, /id="draw-confirm-warning"[\s\S]*?空跑模式：本次强制 S0 不出光/);
    assert.match(drawConfirmHtml, /开始空跑？[\s\S]*确认空跑/, "空跑时标题和按钮都要写明");

    const benchHtml = renderToStaticMarkup(
      React.createElement(LaserBenchSection, {
        embedded: true,
        canEdit: true,
        connectionStatus: { connected: true },
        initialDryRun: dryRunOn,
      }),
    );
    assert.match(benchHtml, /实际下发 F1000/);
    assert.match(benchHtml, /200% 倍率下不超过 2000 mm\/min/);

  // 5. 全站接线与点射/走边框空跑回执提示检查（材料页/试刻弹层/创作会话均接入 dryRunStatus）
  const shellSrc = readFileSync(path.join(FRONTEND_ROOT, "src/app/AppShell.jsx"), "utf8");
  assert.match(shellSrc, /useTestBurn\(\{[\s\S]*?dryRunStatus,/);
  assert.match(shellSrc, /<TestBurnSheet[\s\S]*?dryRunStatus=\{dryRunStatus\}/);
  assert.match(shellSrc, /<FineCalibrationPage[\s\S]*?dryRunStatus=\{dryRunStatus\}/);
  assert.match(shellSrc, /useEngraveSession\(\{[\s\S]*?dryRunStatus,/);
  assert.match(shellSrc, /<MakeSheet[\s\S]*?dryRunStatus=\{dryRunStatus\}/);
  assert.match(shellSrc, /<ApprovalCenter[\s\S]*?dryRunStatus=\{dryRunStatus\}/);
  assert.match(shellSrc, /<AiPreviewCenter[\s\S]*?dryRunStatus=\{dryRunStatus\}/);
  const aiPreviewSrc = readFileSync(path.join(FRONTEND_ROOT, "src/app/AiPreviewCenter.jsx"), "utf8");
  assert.match(aiPreviewSrc, /id="ai-preview-dry-run-notice"/);
  const approvalSrc = readFileSync(path.join(FRONTEND_ROOT, "src/app/ApprovalCenter.jsx"), "utf8");
  assert.match(approvalSrc, /id="approval-dry-run-notice"/);
  const regSrc = readFileSync(path.join(FRONTEND_ROOT, "src/shared/device/useRegistration.js"), "utf8");
  assert.match(regSrc, /空跑模式已拦截出光/);
});
