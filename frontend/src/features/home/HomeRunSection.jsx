import React from "react";
import {
  Activity,
  Camera,
  Cpu,
  Pause,
  Play,
  Scan,
  Send,
  SlidersHorizontal,
  Square,
} from "lucide-react";
import { workflowDetails } from "../../shared/job/approvalState.js";
import { formatLiveMachineMetrics } from "../../state/hardwareStatus.js";
import { Button, ProgressBar, RollingNumber } from "../../ui/index.js";
import { WorkCover } from "./WorkCover.jsx";
import { canTuneHomeJob, resolveHomeJobTint } from "./homeState.js";
import "./homeRunCard.css";

function isInteractiveTarget(target) {
  return Boolean(target?.closest?.("button, a, input, select, textarea, label"));
}

function RunMedia({ kind, work, details, framing, stale, title, compact }) {
  if (framing) {
    return (
      <div className="m-home-job-media is-visual" aria-hidden="true">
        <div className="m-home-job-visual is-framing">
          <div className="m-home-job-framebox">
            <Scan />
            <span>走边框（不出光）</span>
          </div>
        </div>
      </div>
    );
  }
  if (kind === "external") {
    return (
      <div className="m-home-job-media is-visual" aria-hidden="true">
        <div className="m-home-job-visual">
          <span className="m-home-job-visual-ic">
            <Cpu />
          </span>
          <b>外部控制中</b>
          <small>仅同步设备实时动态</small>
        </div>
      </div>
    );
  }
  const source = work?.thumbPath || details?.previewPath || "";
  if (source) {
    return (
      <div className="m-home-job-media">
        <WorkCover
          thumbPath={source}
          material={work?.material || ""}
          name={work?.name || title}
          sourceType={work?.sourceType || "text"}
          maxSize={compact ? 420 : 900}
          neutralWhenUnknown={!work?.material}
        />
      </div>
    );
  }
  const Icon = kind === "sending" ? Send : Activity;
  return (
    <div className="m-home-job-media is-visual" aria-hidden="true">
      <div className="m-home-job-visual">
        <span className="m-home-job-visual-ic">
          <Icon />
        </span>
        <b>{stale ? "状态未知" : kind === "sending" ? "正在准备发送" : "暂无作品预览"}</b>
        {!stale && work?.material ? <small>{work.material}</small> : null}
      </div>
    </div>
  );
}

function PercentReadout({ percent, stale, fallbackText, etaText, animatePercent = true }) {
  if (stale) {
    return (
      <div className="m-home-job-metrics">
        <span className="m-home-job-status-text" data-testid="home-run-percent">状态未知</span>
        {etaText ? <span className="m-home-job-eta">{etaText}</span> : null}
      </div>
    );
  }
  if (percent !== null && percent !== undefined) {
    return (
      <div className="m-home-job-metrics">
        <span className="m-home-job-pct" data-testid="home-run-percent">
          <RollingNumber as="span" text={String(percent)} direction="up" animate={animatePercent} />
          <i>%</i>
        </span>
        <RollingNumber
          as="span"
          className="m-home-job-eta"
          text={etaText || "剩余时间未知"}
          direction="down"
          animate={Boolean(etaText)}
        />
      </div>
    );
  }
  return (
    <div className="m-home-job-metrics">
      <span className="m-home-job-status-text" data-testid="home-run-percent">{fallbackText || "进度未知"}</span>
      {etaText ? <span className="m-home-job-eta">{etaText}</span> : null}
    </div>
  );
}

