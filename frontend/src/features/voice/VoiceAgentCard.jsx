import React, { useEffect, useRef, useState } from "react";
import { Square } from "lucide-react";
import { Button, Check, Field, LinkButton, Warn } from "../../ui/index.js";
import { VOICE_STRICT_CHANGED_EVENT, voiceApi } from "../../shared/voice/voiceApi.js";
import { agentErrorText, agentMode, agentView, formDirty, savedNoteText } from "../../shared/voice/voiceState.js";
import { showConfirm } from "../../ui/appDialog.js";
import { SaveBar, VoiceGroup, useVoiceSurfaceVisible } from "../../ui/VoiceLayout.jsx";
import { agentPlatformCopy } from "../../shared/lib/platform.js";
import { AgentModePicker } from "./AgentModePicker.jsx";
import "./voice-cards.css";

function formSettings(data) {
  return Object.fromEntries(Object.keys(EMPTY).map((key) => [key, data?.settings?.[key] ?? EMPTY[key]]));
}

const EMPTY = { enabled: false, workspace: "", codex_executable: "", claude_executable: "" };

export function shouldSyncAgentFormOnPoll({
  pollEpoch = 0,
  currentEpoch = 0,
  loaded,
  saving,
  saved,
  config,
}) {
  if (pollEpoch < currentEpoch) return false;
  if (!loaded) return true;
  if (saving) return false;
  return !formDirty(saved, config);
}

