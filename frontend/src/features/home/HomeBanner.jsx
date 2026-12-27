import React, { useState } from "react";
import {
  AlertTriangle,
  ChevronDown,
  ChevronRight,
  ChevronUp,
  OctagonAlert,
  Activity,
  Wifi,
  Wind,
  X,
} from "lucide-react";
import { postJson } from "../../api/client.js";
import { showAlert, showConfirm } from "../../ui/appDialog.js";
import { Button, IconButton, Tile } from "../../ui/index.js";
import { WorkCover } from "./WorkCover.jsx";

const DONE_SYMPTOMS = Object.freeze([
  { key: "light", label: "太浅了", text: "刻得太浅了" },
  { key: "dark", label: "太深、发黑", text: "刻得太深发黑了" },
  { key: "cut", label: "没切透", text: "没有切透" },
]);

function DoneBannerCard({
  banner,
  hasRunningJob,
  onDismiss,
  onOpenMake,
}) {
  const work = banner.work;
  const [step, setStep] = useState("ask"); // ask | loading | suggestion | error
  const [suggestion, setSuggestion] = useState(null);
  const [errorText, setErrorText] = useState("");
  const [adopting, setAdopting] = useState(false);

  const submitSymptom = async (symptom) => {
    if (hasRunningJob) return;
    setStep("loading");
    setErrorText("");
    const res = await postJson("/api/feedback", {
      workflow_id: work.id,
      feedback_text: symptom.text,
    });
    if (res?.ok && res?.data?.success && res?.data?.result) {
      setSuggestion(res.data.result);
      setStep("suggestion");
      return;
    }
    setErrorText(
      (typeof res?.data?.result === "string" && res.data.result)
      || "暂时拿不到调整建议，可以打开创作界面手动调一下参数。",
    );
    setStep("error");
  };

  const acceptSuggestion = async () => {
    if (!suggestion || adopting || hasRunningJob) return;
    const entryId = suggestion.feedback_id || suggestion.id || "";
    const ok = await showConfirm(
      "按这组建议重新生成一份预览（不自动开刻，也不会改动材料库里的默认参数），确认吗？",
      {
        title: "按建议生成新预览？",
        tone: "info",
        confirmText: "生成新预览",
        cancelText: "取消",
      },
    );
    if (!ok) return;
    setAdopting(true);
    try {
      const res = await postJson("/api/feedback/accept", {
        workflow_id: work.id,
        ...(entryId ? { feedback_id: entryId } : {}),
        confirmed: true,
      });
      if (res?.ok && res?.data?.success && res?.data?.result?.workflow) {
        onDismiss(work.id);
        onOpenMake?.(work.sourceType, res.data.result.workflow);
        return;
      }
      await showAlert(
        (typeof res?.data?.result === "string" && res.data.result) || "生成新预览失败，请打开创作界面重试",
        { title: "无法生成新预览", tone: "error" },
      );
    } finally {
      setAdopting(false);
    }
  };

  const suggestionSummary =
    suggestion?.summary
    || suggestion?.advice
    || suggestion?.explanation
    || (suggestion?.suggested_params
      ? `建议功率 ${suggestion.suggested_params.power_percent ?? "--"}% · 速度 ${suggestion.suggested_params.feed_rate ?? "--"} mm/min`
      : "已算出新参数建议，点击后只生成预览，不改动材料库。");

  return (
    <div className="m-banner m-banner-work" data-testid="home-banner" data-banner-kind="done">
      <div className="m-banner-cover">
        <WorkCover
          thumbPath={work.thumbPath}
          material={work.material}
          name={work.name}
          sourceType={work.sourceType}
        />
      </div>
      <div className="m-banner-body">
        <b className="m-banner-title">{banner.title}</b>
        {step === "ask" ? (
          <>
            <small className="m-banner-sub">{banner.detail}</small>
            <div className="m-banner-btns">
              <Button size="sm" variant="sec" onClick={() => onDismiss(work.id)}>
                刚刚好
              </Button>
              {DONE_SYMPTOMS.map((item) => (
                <Button
                  key={item.key}
                  size="sm"
                  variant="sec"
                  disabled={hasRunningJob}
                  onClick={() => void submitSymptom(item)}
                >
                  {item.label}
                </Button>
              ))}
            </div>
          </>
        ) : null}
        {step === "loading" ? (
          <small className="m-banner-sub">正在分析调整建议…</small>
        ) : null}
        {step === "suggestion" ? (
          <>
            <small className="m-banner-sub">{suggestionSummary}</small>
            <div className="m-banner-btns">
              <Button
                size="sm"
                variant="pri"
                busy={adopting}
                disabled={hasRunningJob}
                onClick={() => void acceptSuggestion()}
              >
                按建议出新预览
              </Button>
              <Button size="sm" variant="sec" onClick={() => onDismiss(work.id)}>
                先不用
              </Button>
            </div>
          </>
        ) : null}
        {step === "error" ? (
          <>
            <small className="m-banner-sub">{errorText}</small>
            <div className="m-banner-btns">
              <Button size="sm" variant="sec" onClick={() => onOpenMake?.(work.sourceType, work.workflow)}>
                手动调整
              </Button>
              <Button size="sm" variant="sec" onClick={() => onDismiss(work.id)}>
                关掉
              </Button>
            </div>
          </>
        ) : null}
      </div>
      <IconButton
        shape="square"
        size="sm"
        label="关掉提示"
        className="m-banner-close"
        onClick={() => onDismiss(work.id)}
      >
        <X aria-hidden="true" />
      </IconButton>
    </div>
  );
}

