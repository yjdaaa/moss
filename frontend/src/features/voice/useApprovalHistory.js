import { useCallback, useEffect, useRef, useState } from "react";
import { getJson } from "../../api/client.js";
import { VOICE_POLL_MS, voiceErrorText } from "../../shared/voice/voiceState.js";

export function useApprovalHistory(active, approvalCount) {
  const [approvals, setApprovals] = useState([]);
  // n68：列表上限与读取失败原因（失败时保留上次列表并明确提示，不悄悄显示旧数据）
  const [approvalsMeta, setApprovalsMeta] = useState({ limit: 0, error: "" });
  const mounted = useRef(true);
  const approvalsSeqRef = useRef(0);
  const approvalsInFlightRef = useRef(false);
  const refreshApprovals = useCallback(async ({ fromPoll = false } = {}) => {
    if (fromPoll && approvalsInFlightRef.current) return;
    const seq = ++approvalsSeqRef.current;
    approvalsInFlightRef.current = true;
    let res;
    try {
      res = await getJson("/v1/approvals?status=all");
    } catch (error) {
      if (mounted.current && seq === approvalsSeqRef.current) {
        setApprovalsMeta((meta) => ({ ...meta, error: voiceErrorText(error) }));
      }
      return;
    } finally {
      if (seq === approvalsSeqRef.current) approvalsInFlightRef.current = false;
    }
    if (!mounted.current || seq !== approvalsSeqRef.current) return;
    if (res?.ok && res.data?.success) {
      setApprovals(Array.isArray(res.data.result?.approvals) ? res.data.result.approvals : []);
      setApprovalsMeta({ limit: Number(res.data.result?.limit) || 0, error: "" });
    } else {
      const result = res?.data?.result;
      const code = res?.data?.detail?.error_code;
      const reason = typeof result === "string" && result
        ? result
        : code
          ? `错误码 ${code}`
          : res?.status
            ? `后端返回 HTTP ${res.status}`
            : "没有收到具体原因";
      setApprovalsMeta((meta) => ({ ...meta, error: reason }));
    }
  }, []);

  useEffect(() => {
    mounted.current = true;
    if (!active) return;
    void refreshApprovals();
    const poll = () => {
      if (!document.hidden) void refreshApprovals({ fromPoll: true });
    };
    const timer = setInterval(poll, VOICE_POLL_MS);
    document.addEventListener("visibilitychange", poll);
    return () => {
      mounted.current = false;
      approvalsSeqRef.current += 1;
      approvalsInFlightRef.current = false;
      clearInterval(timer);
      document.removeEventListener("visibilitychange", poll);
    };
  }, [active, approvalCount, refreshApprovals]);

  return { approvals, approvalsMeta, refreshApprovals };
}
