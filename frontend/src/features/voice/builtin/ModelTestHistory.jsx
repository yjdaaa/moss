import React, { useEffect, useRef, useState } from "react";
import { aiProviderErrorMessage, fetchAiProviders, slotDisplayName } from "../../../shared/ai/aiProviders.js";
import { showConfirm } from "../../../ui/appDialog.js";
import { batchTargets, measureModel, subscribeTests, summarizeTests, testHistory, testLabels, testsCsv } from "../../../shared/ai/modelTestHistory.js";
import { exportFile } from "../../../shared/lib/saveFile.js";
import { voiceApi } from "../../../shared/voice/voiceApi.js";

export function ModelTestHistory({ disabled }) {
  const [{ rows, error }, setData] = useState(testHistory);
  const [running, setRunning] = useState(false);
  const [expanded, setExpanded] = useState(false);
  const [note, setNote] = useState("");
  const controller = useRef(null);
  useEffect(() => {
    const update = () => setData(testHistory());
    const unsubscribe = subscribeTests(update);
    window.addEventListener("storage", update);
    return () => {
      controller.current?.abort();
      unsubscribe();
      window.removeEventListener("storage", update);
    };
  }, []);

  const run = async () => {
    if (controller.current) return;
    const batch = new AbortController();
    controller.current = batch;
    setRunning(true);
    setNote("");
    try {
      const res = await fetchAiProviders({ signal: batch.signal });
      if (batch.signal.aborted) return;
      if (!res.ok || !res.data?.success) {
        setNote(aiProviderErrorMessage(res));
        return;
      }
      const snapshot = res.data.result;
      const targets = batchTargets(snapshot);
      if (!targets.length) {
        setNote("没有可测试的已绑定模型。");
        return;
      }
      const names = targets.map(t => slotDisplayName(t.slot) + " · " + t.provider.name + " · " + t.payload.model_id);
      const confirmed = await showConfirm([
        "以下用途各执行一次真实测试，可能计费。同一模型用于不同用途会分别测试。",
        ...names, "只测绑定的主模型，使用内置样例。不生成图片，不更改绑定。",
        ...(targets.some(t => t.slot === "voice_tts" && t.provider.protocol === "gpt_sovits")
          ? ["GPT-SoVITS 会将已配置的参考音频路径和原话发送给所选服务。"] : []),
      ].join("\n"), { title: "批量实测已绑定模型", confirmText: "开始测试", tone: "warning" });
      if (!confirmed || batch.signal.aborted) return;
      if (targets.some(t => t.slot === "voice_jev" && t.provider.protocol === "typesafe")) {
        await voiceApi.builtinModelsTest("jev_preconnect", {}).catch(() => setNote("预连未启动，继续按正常流程测试。"));
      }
      let passed = 0;
      for (const [i, target] of targets.entries()) {
        if (batch.signal.aborted) return;
        setNote(`正在测试 ${i+1}/${targets.length} · ${names[i]}`);
        const result = await measureModel(target.slot, target.payload, target.provider, "batch", batch.signal);
        if (result?.status === 409) {
          setNote("模型配置发生变化，已停止批量实测。请核对后重新开始。");
          return;
        }
        if (result?.ok && result.data?.success) passed++;
      }
      setNote(`批量实测完成，${passed}/${targets.length} 项通过。`);
    } catch (err) {
      setNote(err.message);
    } finally {
      if (batch.signal.aborted) setNote("已停止，保留已完成的结果。");
      controller.current = null;
      setRunning(false);
    }
  };

  const download = async () => {
    try {
      await exportFile(new Blob([testsCsv(rows)], { type: "text/csv;charset=utf-8" }), "MOSS-模型测试.csv", "模型测试明细");
    } catch (err) {
      setNote(err.message);
    }
  };

  return (
    <details className="voice-test-history" onToggle={event => setExpanded(event.currentTarget.open)}>
      <summary>模型测试统计 · {rows.length} 条{running && " · 测试中"}{error && " · 存储异常"}</summary>
      <div className="voice-test-toolbar">
        {running
          ? <button type="button" className="btn btn-ghost" onClick={() => controller.current?.abort()}>停止批量测试</button>
          : <button type="button" className="btn btn-ghost" disabled={disabled} onClick={run}>批量实测（可能计费）</button>}
        <button type="button" className="btn btn-ghost" disabled={!rows.length} onClick={download}>导出明细 CSV</button>
        <span className="voice-muted">本机保留最近 2000 条 · 耗时分布只统计成功记录，单位为毫秒</span>
      </div>
      {error && <div className="voice-hint voice-hint--warn" role="alert">{error}</div>}
      {note && <div className="voice-hint" role="status">{note}</div>}
      {expanded && rows.length > 0 && <div className="voice-table-wrap">
        <table className="voice-table">
          <thead><tr>{["用途", "供应商", "模型", "测试方式", "次数", "成功率", "中位数", "P95", "最近一次"].map(h => <th key={h}>{h}</th>)}</tr></thead>
          <tbody>{summarizeTests(rows).map(({ id, count, last, successes, median, p95 }) => (
            <tr key={id}>
              {testLabels(last).map((label, i) => <td key={i}>{label}</td>)}
              <td>{count}</td><td>{Math.round(successes / count * 1000) / 10}%</td>
              <td>{median ?? "—"}</td><td>{p95 ?? "—"}</td>
              <td title={new Date(last.at).toLocaleString()}>{last.ok ? "通过" : "失败"} · {last.ms}</td>
            </tr>
          ))}</tbody>
        </table>
      </div>}
    </details>
  );
}