export default function VoiceAgentCard({ active = true, strictEnabled = undefined, onEnableStrict } = {}) {
  const [saved, setSaved] = useState(EMPTY);
  const [config, setConfig] = useState(EMPTY);
  const [info, setInfo] = useState({});
  const [loaded, setLoaded] = useState(false);
  const [saving, setSaving] = useState(false);
  const [stopping, setStopping] = useState("");
  const [loadError, setLoadError] = useState("");
  const [result, setResult] = useState(null);
  const epochRef = useRef(0);
  const loadedRef = useRef(false);
  const savingRef = useRef(false);
  const savedRef = useRef(EMPTY);
  const configRef = useRef(EMPTY);
  loadedRef.current = loaded;
  savingRef.current = saving;
  savedRef.current = saved;
  configRef.current = config;

  const busy = saving || Boolean(stopping);
  const dirty = loaded && formDirty(saved, config);

  const apply = (data) => {
    epochRef.current += 1;
    const next = formSettings(data);
    savedRef.current = next;
    configRef.current = next;
    loadedRef.current = true;
    setSaved(next);
    setConfig(next);
    setInfo(data || {});
    setLoaded(true);
  };
  const applyPoll = (data, pollEpoch = epochRef.current) => {
    if (pollEpoch < epochRef.current) return;
    const next = formSettings(data);
    setInfo(data || {});
    if (
      shouldSyncAgentFormOnPoll({
        pollEpoch,
        currentEpoch: epochRef.current,
        loaded: loadedRef.current,
        saving: savingRef.current,
        saved: savedRef.current,
        config: configRef.current,
      })
    ) {
      savedRef.current = next;
      configRef.current = next;
      loadedRef.current = true;
      setSaved(next);
      setConfig(next);
      setLoaded(true);
    }
  };
  const mountedRef = useRef(true);
  const pollSeqRef = useRef(0);
  const pollInFlightRef = useRef(false);
  useEffect(() => {
    mountedRef.current = true;
    const pollEpoch = epochRef.current;
    const seq = ++pollSeqRef.current;
    pollInFlightRef.current = true;
    voiceApi.agentStatus()
      .then((data) => {
        if (mountedRef.current && seq === pollSeqRef.current) applyPoll(data, pollEpoch);
      })
      .catch((e) => {
        if (mountedRef.current && seq === pollSeqRef.current && pollEpoch === epochRef.current) {
          setLoadError(e.message || "读取 Agent 配置失败");
        }
      })
      .finally(() => {
        if (seq === pollSeqRef.current) pollInFlightRef.current = false;
      });
    return () => {
      mountedRef.current = false;
      pollSeqRef.current += 1;
      pollInFlightRef.current = false;
    };
  }, []);

  const refresh = async (fromPoll = false) => {
    if (fromPoll && pollInFlightRef.current) return;
    const pollEpoch = epochRef.current;
    const seq = ++pollSeqRef.current;
    pollInFlightRef.current = true;
    try {
      const data = await voiceApi.agentStatus();
      if (!mountedRef.current || seq !== pollSeqRef.current || pollEpoch < epochRef.current) return;
      applyPoll(data, pollEpoch);
      setLoadError("");
    } catch (e) {
      if (mountedRef.current && seq === pollSeqRef.current && pollEpoch === epochRef.current) {
        setLoadError(e.message || "读取 Agent 配置失败");
      }
    } finally {
      if (seq === pollSeqRef.current) pollInFlightRef.current = false;
    }
  };

  const surfaceVisible = useVoiceSurfaceVisible();
  const pollActive = Boolean(active && surfaceVisible);
  const refreshRef = useRef(refresh);
  useEffect(() => { refreshRef.current = refresh; });
  useEffect(() => {
    if (!pollActive) return undefined;
    if (loadedRef.current && !document.hidden) void refreshRef.current(true);
    const timer = setInterval(() => {
      if (!document.hidden) void refreshRef.current(true);
    }, 5000);
    const onVisibility = () => {
      if (!document.hidden) void refreshRef.current(true);
    };
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      clearInterval(timer);
      document.removeEventListener("visibilitychange", onVisibility);
    };
  }, [pollActive]);

  const change = (name, value) => {
    epochRef.current += 1;
    setConfig((current) => {
      const next = { ...current, [name]: value };
      configRef.current = next;
      return next;
    });
    setResult(null);
  };

  const saveMode = async (input) => {
    epochRef.current += 1;
    savingRef.current = true;
    setSaving(true);
    setResult(null);
    try {
      const response = await voiceApi.agentSave(input);
      if (response?.settings?.permission_mode !== input.permission_mode) throw new Error("未能确认权限模式");
      setInfo(response);
    } catch (e) {
      setResult({ ok: false, text: `保存权限模式失败：${e.message || "请重试"}` });
    } finally {
      epochRef.current += 1;
      savingRef.current = false;
      setSaving(false);
    }
  };

  const save = async () => {
    epochRef.current += 1;
    savingRef.current = true;
    setSaving(true);
    try {
      const response = await voiceApi.agentSave({ ...config });
      apply(response);
      const effect = config.enabled
        ? `小智可以发起本机 Agent 任务 · ${agentMode(response.settings?.permission_mode).label}`
        : "已停止提供 Agent 工具";
      setResult({ ok: true, text: savedNoteText("Agent 设置", effect) });
    } catch (e) {
      setResult({ ok: false, text: `保存失败：${e.message || "保存 Agent 配置失败"}` });
    } finally {
      savingRef.current = false;
      setSaving(false);
    }
  };

  const stop = async (run) => {
    const ok = await showConfirm("停止这条 Agent 任务？正在运行的进程会被一起结束，已经写进工作目录的改动不会撤销。", {
      title: "停止 Agent 任务", tone: "warning", danger: true, confirmText: "停止任务",
    });
    if (!ok) return;
    epochRef.current += 1;
    setStopping(run.id);
    setResult(null);
    try {
      const response = await voiceApi.agentStop(run.id);
      applyPoll(response, epochRef.current);
      setResult(response && response.stopped === false
        ? { ok: false, text: "这条任务已经结束了，没有可停止的进程" }
        : { ok: true, text: "已请求停止；任务状态会更新为“已停止”" });
    } catch (e) {
      setResult({ ok: false, text: `停止失败：${e.message || "停止 Agent 任务失败"}` });
    } finally {
      setStopping("");
    }
  };

  useEffect(() => {
    const onStrictChanged = (event) => {
      if (typeof event?.detail?.enabled !== "boolean") return;
      const nextEnabled = event.detail.enabled;
      setInfo((prev) => ({ ...(prev || {}), strict_mode: nextEnabled }));
      if (loadedRef.current) void refreshRef.current(true);
    };
    window.addEventListener(VOICE_STRICT_CHANGED_EVENT, onStrictChanged);
    return () => window.removeEventListener(VOICE_STRICT_CHANGED_EVENT, onStrictChanged);
  }, []);

  const effectiveStrict = typeof strictEnabled === "boolean" ? strictEnabled : Boolean(info.strict_mode);
  const view = agentView({ ...info, strict_mode: effectiveStrict, configured: saved.enabled });
  const platformCopy = agentPlatformCopy();
  const detected = info?.detected && typeof info.detected === "object" ? info.detected : {};
  const hasCodex = Boolean(config.codex_executable.trim() || detected.codex_executable);
  const hasClaude = Boolean(config.claude_executable.trim() || detected.claude_executable);
  const blocked = config.enabled && !config.workspace.trim()
    ? "开启前必须填写工作目录"
    : config.enabled && !hasCodex && !hasClaude
      ? "开启前至少要填一个 CLI 路径（本机暂未自动检测到）"
      : "";

  if (!loaded) return loadError
    ? <Warn tone="error" role="alert" action={<LinkButton onClick={() => refresh()}>重试</LinkButton>}>读取本机代理失败 · {loadError}</Warn>
    : <p role="status">正在读取本机代理…</p>;
  return (
    <VoiceGroup
      id="agent"
      defaultOpen={saved.enabled}
      title="Claude Code / Codex"
      label="本机编程代理"
      summary={loadError ? "读取失败" : view.summary}
      tone={view.summary === "可用" ? "ok" : undefined}
      dirty={dirty}
    >
      <p className="m-vc-muted">
        让小智调用本机官方 Codex / Claude Code 在指定工作目录里写代码。默认关闭，命令行程序（CLI）路径留空会自动检测。
      </p>
      {!platformCopy.sandboxSupported && (
        <Warn role="note">当前系统暂未启用本机 Agent 进程树沙箱，发起任务会按安全策略拒绝运行。</Warn>
      )}
      <Warn>CLI 仍可能读取工作目录外的文件，请指定专用工作目录，切勿指向 MOSS 数据或密钥目录。</Warn>
      {loadError && <Warn tone="error" role="alert">{loadError}</Warn>}
      {saved.enabled && !effectiveStrict && (
        <Warn
          role="alert"
          action={<LinkButton id="voice-agent-enable-strict" onClick={onEnableStrict}>去开启严格模式</LinkButton>}
        >
          严格模式当前未开启，Agent 不会运行。
        </Warn>
      )}

      <div className="m-vc-stack">
        <Check
          id="voice-agent-enabled"
          checked={Boolean(config.enabled)}
          disabled={busy}
          onChange={(checked) => change("enabled", checked)}
          label="允许小智发起任务"
        />
        <AgentModePicker mode={info.settings?.permission_mode} disabled={busy} onSave={saveMode} />
        {[
          ["workspace", "专用工作目录", platformCopy.workspacePlaceholder],
          ["codex_executable", platformCopy.codexLabel, platformCopy.codexPlaceholder],
          ["claude_executable", platformCopy.claudeLabel, platformCopy.claudePlaceholder],
        ].map(([name, label, hint]) => {
          const autoPath = name !== "workspace" ? detected[name] : "";
          const manualValue = String(config[name] || "").trim();
          return (
            <details className="m-agent-path" key={name}>
              <summary>{name === "workspace" ? "工作目录" : name === "codex_executable" ? "Codex 程序位置" : "Claude Code 程序位置"}
                <span className="m-vc-muted"> · {manualValue ? (name === "workspace" ? manualValue : "已手动指定") : autoPath ? "已自动找到" : "未设置"}</span>
              </summary>
              <Field
                label={label}
                inputClassName="m-mono"
                value={config[name] || ""}
                placeholder={hint}
                disabled={busy}
                autoComplete="off"
                onChange={(val) => change(name, val)}
              />
              {autoPath && !manualValue && (
                <small className="m-vc-muted m-mono">已自动读取本机路径：{autoPath}</small>
              )}
              {autoPath && manualValue && manualValue !== autoPath && (
                <div className="m-vc-row">
                  <small className="m-vc-muted">本机已检测到 <span className="m-mono">{autoPath}</span></small>
                  <LinkButton disabled={busy} onClick={() => change(name, "")}>改用自动读取</LinkButton>
                </div>
              )}
            </details>
          );
        })}
      </div>

      {saved.enabled && (view.providers.length > 0 ? (
        <ul className="m-vc-list" aria-label="CLI 可用情况">
          {view.providers.map((provider) => (
            <li key={provider.name} className={provider.ready ? "m-vc-ok" : "m-vc-bad"}>
              {provider.name}：{provider.text}
            </li>
          ))}
        </ul>
      ) : (
        <p className="m-vc-muted">本机暂未检测到已安装的 CLI，请安装官方 Codex / Claude Code 或手动填写路径。</p>
      ))}

      <SaveBar id="voice-agent-save" target="Agent 设置" dirty={dirty} busy={busy} saving={saving} blocked={blocked} result={result} onSave={save} />

      <h3 className="m-vc-subhead">最近任务记录</h3>
      {view.runs.length === 0 ? (
        <p className="m-vc-muted">暂无执行记录。</p>
      ) : (
        <div className="m-vc-stack">
          {view.runs.map((item) => (
            <article key={item.id} className="m-vc-item">
              <div className="m-vc-between">
                <div>
                  <strong>{item.provider === "codex" ? "Codex" : "Claude Code"}</strong>
                  <span className="m-vc-muted"> · {agentMode(item.permission_mode).label} · {item.statusText} · {item.workspace_name || "未知工作区"}</span>
                </div>
                {item.stoppable && (
                  <Button size="sm" variant="sec" disabled={busy} icon={<Square size={12} />} onClick={() => stop(item)}>
                    {stopping === item.id ? "停止中…" : "停止"}
                  </Button>
                )}
              </div>
              <p className="m-vc-muted">{item.detail ? String(item.detail).slice(0, 400) : "无结果"}</p>
              {item.error_code && item.error_code !== "agent_stopped" && (
                <p className="m-vc-bad">{agentErrorText(item.error_code)}</p>
              )}
            </article>
          ))}
        </div>
      )}
    </VoiceGroup>
  );
}