function JobCard({ item, run, compact, onNavigate, isSingleRoot }) {
  const { view, work, progress, machineName, stale } = item;
  const details = work ? workflowDetails(work.workflow) : null;
  const framing = Boolean(view.framing);
  const title = framing
    ? (stale ? "走边框状态未知" : view.phaseText)
    : (work?.name || (view.workflowId ? "未命名任务" : "设备操作"));
  const machineLabel = compact
    ? [machineName, view.target].filter(Boolean).join(" · ") || "设备未知"
    : machineName || view.target || (view.mode ? `${view.mode}雕刻机` : "设备未知");
  const subtitleParts = framing
    ? (compact ? ["激光没亮，只是走一圈给你看"] : ["激光没亮，只是走一圈给你看", machineLabel])
    : (compact
      ? [details?.material || work?.material, details?.size].filter(Boolean)
      : [details?.material || work?.material, details?.size, machineLabel].filter(Boolean));
  const tint = framing ? "neutral" : resolveHomeJobTint(work?.material || "");
  const isDryRun = Boolean(run.dryRun || progress?.dry_run === true);
  const isSd = progress?.mode === "sd_offline";
  const allowTune = canTuneHomeJob(view, progress, stale);
  const showCamera = Boolean(run.cameraEnabled && !run.mustShowAir);
  const btnSize = compact ? "md" : "big";
  const staleEta = "机器可能仍在运行，请到现场确认";
  const openPanel = () => (run.openTask ? run.openTask() : run.open?.());

  const handleCardClick = (event) => {
    if (isInteractiveTarget(event.target)) return;
    openPanel();
  };

  const actions = framing ? (
    view.canControlFraming ? (
      <div className="m-home-job-acts">
        {view.paused ? (
          <Button
            size={btnSize}
            variant="sec"
            data-testid="home-run-resume"
            disabled={run.busy}
            icon={<Play />}
            onClick={() => run.controlFraming?.(view, "resume")}
          >
            接着走
          </Button>
        ) : (
          <Button
            size={btnSize}
            variant="sec"
            data-testid="home-run-pause"
            disabled={run.busy}
            icon={<Pause />}
            onClick={() => run.controlFraming?.(view, "pause")}
          >
            暂停
          </Button>
        )}
        <Button
          size={btnSize}
          className="m-home-job-stop"
          data-testid="home-run-stop-framing"
          disabled={run.busy}
          icon={<Square />}
          onClick={() => run.controlFraming?.(view, "stop_framing")}
        >
          停止走边框
        </Button>
      </div>
    ) : (
      <div className="m-home-job-acts">
        <Button size={btnSize} variant="sec" data-testid="home-run-open" onClick={openPanel}>
          查看详情
        </Button>
      </div>
    )
  ) : view.canCancel ? (
    <div className="m-home-job-acts">
      <Button
        size={btnSize}
        className="m-home-job-stop"
        data-testid="home-run-cancel"
        disabled={run.busy}
        icon={<Square />}
        onClick={() => run.cancel?.(view)}
      >
        停下来
      </Button>
      <Button
        size={btnSize}
        variant="sec"
        data-testid="home-run-tune"
        disabled={!allowTune}
        title={!allowTune ? "仅能微调正在流式发送的任务" : undefined}
        icon={<SlidersHorizontal />}
        onClick={() => run.openTune?.(view)}
      >
        微调
      </Button>
      {showCamera ? (
        <Button
          size={btnSize}
          variant="sec"
          data-testid="home-run-camera"
          icon={<Camera />}
          onClick={() => onNavigate?.("/device/camera")}
        >
          看画面
        </Button>
      ) : null}
    </div>
  ) : (
    <div className="m-home-job-acts">
      <Button size={btnSize} variant="sec" data-testid="home-run-open" onClick={openPanel}>
        查看详情
      </Button>
    </div>
  );

  const noteText = stale
    ? ""
    : run.note || (isSd && view.canCancel ? "SD 卡任务停下后不能续刻" : "") || view.cancelHint || "";

  const media = (
    <RunMedia
      kind="job"
      work={work}
      details={details}
      framing={framing}
      stale={stale}
      title={title}
      compact={compact}
    />
  );

  if (compact) {
    return (
      <section
        className={`m-home-job is-compact${stale ? " is-stale" : ""}`}
        data-testid="home-run-card"
        data-run-kind={framing ? "framing" : "job"}
        data-job-id={view.jobId || undefined}
        data-workflow-id={view.workflowId || undefined}
        data-material-tint={tint}
        onClick={handleCardClick}
      >
        <div className="m-home-job-top">
          {media}
          <div className="m-home-job-body">
            <div className="m-home-job-head">
              <div className="m-home-job-title">{title}</div>
              {isDryRun ? <span className="m-home-job-dry">空跑，不出光</span> : null}
            </div>
            <div className="m-home-job-machine" data-testid="home-run-machine">{machineLabel}</div>
            {subtitleParts.length > 0 ? <div className="m-home-job-sub">{subtitleParts.join(" · ")}</div> : null}
            {!stale && view.layerText ? <div className="m-home-job-layer">{view.layerText}</div> : null}
          </div>
        </div>
        <PercentReadout
          percent={view.percent}
          stale={stale}
          fallbackText="进度未知"
          etaText={stale ? staleEta : (view.percent === null ? view.elapsedText : view.remainingText)}
        />
        {!stale && view.percent !== null ? (
          <ProgressBar
            value={view.percent}
            status={view.paused ? "paused" : "active"}
            className="m-home-job-bar"
          />
        ) : null}
        {actions}
        {noteText ? <div className="m-home-job-note" role="status">{noteText}</div> : null}
      </section>
    );
  }

  return (
    <section
      className={`m-home-job${stale ? " is-stale" : ""}`}
      data-testid={isSingleRoot ? "home-run" : "home-run-card"}
      data-run-kind={framing ? "framing" : "job"}
      data-job-id={view.jobId || undefined}
      data-workflow-id={view.workflowId || undefined}
      data-material-tint={tint}
      onClick={handleCardClick}
    >
      {media}
      <div className="m-home-job-body">
        <div className="m-home-job-head">
          <div className="m-home-job-title">{title}</div>
          {isDryRun ? <span className="m-home-job-dry">空跑，不出光</span> : null}
        </div>
        {subtitleParts.length > 0 ? <div className="m-home-job-sub">{subtitleParts.join(" · ")}</div> : null}
        {!stale && view.layerText ? <div className="m-home-job-layer">{view.layerText}</div> : null}
        <PercentReadout
          percent={view.percent}
          stale={stale}
          fallbackText="进度未知"
          etaText={stale ? staleEta : (view.percent === null ? (view.phaseText || view.elapsedText) : view.remainingText)}
        />
        {!stale && view.percent !== null ? (
          <ProgressBar
            value={view.percent}
            status={view.paused ? "paused" : "active"}
            className="m-home-job-bar"
          />
        ) : null}
        {actions}
        {noteText ? <div className="m-home-job-note" role="status">{noteText}</div> : null}
      </div>
    </section>
  );
}

