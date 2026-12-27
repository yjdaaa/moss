import React, { useEffect, useRef, useState } from "react";
import { Check, ClipboardCheck, Copy, RotateCcw } from "lucide-react";
import { showAlert } from "../../ui/appDialog.js";
import {
  HARDWARE_ACCEPTANCE_ITEMS,
  buildHardwareAcceptancePrompt,
  readHardwareAcceptanceChecks,
  summarizeHardwareAcceptance,
  writeHardwareAcceptanceChecks,
} from "../../shared/ai/aiCenterState.js";

/**
 * AI 中心 · AI 测试与验收 › 「待实机验收」清单与复制验收提示语（r109 二期）：
 * - 按风险从低到高列出待真机核验的关键项，勾选状态保存在本机 `localStorage` 仅作备忘；
 * - 一键复制脱敏后的验收引导提示语，绝不含密钥、设备地址、串口号或本机绝对路径，也不发任何硬件指令。
 */
export function HardwareAcceptanceCard() {
  const [checks, setChecks] = useState(() => readHardwareAcceptanceChecks());
  const [note, setNote] = useState("");
  const [copiedScope, setCopiedScope] = useState("");
  const copyTimerRef = useRef(null);

  useEffect(() => () => {
    if (copyTimerRef.current) clearTimeout(copyTimerRef.current);
  }, []);

  const progress = summarizeHardwareAcceptance(checks);

  const handleToggle = (id, checked) => {
    setChecks((prev) => {
      const next = { ...prev };
      if (checked) next[id] = true;
      else delete next[id];
      return writeHardwareAcceptanceChecks(next);
    });
  };

  const handleReset = () => {
    setChecks(writeHardwareAcceptanceChecks({}));
  };

  const handleCopy = async (scope) => {
    const prompt = buildHardwareAcceptancePrompt(checks, { scope, note });
    try {
      await navigator.clipboard.writeText(prompt);
      setCopiedScope(scope);
      if (copyTimerRef.current) clearTimeout(copyTimerRef.current);
      copyTimerRef.current = setTimeout(() => setCopiedScope(""), 2500);
    } catch {
      await showAlert("无法写入剪贴板，请检查系统剪贴板权限", { title: "复制失败", tone: "error" });
    }
  };

  return (
    <details className="ai-hw-card" id="ai-hardware-acceptance">
      <summary className="ai-hw-summary">
        <span className="ai-hw-summary-left">
          <ClipboardCheck size={14} aria-hidden="true" />
          <strong>待实机验收清单</strong>
          <span
            className={`ob-pill ob-pill--sm ${progress.allDone ? "ob-pill--ok" : "ob-pill--warn"}`}
            id="ai-hw-progress-pill"
          >
            {progress.allDone ? `已核对 ${progress.total} 项` : `剩余 ${progress.remaining} / ${progress.total}`}
          </span>
        </span>
        <span className="ai-hw-summary-hint">勾选备忘 · 复制实机验收提示语</span>
      </summary>

      <div className="ai-hw-body">
        <p className="wb-hint ai-hw-lead">
          软件与模拟测试已通过，以下项需接真机或真实密钥按顺序核验。勾选仅存本机备忘（改过代码需重验）；本清单不发任何硬件指令。
        </p>

        <ul className="ai-hw-list" id="ai-hw-list">
          {HARDWARE_ACCEPTANCE_ITEMS.map((item) => {
            const done = checks[item.id] === true;
            return (
              <li key={item.id} className={`ai-hw-item${done ? " is-done" : ""}`}>
                <label className="ai-hw-check-label">
                  <input
                    type="checkbox"
                    id={`ai-hw-check-${item.id}`}
                    checked={done}
                    onChange={(event) => handleToggle(item.id, event.target.checked)}
                  />
                  <span className="ai-hw-item-text">
                    <span className="ai-hw-item-head">
                      <span className="ai-hw-stage">{item.stage}</span>
                      <strong>{item.title}</strong>
                    </span>
                    <span className="ai-hw-detail">{item.detail}</span>
                  </span>
                </label>
              </li>
            );
          })}
        </ul>

        <div className="ai-hw-footer">
          <input
            type="text"
            id="ai-hw-note"
            className="ai-hw-note-input"
            value={note}
            maxLength={240}
            onChange={(event) => setNote(event.target.value)}
            placeholder="现场补充说明（可选，例如：只带了 3mm 椴木板；复制时会自动脱敏）"
            aria-label="实机验收现场补充说明"
          />
          <div className="ai-hw-actions">
            <button
              type="button"
              id="ai-hw-copy-pending"
              className="btn btn-primary"
              onClick={() => void handleCopy("pending")}
            >
              {copiedScope === "pending" ? <Check size={13} aria-hidden="true" /> : <Copy size={13} aria-hidden="true" />}
              <span>
                {copiedScope === "pending"
                  ? "已复制提示语"
                  : progress.allDone
                    ? "复制全部验收提示语"
                    : `复制待验收提示语（${progress.remaining} 项）`}
              </span>
            </button>
            {!progress.allDone && progress.done > 0 ? (
              <button
                type="button"
                id="ai-hw-copy-all"
                className="btn btn-ghost"
                onClick={() => void handleCopy("all")}
              >
                {copiedScope === "all" ? <Check size={13} aria-hidden="true" /> : <Copy size={13} aria-hidden="true" />}
                <span>{copiedScope === "all" ? "已复制全部" : "复制全部"}</span>
              </button>
            ) : null}
            {progress.done > 0 ? (
              <button
                type="button"
                id="ai-hw-reset"
                className="btn btn-ghost"
                onClick={handleReset}
                title="清空全部实机验收勾选记录"
              >
                <RotateCcw size={13} aria-hidden="true" />
                <span>重置勾选</span>
              </button>
            ) : null}
          </div>
        </div>
      </div>
    </details>
  );
}

export default HardwareAcceptanceCard;
