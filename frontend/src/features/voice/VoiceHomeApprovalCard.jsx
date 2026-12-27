import React, { useCallback, useEffect, useRef, useState } from "react";
import { Button, CardBlock, Pill, Warn } from "../../ui/index.js";
import { JOB_WAKEUP_EVENT } from "../../api/client.js";
import { voiceApi } from "../../shared/voice/voiceApi.js";
import { showConfirm } from "../../ui/appDialog.js";
import "./voice-cards.css";

function notifyHomeApprovalChanged(action) {
  if (typeof window === "undefined" || typeof window.dispatchEvent !== "function") return;
  try {
    window.dispatchEvent(
      new CustomEvent(JOB_WAKEUP_EVENT, {
        detail: { reason: "home_approval", action, source: "voice-home-approval-card" },
      }),
    );
  } catch {
    // 非浏览器环境忽略
  }
}

const HOME_APPROVAL_STATUS_LABELS = {
  pending: "待批准",
  approved: "已批准",
  rejected: "已拒绝",
  cancelled: "已撤销",
  expired: "已过期",
  executed: "已执行",
  failed: "执行未完成",
};

const HOME_OUTCOME_PHASE_LABELS = {
  succeeded: "已执行",
  completed: "已执行",
  failed: "执行失败",
  unknown: "结果未确认",
  pending: "执行中",
};