function ExternalCard({ item, run }) {
  const { external, machineName, sdPercent } = item;
  const openPanel = () => (run.openTask ? run.openTask() : run.open?.());
  const metrics = formatLiveMachineMetrics(external);
  const subParts = [machineName || external.target_key, external.sd_path].filter(Boolean);

  return (
    <section
      className="m-home-job"
      data-testid="home-run"
      data-run-kind="external"
      data-material-tint="neutral"
      onClick={(event) => {
        if (!isInteractiveTarget(event.target)) openPanel();
      }}
    >
      <RunMedia kind="external" compact={false} />
      <div className="m-home-job-body">
        <div className="m-home-job-head">
          <div className="m-home-job-title">{external.label_zh || "外部程序占用中"}</div>
        </div>
        {subParts.length > 0 ? <div className="m-home-job-sub">{subParts.join(" · ")}</div> : null}
        <PercentReadout
          percent={sdPercent}
          stale={false}
          fallbackText="外部控制中"
          etaText={metrics || "仅同步设备实时状态"}
        />
        {sdPercent !== null ? (
          <ProgressBar value={sdPercent} status="active" className="m-home-job-bar" />
        ) : null}
        <div className="m-home-job-acts">
          <Button size="big" variant="sec" data-testid="home-run-open" onClick={openPanel}>
            查看实时动态
          </Button>
        </div>
        {external.busy && sdPercent === null ? (
          <div className="m-home-job-note">其他设备正在控制此激光机，仅同步实时坐标、速度与出光功率。</div>
        ) : null}
      </div>
    </section>
  );
}