function BannerItem({
  banner,
  busyAction,
  hasRunningJob,
  unlockDisabled,
  unlockDisabledReason,
  onOpenConnection,
  onAckAirOff,
  onAckHalt,
  onUnlockAlarm,
  onResumeWork,
  onOpenMake,
  onDismissStopped,
  onDismissDone,
}) {
  if (!banner) return null;

  if (banner.kind === "air-off") {
    return (
      <div className="m-banner m-banner-bad" role="alert" data-testid="home-banner" data-banner-kind="air-off">
        <Tile tone="red" size="lg" icon={<Wind />} />
        <div className="m-banner-body">
          <b className="m-banner-title">{banner.title}</b>
          <small className="m-banner-sub">{banner.detail}</small>
        </div>
        <div className="m-banner-act">
          {banner.canAcknowledge ? (
            <Button
              variant="danger"
              busy={busyAction === "air-off"}
              onClick={() => void onAckAirOff(banner.alert)}
            >
              我已关闭气泵
            </Button>
          ) : (
            <span className="m-muted">请在电脑端确认</span>
          )}
        </div>
      </div>
    );
  }

  if (banner.kind === "halt") {
    return (
      <div className="m-banner m-banner-bad" role="alert" data-testid="home-banner" data-banner-kind="halt">
        <Tile tone="red" size="lg" icon={<OctagonAlert />} />
        <div className="m-banner-body">
          <b className="m-banner-title">{banner.title}</b>
          <small className="m-banner-sub">{banner.detail}</small>
        </div>
        <div className="m-banner-act">
          {banner.canAcknowledge ? (
            <Button
              variant="pri"
              busy={busyAction === "halt"}
              onClick={() => void onAckHalt(banner.job)}
            >
              已经停稳
            </Button>
          ) : (
            <span className="m-muted">请在电脑端确认停稳</span>
          )}
        </div>
      </div>
    );
  }

  if (banner.kind === "alarm") {
    return (
      <div className="m-banner m-banner-bad" role="alert" data-testid="home-banner" data-banner-kind="alarm">
        <Tile tone="red" size="lg" icon={<AlertTriangle />} />
        <div className="m-banner-body">
          <b className="m-banner-title">{banner.title}</b>
          <small className="m-banner-sub">
            {unlockDisabled && unlockDisabledReason ? unlockDisabledReason : banner.detail}
          </small>
        </div>
        <div className="m-banner-act">
          <Button
            variant="pri"
            disabled={unlockDisabled}
            busy={busyAction === "unlock"}
            onClick={() => void onUnlockAlarm()}
          >
            解除报警
          </Button>
        </div>
      </div>
    );
  }

  if (banner.kind === "stopped") {
    const work = banner.work;
    return (
      <div className="m-banner m-banner-work" data-testid="home-banner" data-banner-kind="stopped">
        <div className="m-banner-cover">
          <WorkCover
            thumbPath={work.thumbPath}
            material={work.material}
            name={work.name}
            sourceType={work.sourceType}
          />
        </div>
        <div className="m-banner-body">
          <b className="m-banner-title">{banner.title}</b>
          <small className="m-banner-sub">{banner.detail}</small>
          <div className="m-banner-btns">
            <Button
              size="sm"
              variant="pri"
              busy={busyAction === "resume"}
              onClick={() => void onResumeWork?.(work, banner.progress)}
            >
              接着刻
            </Button>
            <Button
              size="sm"
              variant="sec"
              onClick={() => onOpenMake?.(work.sourceType, work.workflow)}
            >
              从头刻
            </Button>
            <Button size="sm" variant="sec" onClick={() => onDismissStopped(work.id)}>
              不刻了
            </Button>
          </div>
        </div>
      </div>
    );
  }

  if (banner.kind === "disconnected") {
    return (
      <div className="m-banner" data-testid="home-banner" data-banner-kind="disconnected">
        <Tile tone="blue" size="lg" icon={<Wifi />} />
        <div className="m-banner-body">
          <b className="m-banner-title">{banner.title}</b>
          <small className="m-banner-sub">{banner.detail}</small>
        </div>
        <div className="m-banner-act">
          <Button variant="pri" onClick={onOpenConnection}>
            自动找机器
          </Button>
        </div>
      </div>
    );
  }

  if (banner.kind === "done") {
    return (
      <DoneBannerCard
        banner={banner}
        hasRunningJob={hasRunningJob}
        onDismiss={onDismissDone}
        onOpenMake={onOpenMake}
      />
    );
  }

  if (banner.kind === "draft") {
    const work = banner.work;
    return (
      <button
        type="button"
        className="m-banner m-banner-draft"
        data-testid="home-banner"
        data-banner-kind="draft"
        onClick={() => onOpenMake?.(work.sourceType, work.workflow)}
      >
        <div className="m-banner-cover-sm">
          <WorkCover
            thumbPath={work.thumbPath}
            material={work.material}
            name={work.name}
            sourceType={work.sourceType}
          />
        </div>
        <div className="m-banner-body">
          <b className="m-banner-title">{banner.title}</b>
          <small className="m-banner-sub">{banner.detail}</small>
        </div>
        <ChevronRight className="m-chev" aria-hidden="true" />
      </button>
    );
  }

  return null;
}

