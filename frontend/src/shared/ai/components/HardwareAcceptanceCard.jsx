import React, { useEffect, useRef, useState } from "react";
import { Check as CheckIcon, Copy, RotateCcw } from "lucide-react";
import { Button, CardBlock, Check, Field, Group, Row, Sheet } from "../../../ui/index.js";
import { showAlert } from "../../../ui/appDialog.js";
import {
  HARDWARE_ACCEPTANCE_ITEMS,
  buildHardwareAcceptancePrompt,
  readHardwareAcceptanceChecks,
  summarizeHardwareAcceptance,
  writeHardwareAcceptanceChecks,
} from "../aiCenterState.js";

/**
 * 设置 → 高级 › AI 测试与验收 › 「实机验收清单」与复制验收提示语（r109 二期）：
 * - 在页内展示为一行可点入口，点开浮层按风险从低到高核对 6 项真机验收条目；
 * - 勾选状态保存在本机 `localStorage` 仅作备忘；
 * - 一键复制脱敏后的验收引导提示语，绝不含密钥、设备地址、串口号或本机绝对路径，也不发任何硬件指令。
 */
export function HardwareAcceptanceCard({ defaultOpen = false } = {}) {
  const [open, setOpen] = useState(Boolean(defaultOpen));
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
    <>
      <Group>
        <Row
          id="ai-hardware-acceptance"
          title="实机验收清单"
          subtitle="接真机或真实密钥后按顺序核验 6 项，勾选仅存本机备忘"
          value={(
            <span id="ai-hw-progress-pill" className={progress.allDone ? undefined : "m-advanced-alert"}>
              {progress.allDone ? `已核对 ${progress.total} 项` : `剩余 ${progress.remaining} / ${progress.total}`}
            </span>
          )}
          chevron
          onClick={() => setOpen(true)}
        />
      </Group>

      <Sheet
        headerLeft={null}
        open={open}
        onClose={() => setOpen(false)}
        size="md"
        title="实机验收清单"
        aria-label="实机验收清单"
        footer={(
          <div className="m-advanced-sheet-foot">
            <Button
              variant="pri"
              id="ai-hw-copy-pending"
              icon={copiedScope === "pending" ? <CheckIcon aria-hidden="true" /> : <Copy aria-hidden="true" />}
              onClick={() => void handleCopy("pending")}
            >
              {copiedScope === "pending"
                ? "已复制提示语"
                : progress.allDone
                  ? "复制全部验收提示语"
                  : `复制待验收提示语（${progress.remaining} 项）`}
            </Button>
            {!progress.allDone && progress.done > 0 ? (
              <Button
                variant="sec"
                id="ai-hw-copy-all"
                icon={copiedScope === "all" ? <CheckIcon aria-hidden="true" /> : <Copy aria-hidden="true" />}
                onClick={() => void handleCopy("all")}
              >
                {copiedScope === "all" ? "已复制全部" : "复制全部"}
              </Button>
            ) : null}
            {progress.done > 0 ? (
              <Button
                variant="sec"
                id="ai-hw-reset"
                icon={<RotateCcw aria-hidden="true" />}
                onClick={handleReset}
                title="清空全部实机验收勾选记录"
              >
                重置勾选
              </Button>
            ) : null}
          </div>
        )}
      >
        <div className="m-advanced-stack">
          <p className="m-advanced-note">
            软件与模拟测试已通过，以下 {progress.total} 项需接真机或真实密钥按顺序核验。勾选仅存本机备忘（改过代码需重验）；本清单不发任何硬件指令。
          </p>

          <Group id="ai-hw-list">
            {HARDWARE_ACCEPTANCE_ITEMS.map((item) => {
              const done = checks[item.id] === true;
              return (
                <CardBlock key={item.id} className={`m-advanced-hw-item${done ? " is-done" : ""}`}>
                  <Check
                    id={`ai-hw-check-${item.id}`}
                    checked={done}
                    onChange={(checked) => handleToggle(item.id, checked)}
                    label={(
                      <>
                        <span className="m-advanced-hw-stage">{item.stage}</span>
                        <span>{item.title}</span>
                      </>
                    )}
                    description={item.detail}
                  />
                </CardBlock>
              );
            })}
          </Group>

          <Group label="现场补充说明">
            <CardBlock>
              <Field
                id="ai-hw-note"
                value={note}
                maxLength={240}
                onChange={setNote}
                placeholder="可选，例如：只带了 3mm 椴木板；复制时会自动脱敏"
                aria-label="实机验收现场补充说明"
              />
            </CardBlock>
          </Group>
        </div>
      </Sheet>
    </>
  );
}

export default HardwareAcceptanceCard;