function SendingCard({ item, run }) {
  const { work, machineName, target, percent, stale } = item;
  const details = work ? workflowDetails(work.workflow) : null;
  const title = work?.name || "正在发送任务";
  const subParts = [details?.material || work?.material, details?.size, machineName || target].filter(Boolean);
  const tint = resolveHomeJobTint(work?.material || "");
  const openTarget = () => (run.openSend ? run.openSend() : run.open?.());

  return (
    <section
      className={`m-home-job${stale ? " is-stale" : ""}`}
      data-testid="home-run"
      data-run-kind="sending"
      data-material-tint={tint}
      onClick={(event) => {
        if (!isInteractiveTarget(event.target)) openTarget();
      }}
    >
      <RunMedia kind="sending" work={work} details={details} stale={stale} title={title} compact={false} />
      <div className="m-home-job-body">
        <div className="m-home-job-head">
          <div className="m-home-job-title">{title}</div>
          {run.dryRun ? <span className="m-home-job-dry">空跑，不出光</span> : null}
        </div>
        {subParts.length > 0 ? <div className="m-home-job-sub">{subParts.join(" · ")}</div> : null}
        <PercentReadout
          percent={percent}
          stale={stale}
          fallbackText="正在准备发送"
          etaText={stale ? (run.error || "机器可能仍在运行，请到现场确认") : "等待设备开始返回进度"}
        />
        {!stale ? (
          percent !== null
            ? <ProgressBar value={percent} status="active" className="m-home-job-bar" />
            : <ProgressBar indeterminate status="active" className="m-home-job-bar" />
        ) : null}
        <div className="m-home-job-acts">
          <Button size="big" variant="sec" data-testid="home-run-open" onClick={openTarget}>
            查看发送详情
          </Button>
        </div>
      </div>
    </section>
  );
}

function LostSendCard({ item, run }) {
  const { work, workflowId, machineName, target, notice } = item;
  const details = work ? workflowDetails(work.workflow) : null;
  const title = work?.name || "发送状态未知";
  const subParts = [details?.material || work?.material, details?.size, machineName || target].filter(Boolean);
  const openPanel = () => (run.openTask ? run.openTask() : run.open?.());

  return (
    <section
      className="m-home-job is-stale"
      data-testid="home-run"
      data-run-kind="lost-send"
      data-material-tint="neutral"
      onClick={(event) => {
        if (!isInteractiveTarget(event.target)) openPanel();
      }}
    >
      <RunMedia kind="lost-send" work={work} details={details} stale title={title} compact={false} />
      <div className="m-home-job-body">
        <div className="m-home-job-head">
          <div className="m-home-job-title">{title}</div>
        </div>
        {subParts.length > 0 ? <div className="m-home-job-sub">{subParts.join(" · ")}</div> : null}
        <PercentReadout percent={null} stale etaText={notice} />
        <div className="m-home-job-acts">
          {workflowId && run.send?.cancelJob ? (
            <Button
              size="big"
              className="m-home-job-stop"
              data-testid="home-run-cancel"
              icon={<Square />}
              onClick={() => run.send.cancelJob(workflowId)}
            >
              停下来
            </Button>
          ) : null}
          <Button size="big" variant="sec" data-testid="home-run-open" onClick={openPanel}>
            查看详情
          </Button>
        </div>
      </div>
    </section>
  );
}

/**
 * 首页“正在雕刻”大卡片区域：
 * - 单台任务用左右分栏大卡片（手机竖排图在上）；
 * - 多台同时刻用并排双列小卡片，超过两台自动换行，每台写清机器名和各自独立的“停下来”；
 * - 全部动作直接复用任务面板同一函数，不新增急停按钮、不显示假进度。
 */
export function HomeRunSection({ run, items, onNavigate }) {
  if (!run || !Array.isArray(items) || items.length === 0) return null;

  if (items.length === 1) {
    const single = items[0];
    return (
      <div className="m-home-run-wrap" data-testid="home-run-section">
        {single.kind === "job" ? (
          <JobCard item={single} run={run} compact={false} onNavigate={onNavigate} isSingleRoot />
        ) : single.kind === "external" ? (
          <ExternalCard item={single} run={run} />
        ) : single.kind === "sending" ? (
          <SendingCard item={single} run={run} />
        ) : (
          <LostSendCard item={single} run={run} />
        )}
      </div>
    );
  }

  return (
    <div className="m-home-run-wrap" data-testid="home-run-section">
      <div className="m-home-jobs-grid" data-testid="home-run">
        {items.map((item) => (
          <JobCard
            key={item.key}
            item={item}
            run={run}
            compact
            onNavigate={onNavigate}
            isSingleRoot={false}
          />
        ))}
      </div>
    </div>
  );
}
