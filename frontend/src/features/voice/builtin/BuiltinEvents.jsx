import React, { useState } from "react";
import { Download } from "lucide-react";
import { Button, Check, Chip, LogBox, Pill, Warn } from "../../../ui/index.js";
import { showAlert } from "../../../ui/appDialog.js";
import { voiceApi } from "../../../shared/voice/voiceApi.js";
import { VoiceGroup } from "../../../ui/VoiceLayout.jsx";
import {
  filterVoiceEvents,
  voiceEventDropNotices,
  voiceEventView,
  voiceErrorText,
  VOICE_EVENT_SOURCES,
  voiceEventSourceCounts,
} from "../../../shared/voice/voiceState.js";
import "./builtin.css";

const EVENTS_INITIAL_LIMIT = 30;
const EVENTS_PAGE_STEP = 50;
const pillTone = (tone) => (tone === "ok" || tone === "warn" || tone === "bad" ? tone : "neutral");

function BuiltinEventsInner({ builtin }) {
  const status = builtin?.status;
  const all = Array.isArray(status?.events) ? status.events : [];
  const [onlyProblems, setOnlyProblems] = useState(false);
  const [sourceFilter, setSourceFilter] = useState("all");
  const [visibleLimit, setVisibleLimit] = useState(EVENTS_INITIAL_LIMIT);
  const { exporting, notice, exportBundle } = useDiagnosticsExport();
  const filtered = filterVoiceEvents(all, onlyProblems, sourceFilter);
  const shown = filtered.slice(0, visibleLimit).map(voiceEventView);
  const remaining = Math.max(0, filtered.length - shown.length);
  const sourceCounts = voiceEventSourceCounts(all);
  const problems = all.filter((event) => event?.level === "warn" || event?.level === "error").length;
  const drops = voiceEventDropNotices(status?.events_dropped);
  const warnings = Array.isArray(status?.warnings) ? status.warnings : [];

  return (
    <VoiceGroup
      id="builtin-events"
      title="事件记录（小智 · 激光雕刻 · MOSS 软件）与诊断包"
      summary={all.length ? `${all.length} 条${problems ? ` · 错误/警告 ${problems} 条` : ""}` : "暂无"}
      defaultOpen
    >
      <div className="m-vb-stack" id="voice-builtin-events-card">
        <div className="m-vb-row">
          <div className="m-vb-row" role="group" aria-label="按来源筛选" id="voice-events-source-filter">
            {[["all", "全部", all.length, 0], ...Object.entries(VOICE_EVENT_SOURCES).map(([key, meta]) => [key, meta.label, sourceCounts[key].total, sourceCounts[key].problems])].map(([key, label, total, problemCount]) => (
              <Chip
                key={key}
                active={sourceFilter === key}
                onClick={() => {
                  setSourceFilter(key);
                  setVisibleLimit(EVENTS_INITIAL_LIMIT);
                }}
                id={`voice-events-source-${key}`}
              >
                {label} {total}{problemCount ? ` · 问题 ${problemCount}` : ""}
              </Chip>
            ))}
          </div>
          <Check
            id="voice-events-only-problems"
            checked={onlyProblems}
            onChange={(checked) => {
              setOnlyProblems(checked);
              setVisibleLimit(EVENTS_INITIAL_LIMIT);
            }}
            label="只看错误和警告"
          />
          <Button
            size="sm"
            variant="sec"
            busy={exporting}
            disabled={exporting}
            onClick={exportBundle}
            icon={<Download size={13} />}
            id="voice-diagnostics-export"
          >
            {exporting ? "正在导出…" : "导出诊断包"}
          </Button>
        </div>
        <p className="m-vb-muted">
          汇总小智（设备与对话）、激光雕刻机（握手、加工、报警、急停）和 MOSS 软件本身的事件，每条前面标明来源。只存在本机内存，服务停止或重启不清空，退出 MOSS 后清空。诊断包会去掉密钥、令牌、带账号密码的地址和 IP，不含录音与对话记忆。
        </p>
        {notice && <div className="m-vb-ok" id="voice-diagnostics-export-result">{notice}</div>}
        {warnings.map((warning) => <Warn key={warning}>{warning}</Warn>)}
        {drops.map((text) => <Warn key={text}>{text}</Warn>)}
        {shown.length === 0 ? (
          <p className="m-vb-muted" id="voice-events-empty">{onlyProblems ? "没有错误或警告。" : "暂无事件。"}{sourceFilter !== "all" ? `（只看“${VOICE_EVENT_SOURCES[sourceFilter].label}”）` : ""}</p>
        ) : (
          <ul className="m-vb-event-list" id="voice-builtin-events">
            {shown.map((view) => (
              <li key={view.key} className="m-vb-event m-voice-event" data-level={view.level} data-category={view.category} data-source={view.source}>
                <div className="m-vb-row">
                  <Pill className="m-vb-pill-sm m-voice-event-source">{view.sourceLabel}</Pill>
                  <Pill tone={pillTone(view.tone)} className="m-vb-pill-sm">{view.levelText}</Pill>
                  <Pill className="m-vb-pill-sm" title={view.cause || undefined}>{view.categoryLabel}</Pill>
                  <span className="m-vb-muted m-mono">{view.time}</span>
                </div>
                <div className="m-vb-event-text">{view.text}</div>
                {view.hint && <div className="m-vb-muted">怎么办：{view.hint}</div>}
                {view.detail && (
                  <details className="m-vb-fold">
                    <summary>技术细节</summary>
                    <div className="m-vb-fold-body">
                      <LogBox>{view.detail}</LogBox>
                    </div>
                  </details>
                )}
              </li>
            ))}
          </ul>
        )}
        {remaining > 0 && (
          <div className="m-vb-row" id="voice-events-more-bar">
            <Button
              size="sm"
              variant="sec"
              id="voice-events-show-more"
              onClick={() => setVisibleLimit((n) => n + EVENTS_PAGE_STEP)}
            >
              再显示 {Math.min(EVENTS_PAGE_STEP, remaining)} 条（还剩 {remaining} 条）
            </Button>
            {remaining > EVENTS_PAGE_STEP && (
              <Button
                size="sm"
                variant="sec"
                id="voice-events-show-all"
                onClick={() => setVisibleLimit(Number.MAX_SAFE_INTEGER)}
              >
                展开全部 {filtered.length} 条
              </Button>
            )}
          </div>
        )}
      </div>
    </VoiceGroup>
  );
}

export const BuiltinEvents = React.memo(
  BuiltinEventsInner,
  (prev, next) => prev.active === false && next.active === false,
);

export function useDiagnosticsExport() {
  const [exporting, setExporting] = useState(false);
  const [notice, setNotice] = useState("");
  const exportBundle = async () => {
    setExporting(true);
    setNotice("");
    try {
      const result = await voiceApi.diagnosticsExport();
      if (result?.saved) setNotice(`诊断包已保存：${result.file_name}（${result.events} 条事件，${Math.ceil((result.bytes || 0) / 1024)} KB）`);
    } catch (error) {
      await showAlert(voiceErrorText(error), { title: "导出诊断包失败", tone: "error" });
    } finally {
      setExporting(false);
    }
  };

  return { exporting, notice, exportBundle };
}
