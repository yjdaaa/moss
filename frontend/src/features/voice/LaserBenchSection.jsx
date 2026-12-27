import React, { useEffect, useRef, useState } from "react";
import { Check, Copy } from "lucide-react";
import { Button, Disclosure, Group, Pill, Row, Switch } from "../../ui/index.js";
import { getJson, postJson } from "../../api/client.js";
import { showAlert, showConfirm } from "../../ui/appDialog.js";
import { isReadOnlyReferenceClient } from "../../shared/api/authSession.js";
import {
  DRY_RUN_CONFIRM_MESSAGE,
  DRY_RUN_DEFAULT_MAX_FEED,
  DRY_RUN_MAX_FEED,
  DRY_RUN_MIN_FEED,
  buildLaserBenchPrompt,
  effectiveDryRunFeed,
  formatDryRunRemaining,
  formatLaserBenchStatusLine,
  resolveDryRunFeedSync,
} from "../../shared/device/laserBenchPrompt.js";

export function extractDryRun(info) {
  if (!info || typeof info !== "object") return null;
  const out = {
    enabled: Boolean(info.laser_dry_run_enabled),
    max_feed_mm_min: Number(info.dry_run_max_feed_mm_min) || DRY_RUN_DEFAULT_MAX_FEED,
    effective_max_feed_mm_min: Number(info.laser_dry_run_effective_max_feed_mm_min) || 1000,
    remaining_seconds: Number(info.laser_dry_run_remaining_seconds) || 0,
    expires_at: info.laser_dry_run_expires_at ?? null,
  };
  if ("can_edit_operator_settings" in info) {
    out.can_edit_operator_settings = info.can_edit_operator_settings !== false;
  }
  return out;
}

function broadcastDryRun(next) {
  if (typeof window !== "undefined" && typeof window.dispatchEvent === "function") {
    window.dispatchEvent(new CustomEvent("moss:dry-run-changed", { detail: next }));
  }
}

/**
 * LB5 / LD 激光雕刻机 AI 自主测试精简分组：
 * 1. 「空跑」分组：空跑开关（含未连接引导与二次确认）、限速输入框与剩余时间、说明；
 *    只读客户端隐藏空跑开关与限速框，仅保留状态与复制按钮；
 * 2. 「复制测试说明」分组：一键复制 AI 激光测试提示词。
 */
export function LaserBenchSection({
  canEdit = true,
  embedded = false,
  connectionStatus = null,
  initialDryRun = null,
  onDryRunChange = null,
  onOpenConnection = null,
} = {}) {
  return (
    <LaserBenchPanel
      canEdit={canEdit}
      embedded={embedded}
      connectionStatus={connectionStatus}
      initialDryRun={initialDryRun}
      onDryRunChange={onDryRunChange}
      onOpenConnection={onOpenConnection}
    />
  );
}