/**
 * 首页顶部状态横条宿主：按重要程度默认只展示最重要的一条，其余折叠为“还有 N 条”。
 */
export function HomeBanner({
  banners,
  busyAction,
  hasRunningJob,
  unlockDisabled,
  unlockDisabledReason,
  onOpenConnection,
  onAckAirOff,
  onAckHalt,
  onUnlockAlarm,
  onResumeWork,
  onOpenMake,
  onDismissStopped,
  onDismissDone,
}) {
  const [expanded, setExpanded] = useState(false);
  const run = banners?.run;
  if (!banners?.primary && !run) return null;

  const rest = banners.rest || [];
  const sharedProps = {
    busyAction,
    hasRunningJob,
    unlockDisabled,
    unlockDisabledReason,
    onOpenConnection,
    onAckAirOff,
    onAckHalt,
    onUnlockAlarm,
    onResumeWork,
    onOpenMake,
    onDismissStopped,
    onDismissDone,
  };

  return (
    <div className="m-banner-wrap" data-testid="home-banner-stack">
      {run && (
        <button type="button" className="m-banner m-banner-draft m-run-banner" data-testid="home-run" onClick={run.open}>
          {run.work ? (
            <span className="m-banner-cover-sm">
              <WorkCover
                thumbPath={run.work.thumbPath}
                material={run.work.material}
                name={run.work.name}
                sourceType={run.work.sourceType}
              />
            </span>
          ) : <Tile tone="blue" size="lg" icon={<Activity />} />}
          <span className="m-banner-body">
            <b className="m-banner-title">{run.title}</b>
            <small className="m-banner-sub">{run.detail}</small>
          </span>
          <ChevronRight className="m-chev" aria-hidden="true" />
        </button>
      )}
      <BannerItem banner={banners.primary} {...sharedProps} />
      {rest.length > 0 ? (
        <div className="m-banner-more-row">
          <button
            type="button"
            className="m-banner-more-btn"
            aria-expanded={expanded}
            data-testid="home-banner-more"
            onClick={() => setExpanded((prev) => !prev)}
          >
            <span>{expanded ? "收起其他提醒" : `还有 ${rest.length} 条`}</span>
            {expanded ? <ChevronUp size={14} aria-hidden="true" /> : <ChevronDown size={14} aria-hidden="true" />}
          </button>
        </div>
      ) : null}
      {expanded && rest.length > 0 ? (
        <div className="m-banner-extra" data-testid="home-banner-extra">
          {rest.map((item) => (
            <BannerItem key={item.id} banner={item} {...sharedProps} />
          ))}
        </div>
      ) : null}
    </div>
  );
}