export default function VoiceHomeApprovalCard({ active = true }) {
  const [items, setItems] = useState([]);
  const [busy, setBusy] = useState("");
  const [error, setError] = useState("");
  const [message, setMessage] = useState("");
  const mountedRef = useRef(true);
  const pollSeqRef = useRef(0);
  const inFlightRef = useRef(false);

  const refresh = useCallback(async (fromPoll = false) => {
    if (fromPoll && inFlightRef.current) return;
    const seq = ++pollSeqRef.current;
    inFlightRef.current = true;
    try {
      const data = await voiceApi.homeApprovals();
      if (!mountedRef.current || seq !== pollSeqRef.current) return;
      if (!Array.isArray(data.approvals) || typeof data.can_control !== "boolean") {
        throw new Error("家居审批安全状态不可验证");
      }
      setItems(data.approvals);
      setError("");
    } catch (e) {
      if (mountedRef.current && seq === pollSeqRef.current) {
        setError(e?.message || (fromPoll ? "审批列表不可用" : "无法读取家居审批"));
      }
    } finally {
      if (seq === pollSeqRef.current) inFlightRef.current = false;
    }
  }, []);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      pollSeqRef.current += 1;
      inFlightRef.current = false;
    };
  }, []);

  useEffect(() => {
    if (!active) return undefined;
    void refresh(false);
    const timer = setInterval(() => {
      if (!document.hidden) void refresh(true);
    }, 5000);
    const onApprovalWakeup = (event) => {
      if (event?.detail?.source === "voice-home-approval-card") return;
      void refresh(false);
    };
    window.addEventListener(JOB_WAKEUP_EVENT, onApprovalWakeup);
    window.addEventListener("moss:approval-executed", onApprovalWakeup);
    return () => {
      pollSeqRef.current += 1;
      inFlightRef.current = false;
      clearInterval(timer);
      window.removeEventListener(JOB_WAKEUP_EVENT, onApprovalWakeup);
      window.removeEventListener("moss:approval-executed", onApprovalWakeup);
    };
  }, [active, refresh]);

  const cancel = async (item) => {
    setBusy(item.approval_id);
    setError("");
    setMessage("");
    try {
      const result = await voiceApi.homeApprovalCancel({
        approval_id: item.approval_id, digest: item.digest, confirmed: true,
      });
      if (!["rejected", "expired"].includes(result.status)) throw new Error("撤销状态未确认");
      setMessage("家居审批已撤销；不会自动发送设备命令。");
      notifyHomeApprovalChanged("cancel");
      await refresh();
    } catch (e) { setError(e?.message || "撤销失败，请重新核对状态"); }
    finally { setBusy(""); }
  };

  const approve = async (item) => {
    if (!item.can_approve || !(await showConfirm(`批准 ${item.entity_id} 的 ${item.service}？\n参数：${JSON.stringify(item.parameters)}\n这将实际控制设备；结果未知时不会自动重发。`, { title: "批准家居动作？", tone: "warning", danger: true, confirmText: "批准执行一次" }))) return;
    setBusy(item.approval_id);
    setError("");
    setMessage("");
    try {
      const result = await voiceApi.homeApprovalApprove({ approval_id: item.approval_id, digest: item.digest, confirmed: true });
      setMessage(result.outcome?.message || "请检查家居审批结果。");
      notifyHomeApprovalChanged("approve");
      await refresh();
    } catch (e) {
      setError(e?.message || "执行结果未确认，请刷新记录；不要重复请求。");
      notifyHomeApprovalChanged("approve_error");
      await refresh();
    } finally {
      setBusy("");
    }
  };

  return (
    <CardBlock className="m-vc-stack" aria-label="HomeControl 独立审批收件箱">
      <div className="m-vc-between">
        <div className="m-vc-head">
          <h3>家居控制审批</h3>
          <p className="m-vc-muted" role="status">语音申请的家居动作在这里逐个批准；批准后会实际控制设备，结果未知时不会自动重发。不确定时请拒绝。</p>
        </div>
        <Button size="sm" variant="sec" disabled={Boolean(busy)} onClick={() => void refresh(false)}>刷新家居审批</Button>
      </div>
      {error && <Warn tone="error" role="alert">{error}</Warn>}
      {message && <p className="m-vc-ok" role="status">{message}</p>}
      {items.length === 0 ? (
        <p className="m-vc-muted">当前没有家居审批记录。</p>
      ) : (
        <ul className="m-vc-list" aria-label="家居审批列表">
          {items.map((item) => {
            const paramText = item.parameters && Object.keys(item.parameters).length > 0
              ? JSON.stringify(item.parameters)
              : "无附加参数";
            const statusTone = item.status === "pending" ? "warn" : item.status === "executed" || item.status === "approved" ? "ok" : "neutral";
            return (
              <li key={item.approval_id} className="m-vc-item">
                <div className="m-vc-row">
                  <strong className="m-mono">{item.entity_id}</strong>
                  <span className="m-vc-muted">{item.service}</span>
                  <Pill tone={statusTone} className="m-vc-pill-sm">{HOME_APPROVAL_STATUS_LABELS[item.status] || item.status}</Pill>
                  {item.stale && <Pill tone="warn" className="m-vc-pill-sm">白名单或凭据版本已变</Pill>}
                </div>
                <p className="m-vc-item-text">{item.summary}</p>
                <p className="m-vc-muted">动作参数：{paramText} · 来源：语音设备 …{item.device_suffix}</p>
                <p className="m-vc-muted">摘要：{item.digest.slice(0, 8)}… · 到期时间：{new Date(item.expires_at * 1000).toLocaleString("zh-CN")}</p>
                {item.outcome && (
                  <p className="m-vc-item-text">结果：{HOME_OUTCOME_PHASE_LABELS[item.outcome.phase] || item.outcome.phase || "未知"} · {item.outcome.message}</p>
                )}
                {(item.can_revoke || item.status === "pending") && (
                  <div className="m-vc-row">
                    {item.can_revoke && (
                      <Button size="sm" variant="sec" disabled={Boolean(busy)} onClick={() => cancel(item)}>
                        拒绝 / 撤销此请求
                      </Button>
                    )}
                    {item.status === "pending" && (
                      <Button
                        size="sm"
                        variant="pri"
                        disabled={Boolean(busy) || !item.can_approve}
                        title={item.can_approve ? "批准后实际执行一次" : "家居控制未开启、配置已变化或请求已失效"}
                        onClick={() => approve(item)}
                      >
                        批准执行一次
                      </Button>
                    )}
                  </div>
                )}
              </li>
            );
          })}
        </ul>
      )}
    </CardBlock>
  );
}