function LaserBenchPanel({
  canEdit = true,
  embedded = false,
  connectionStatus = null,
  initialDryRun = null,
  onDryRunChange = null,
  onOpenConnection = null,
}) {
  const [dryRun, setDryRun] = useState(
    () =>
      initialDryRun || {
        enabled: false,
        max_feed_mm_min: DRY_RUN_DEFAULT_MAX_FEED,
        remaining_seconds: 0,
      },
  );
  const [feedInput, setFeedInput] = useState(() =>
    String(initialDryRun?.max_feed_mm_min || DRY_RUN_DEFAULT_MAX_FEED),
  );
  const [serverCanEdit, setServerCanEdit] = useState(() =>
    initialDryRun && "can_edit_operator_settings" in initialDryRun
      ? initialDryRun.can_edit_operator_settings !== false
      : true,
  );
  const [busy, setBusy] = useState(false);
  const [copied, setCopied] = useState(false);
  const copyTimerRef = useRef(null);
  const feedInputRef = useRef(null);
  const lastSyncedFeedRef = useRef(Number(initialDryRun?.max_feed_mm_min) || DRY_RUN_DEFAULT_MAX_FEED);

  const syncFeedFromServer = (nextMaxFeed, { force = false } = {}) => {
    const isFocused = !force
      && typeof document !== "undefined"
      && Boolean(feedInputRef.current)
      && document.activeElement === feedInputRef.current;
    const plan = resolveDryRunFeedSync({
      serverFeed: nextMaxFeed,
      lastSyncedFeed: lastSyncedFeedRef.current,
      isFocused,
    });
    lastSyncedFeedRef.current = plan.nextLastSyncedFeed;
    if (plan.shouldUpdateInput && plan.nextFeedInput !== null) {
      setFeedInput(plan.nextFeedInput);
    }
  };

  useEffect(() => () => {
    if (copyTimerRef.current) clearTimeout(copyTimerRef.current);
  }, []);

  const editable = !isReadOnlyReferenceClient() && canEdit !== false && serverCanEdit;

  useEffect(() => {
    if (!initialDryRun) return;
    setDryRun(initialDryRun);
    syncFeedFromServer(initialDryRun.max_feed_mm_min);
    if ("can_edit_operator_settings" in initialDryRun) {
      setServerCanEdit(initialDryRun.can_edit_operator_settings !== false);
    }
  }, [initialDryRun]);

  const hasParentDryRunFeed = Boolean(embedded && initialDryRun !== null);
  useEffect(() => {
    let alive = true;
    const refresh = async () => {
      const res = await getJson("/api/system/info");
      if (!alive || !(res.ok && res.data?.success)) return;
      const result = res.data.result;
      if (result && typeof result === "object" && "can_edit_operator_settings" in result) {
        setServerCanEdit(result.can_edit_operator_settings !== false);
      }
      const next = extractDryRun(result);
      if (next) {
        setDryRun(next);
        syncFeedFromServer(next.max_feed_mm_min);
      }
    };
    void refresh();
    if (hasParentDryRunFeed) {
      return () => {
        alive = false;
      };
    }
    const timer = setInterval(() => {
      if (typeof document !== "undefined" && !document.hidden) void refresh();
    }, 10000);
    return () => {
      alive = false;
      clearInterval(timer);
    };
  }, [hasParentDryRunFeed]);

  const parseFeed = () => {
    const num = Math.round(Number(feedInput));
    if (!Number.isFinite(num) || num < DRY_RUN_MIN_FEED || num > DRY_RUN_MAX_FEED) {
      return null;
    }
    return num;
  };

  const applyDryRunResponse = (result) => {
    const next = extractDryRun(result);
    if (!next) return;
    const normalizedFeed = Number(next.max_feed_mm_min) || DRY_RUN_DEFAULT_MAX_FEED;
    lastSyncedFeedRef.current = normalizedFeed;
    setDryRun(next);
    setFeedInput(String(normalizedFeed));
    onDryRunChange?.(next);
    broadcastDryRun(next);
  };

  const connected = Boolean(connectionStatus?.connected);
  const canToggleDryRun = connected || Boolean(dryRun.enabled);

  const promptConnectFirst = () => {
    if (typeof onOpenConnection === "function") {
      void showConfirm(
        "开启真机空跑前，需要先通过 USB 串口或 Wi-Fi 连接激光雕刻机（未连接时仅可复制提示词跑 L0 模拟机）。现在去连接设备吗？",
        {
          title: "请先连接激光雕刻机",
          confirmText: "去连接设备",
          cancelText: "取消",
          tone: "warning",
        },
      ).then((ok) => {
        if (ok) onOpenConnection();
      });
      return;
    }
    void showAlert(
      "请先通过 USB 串口或 Wi-Fi 连接激光雕刻机后再开启真机空跑（未连接时仅可复制提示词跑 L0 模拟机）。",
      {
        title: "尚未连接激光雕刻机",
        tone: "warning",
      },
    );
  };

  const handleDisabledToggleClick = (e) => {
    if (!editable || busy || canToggleDryRun) return;
    e.preventDefault();
    promptConnectFirst();
  };

  const handleToggleDryRun = async (checked) => {
    if (!editable) return;
    if (checked && !connected) {
      promptConnectFirst();
      return;
    }
    const feed = parseFeed();
    if (checked && feed === null) {
      await showAlert(`速度上限必须在 ${DRY_RUN_MIN_FEED} ~ ${DRY_RUN_MAX_FEED} mm/min 之间`, {
        title: "速度上限无效",
        tone: "warning",
      });
      return;
    }
    if (checked) {
      const ok = await showConfirm(DRY_RUN_CONFIRM_MESSAGE, {
        title: "开启真机空跑模式",
        confirmText: "开启空跑",
        cancelText: "取消",
        tone: "warning",
      });
      if (!ok) return;
    }
    setBusy(true);
    try {
      const payload = checked
        ? { laser_dry_run_enabled: true, dry_run_max_feed_mm_min: feed }
        : { laser_dry_run_enabled: false };
      const res = await postJson("/api/settings", payload);
      if (!(res.ok && res.data?.success)) {
        throw new Error(res.data?.result || res.error || "保存失败");
      }
      applyDryRunResponse(res.data.result);
    } catch (error) {
      await showAlert(String(error?.message ?? error), { title: "空跑模式设置失败", tone: "error" });
    } finally {
      setBusy(false);
    }
  };

  const handleCommitFeed = async () => {
    if (!editable) return;
    const feed = parseFeed();
    if (feed === null) {
      syncFeedFromServer(dryRun.max_feed_mm_min || DRY_RUN_DEFAULT_MAX_FEED, { force: true });
      return;
    }
    if (feed === lastSyncedFeedRef.current && dryRun.max_feed_mm_min && dryRun.max_feed_mm_min !== feed) {
      // 用户聚焦期间未修改输入框但远端限速发生了更新：失焦时立刻补齐远端值，不覆盖远端新值
      syncFeedFromServer(dryRun.max_feed_mm_min, { force: true });
      return;
    }
    if (feed === dryRun.max_feed_mm_min) {
      lastSyncedFeedRef.current = feed;
      return;
    }
    setBusy(true);
    try {
      const res = await postJson("/api/settings", { dry_run_max_feed_mm_min: feed });
      if (!(res.ok && res.data?.success)) {
        throw new Error(res.data?.result || res.error || "保存失败");
      }
      applyDryRunResponse(res.data.result);
    } catch (error) {
      setFeedInput(String(dryRun.max_feed_mm_min || DRY_RUN_DEFAULT_MAX_FEED));
      await showAlert(String(error?.message ?? error), { title: "速度上限保存失败", tone: "error" });
    } finally {
      setBusy(false);
    }
  };

  const handleCopyPrompt = async () => {
    const prompt = buildLaserBenchPrompt();
    try {
      await navigator.clipboard.writeText(prompt);
      setCopied(true);
      if (copyTimerRef.current) clearTimeout(copyTimerRef.current);
      copyTimerRef.current = setTimeout(() => setCopied(false), 2500);
    } catch {
      await showAlert("无法写入剪贴板，请检查系统剪贴板权限", { title: "复制失败", tone: "error" });
    }
  };

  const statusLine = formatLaserBenchStatusLine({
    connected,
    dryRun,
  });

  const laserHintText = !connected
    ? dryRun.enabled
      ? "当前未连接激光机，可随时关闭空跑；重新连接后再跑真机空跑。"
      : "请先连接激光雕刻机后再开启真机空跑（未连接时仅可跑 L0 模拟机，不能进入真机测试）。"
    : "模拟机与只读核对不用开开关；跑真机空跑再打开（不出光、气泵照常开关、60 分钟自动关）。";

  const previewFeed = parseFeed() ?? (Number(dryRun.max_feed_mm_min) || DRY_RUN_DEFAULT_MAX_FEED);
  const effectivePreviewFeed = effectiveDryRunFeed(previewFeed);
  const approxMmPerSec = Math.max(1, Math.round(previewFeed / 60));

  const toggleId = embedded ? "voice-laser-dry-run-toggle" : "settings-laser-dry-run-toggle";
  const feedId = embedded ? "voice-laser-dry-run-feed" : "settings-laser-dry-run-feed";
  const remainingId = embedded ? "voice-laser-dry-run-remaining" : "settings-laser-dry-run-remaining";
  const copyBtnId = embedded ? "voice-laser-bench-copy-btn" : "settings-laser-bench-copy-btn";
  const statusId = embedded ? "voice-laser-bench-status" : "settings-laser-bench-status";

  const dryRunRows = editable ? (
    <>
      <Row
        title="允许 AI 真机空跑测试"
        subtitle={<span id={statusId}>{statusLine}</span>}
        trailing={(
          <span
            data-testid="dry-run-switch-wrap"
            className={`m-advanced-switch-wrap${busy || !canToggleDryRun ? " is-locked" : ""}`}
            title={!canToggleDryRun ? "请先连接激光雕刻机后再开启真机空跑（点击可前往连接）" : undefined}
            onClick={handleDisabledToggleClick}
          >
            <Switch
              id={toggleId}
              checked={Boolean(dryRun.enabled)}
              disabled={busy || !canToggleDryRun}
              label="允许 AI 真机空跑测试（不出光、限速）"
              onChange={(next) => void handleToggleDryRun(next)}
            />
          </span>
        )}
      />
      <Row
        title="空跑限速"
        subtitle={`实际下发 F${effectivePreviewFeed}，200% 倍率下不超过 ${previewFeed} mm/min，约 ${approxMmPerSec} mm/s`}
        trailing={(
          <span className="m-advanced-feed-box">
            <input
              ref={feedInputRef}
              type="number"
              id={feedId}
              className="m-advanced-feed-input"
              min={DRY_RUN_MIN_FEED}
              max={DRY_RUN_MAX_FEED}
              step={100}
              value={feedInput}
              disabled={busy}
              onChange={(e) => setFeedInput(e.target.value)}
              onBlur={() => void handleCommitFeed()}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  e.preventDefault();
                  void handleCommitFeed();
                }
              }}
              aria-label="空跑速度上限（mm/min）"
            />
            <span className="m-advanced-feed-unit">mm/min</span>
          </span>
        )}
      />
      {dryRun.enabled ? (
        <Row
          title="空跑剩余时间"
          trailing={(
            <Pill tone="warn" id={remainingId}>
              剩余 {formatDryRunRemaining(dryRun.remaining_seconds)}
            </Pill>
          )}
        />
      ) : null}
    </>
  ) : (
    <Row
      title="空跑状态"
      subtitle={<span id={statusId}>{statusLine}</span>}
    />
  );

  const copyRow = (
    <Row
      title="AI 激光测试提示词"
      subtitle="不含密钥与路径，复制后直接发给 AI"
      trailing={(
        <Button
          size="sm"
          variant="pri"
          id={copyBtnId}
          icon={copied ? <Check aria-hidden="true" /> : <Copy aria-hidden="true" />}
          onClick={() => void handleCopyPrompt()}
        >
          {copied ? "已复制" : "复制提示词"}
        </Button>
      )}
    />
  );

  if (embedded) {
    return (
      <div className="m-advanced-stack" id="voice-laser-bench-box">
        <Group
          label="空跑"
          note={<span id="voice-laser-bench-hint">{laserHintText}</span>}
        >
          {dryRunRows}
        </Group>
        <Group label="复制测试说明">
          {copyRow}
        </Group>
      </div>
    );
  }

  return (
    <Group id="settings-laser-bench-section">
      <Disclosure id="settings-laser-bench" title="AI 激光自主测试" summary={statusLine} defaultOpen={false}>
        <div className="m-advanced-stack">
          <Group note={<span id="settings-laser-bench-hint">{laserHintText}</span>}>
            {dryRunRows}
          </Group>
          <Group>
            {copyRow}
          </Group>
        </div>
      </Disclosure>
    </Group>
  );
}
