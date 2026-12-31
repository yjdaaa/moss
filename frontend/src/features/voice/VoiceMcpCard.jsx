import React, { useEffect, useRef, useState } from "react";
import { ChevronRight, Plus, Save, X, RefreshCw, Trash2 } from "lucide-react";
import { Button, Check, Field, LinkButton, Pill, Warn } from "../../ui/index.js";
import { voiceApi } from "../../shared/voice/voiceApi.js";
import { savedNoteText, voiceErrorText, VOICE_POLL_MS } from "../../shared/voice/voiceState.js";
import { showConfirm } from "../../ui/appDialog.js";
import { VoiceGroup, useVoiceSurfaceVisible } from "../../ui/VoiceLayout.jsx";
import { MCP_POLICIES, mcpForm, mcpFormError, mcpSavePayload, mcpConfirmation, mcpConnectionText } from "./voiceMcpState.js";
import "./voice-cards.css";
import "./builtin/builtin.css";

const time = (seconds) => (seconds ? new Date(seconds * 1000).toLocaleString("zh-CN", { hour12: false }) : "未调用");
const AUDIT = {
  external_mcp_config_changed: "配置更新",
  external_tool_requested: "开始调用",
  external_tool_completed: "调用返回",
  external_tool_denied: "调用被拒绝",
  approval_created: "生成审批",
  approval_approved: "已批准",
  approval_executed: "消费授权",
  approval_expired: "审批已过期",
  approval_rejected: "已拒绝",
  approval_failed: "执行未完成",
};

export function VoiceMcpCard({ defaultOpen = true, active = true }) {
  const [status, setStatus] = useState(null);
  const [retry, setRetry] = useState(0);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [editing, setEditing] = useState(null);
  const [form, setForm] = useState(null);
  const [note, setNote] = useState("");
  const alive = useRef(true);
  const busyRef = useRef(false);
  const epoch = useRef(0);
  const surfaceVisible = useVoiceSurfaceVisible();
  const pollActive = Boolean(active && surfaceVisible);

  useEffect(() => {
    alive.current = true;
    return () => { alive.current = false; };
  }, []);

  useEffect(() => {
    let cancelled = false;
    let timer;
    const poll = async (fromTimer = false) => {
      if (fromTimer && (!pollActive || document.hidden)) {
        if (!cancelled && pollActive) timer = setTimeout(() => void poll(true), VOICE_POLL_MS);
        return;
      }
      const version = epoch.current;
      try {
        if (!busyRef.current) {
          const next = await voiceApi.mcpStatus();
          if (!cancelled && version === epoch.current) { setStatus(next); setError(""); }
        }
      } catch (e) { if (!cancelled && version === epoch.current) setError(voiceErrorText(e)); }
      if (!cancelled && pollActive) timer = setTimeout(() => void poll(true), VOICE_POLL_MS);
    };
    if (pollActive || !status) void poll(false);
    return () => { cancelled = true; clearTimeout(timer); };
  }, [pollActive, retry]); // eslint-disable-line react-hooks/exhaustive-deps

  const act = async (work) => {
    if (busyRef.current) return false;
    setBusy(true); busyRef.current = true; epoch.current += 1;
    try { const next = await work(); if (alive.current) { setStatus(next); setError(""); } return true; }
    catch (e) { if (alive.current) setError(voiceErrorText(e)); return false; }
    finally { epoch.current += 1; busyRef.current = false; if (alive.current) setBusy(false); }
  };

  const edit = (record) => {
    const initial = mcpForm(record);
    setEditing({ name: record?.config.name || "", revision: status.revision, pristine: JSON.stringify(initial) });
    setForm(initial);
  };
  const change = (key, value) => setForm((old) => ({ ...old, [key]: value }));
  const credential = (index, key, value) => setForm((old) => ({
    ...old,
    credentials: old.credentials.map((item, i) => (
      i === index ? { ...item, [key]: value, ...(key === "key" ? { saved: false, reference: "" } : {}) } : item
    )),
  }));

  const save = async () => {
    if (!form || mcpFormError(form)) return;
    if (!(await showConfirm(mcpConfirmation(form), { title: "保存第三方 MCP？", tone: "warning", confirmText: "保存此服务" }))) return;
    const payload = mcpSavePayload(form, editing.revision);
    if (await act(() => voiceApi.mcpSave(payload))) {
      setNote(savedNoteText(`服务 ${form.name}`, form.enabled ? "开始连接" : "未启用，不会启动"));
      setForm(null);
      setEditing(null);
    }
  };

  const policy = async (record, tool, value) => {
    const next = mcpForm(record);
    next.policies[tool.original] = value;
    const effectNote = record.config.enabled
      ? next.type === "stdio"
        ? "此服务旧审批将失效，服务会重新连接，本机程序会重启。"
        : "此服务旧审批将失效，服务会重新连接。"
      : "服务当前已停用，修改将在重新启用后生效。";
    const message = value === "allow"
      ? `把 ${tool.name} 设为免批准？仅在你确认服务可信且工具只读时使用；服务可能谎报能力。${effectNote}`
      : `把 ${tool.name} 设为“${MCP_POLICIES[value]}”？${effectNote}`;
    if (!(await showConfirm(message, { title: "修改工具权限？", tone: "warning", confirmText: "修改工具权限" }))) return;
    await act(() => voiceApi.mcpSave(mcpSavePayload(next, status.revision)));
  };

  const remove = async (record) => {
    if (!(await showConfirm(`移除 ${record.config.name}？连接会停止，配置和当前凭据会删除，未执行的审批失效。`, { title: "移除服务？", danger: true, confirmText: "移除" }))) return;
    await act(() => voiceApi.mcpDelete(record.config.name, status.revision, true));
  };

  const reconnect = async (name) => {
    if (!(await showConfirm("重新连接此服务？本机程序可能重新启动；上一次工具操作不会重新执行。", { title: "重新连接？", confirmText: "重新连接" }))) return;
    await act(() => voiceApi.mcpReconnect(name, true));
  };

  const servers = Array.isArray(status?.servers) ? status.servers.filter((item) => item?.config) : [];
  const connections = Array.isArray(status?.connections) ? status.connections : [];
  const audit = Array.isArray(status?.audit) ? status.audit : [];
  const maxServers = Number.isInteger(status?.max_servers) ? status.max_servers : 8;
  const formChanged = Boolean(form && editing && JSON.stringify(form) !== editing.pristine);
  if (!status) return error
    ? <Warn tone="error" role="alert" action={<LinkButton onClick={() => setRetry((n) => n + 1)}>重试</LinkButton>}>读取外部工具失败 · {error}</Warn>
    : <p role="status">正在读取外部工具…</p>;
  const summary = servers.length ? `${servers.length} 个服务 · ${servers.filter((item) => item.config.enabled).length} 个启用` : "未添加";

  return (
    <VoiceGroup id="mcp" title="第三方 MCP 工具" summary={summary} dirty={formChanged} defaultOpen={defaultOpen || servers.some((item) => item.config.enabled)}>
      <div id="voice-mcp-card" className="m-vc-stack">
        <p className="m-vc-muted">
          连接 MOSS 之外独立运行的外部工具服务，可随时添加或移除（与「MOSS 内置工具」不同）。服务默认停用，工具默认每次审批；密钥请填在下方凭据栏，勿写进地址或参数。
        </p>
        {error && <Warn tone="error" role="alert">{error}</Warn>}
        {status?.last_error && <Warn>{status.last_error}</Warn>}
        <div className="m-vc-row">
          <Button
            size="sm"
            variant="sec"
            icon={<Plus size={14} />}
            disabled={busy || Boolean(form) || servers.length >= maxServers}
            onClick={() => { setNote(""); edit(null); }}
            id="voice-mcp-add"
          >
            添加服务
          </Button>
          <span className="m-vc-muted">最多 8 个服务、64 个工具。</span>
          {note && <span className="m-vc-ok" role="status">✓ {note}</span>}
        </div>

        {form && (
          <div className="m-vc-panel" id="voice-mcp-form">
            <h3 className="m-vc-subhead">{editing.name ? `编辑 ${editing.name}` : "添加第三方服务"}</h3>
            <div className="m-vc-grid2">
              <Field
                id="voice-mcp-name"
                label="服务名（英文、数字、横线或下划线）"
                value={form.name}
                disabled={Boolean(editing.name) || busy}
                onChange={(val) => change("name", val)}
              />
              <div className="m-vc-field-group">
                <label htmlFor="voice-mcp-type" className="m-vc-field-label">连接方式</label>
                <select
                  id="voice-mcp-type"
                  className="m-vc-select"
                  value={form.type}
                  disabled={busy}
                  onChange={(e) => setForm((old) => ({ ...old, type: e.target.value, credentials: [], policies: {} }))}
                >
                  <option value="streamable_http">网络服务（Streamable HTTP）</option>
                  <option value="stdio">本机程序（stdio）</option>
                </select>
              </div>
            </div>
            {form.type === "stdio" ? (
              <>
                <Field
                  id="voice-mcp-command"
                  label="程序路径（不拼接参数）"
                  inputClassName="m-mono"
                  value={form.command}
                  onChange={(val) => change("command", val)}
                />
                <Field
                  id="voice-mcp-args"
                  type="textarea"
                  rows={3}
                  label="启动参数（用 JSON 数组列出每个参数）"
                  inputClassName="m-mono"
                  value={form.args}
                  onChange={(val) => change("args", val)}
                />
              </>
            ) : (
              <Field
                id="voice-mcp-url"
                label="MCP 地址"
                inputClassName="m-mono"
                autoComplete="off"
                value={form.url}
                onChange={(val) => change("url", val)}
              />
            )}
            <Check
              id="voice-mcp-enabled"
              checked={form.enabled}
              onChange={(checked) => change("enabled", checked)}
              label="保存后启用此服务"
            />

            <h4 className="m-vc-field-label">{form.type === "stdio" ? "环境变量凭据" : "请求头凭据"}</h4>
            {form.credentials.map((item, index) => (
              <div className="m-vc-cred-row" key={index}>
                <Field
                  label={form.type === "stdio" ? "环境变量名" : "请求头名（小写）"}
                  inputClassName="m-mono"
                  value={item.key}
                  aria-label={`凭据名称 ${index + 1}`}
                  onChange={(val) => credential(index, "key", val)}
                />
                <Field
                  type="password"
                  label={item.saved ? "已保存；留空不变" : "凭据值"}
                  value={item.value}
                  autoComplete="new-password"
                  aria-label={`凭据值 ${index + 1}`}
                  onChange={(val) => credential(index, "value", val)}
                />
                <Button size="sm" variant="sec" disabled={busy} onClick={() => change("credentials", form.credentials.filter((_, i) => i !== index))}>
                  移除此凭据
                </Button>
              </div>
            ))}
            <div>
              <Button
                size="sm"
                variant="sec"
                disabled={busy || form.credentials.length >= 32}
                onClick={() => change("credentials", [...form.credentials, { key: "", value: "", saved: false, reference: "" }])}
                id="voice-mcp-add-secret"
              >
                添加凭据
              </Button>
            </div>
            {mcpFormError(form) && <Warn>{mcpFormError(form)}</Warn>}
            <div className="m-vc-row">
              <Button size="sm" variant="pri" disabled={busy || Boolean(mcpFormError(form))} onClick={save} id="voice-mcp-save" icon={<Save size={14} />}>
                保存此服务
              </Button>
              <Button size="sm" variant="sec" disabled={busy} onClick={() => { setForm(null); setEditing(null); }} icon={<X size={14} />}>
                取消
              </Button>
            </div>
          </div>
        )}

        {servers.length === 0 && <p className="m-vc-muted">尚未添加第三方 MCP 服务。</p>}

        {servers.map((record) => {
          const config = record.config;
          const connection = connections.find((view) => view.name === config.name);
          const isConnected = connection?.state === "connected" || Boolean(connection?.connected);
          const pillTone = !config.enabled ? "neutral" : isConnected ? "ok" : "warn";
          return (
            <div className="m-vc-section" key={config.name} id={`voice-mcp-server-${config.name}`}>
              <div className="m-vc-between">
                <div className="m-vc-row">
                  <h3 className="m-vc-subhead">{config.name}</h3>
                  <Pill tone={pillTone} className="m-vc-pill-sm">
                    {config.enabled ? mcpConnectionText(connection) : "已停用"}
                  </Pill>
                </div>
                <div className="m-vc-row">
                  <Button size="sm" variant="sec" disabled={busy || Boolean(form)} onClick={() => { setNote(""); edit(record); }}>
                    编辑设置
                  </Button>
                  <Button size="sm" variant="sec" disabled={busy || !config.enabled} onClick={() => reconnect(config.name)} icon={<RefreshCw size={13} />}>
                    重新连接
                  </Button>
                  <Button size="sm" variant="ghost" disabled={busy} onClick={() => remove(record)} icon={<Trash2 size={13} />}>
                    移除
                  </Button>
                </div>
              </div>
              <p className="m-vc-muted">
                {config.transport?.type === "stdio" ? "本机程序" : "Streamable HTTP"} · 连接成功 {connection?.connections || 0} 次
                {connection?.retry_seconds ? ` · ${connection.retry_seconds} 秒退避重连` : ""}
              </p>
              {connection?.last_error && <Warn>{connection.last_error}</Warn>}
              {Array.isArray(connection?.tools) && connection.tools.length > 0 && (
                <div className="m-vc-tool-list" role="list" aria-label={`${config.name} 工具列表`}>
                  {connection.tools.map((tool) => {
                    const savedPolicy = Object.hasOwn(MCP_POLICIES, config.policies?.[tool.original]) ? config.policies[tool.original] : "ask";
                    return (
                      <div className="m-vc-tool-item" role="listitem" key={tool.name}>
                        <div className="m-vc-tool-main">
                          <div className="m-vc-tool-name m-mono">{tool.name}</div>
                          {tool.description && <div className="m-vc-muted">{tool.description}</div>}
                          {tool.blocked_reason && <div className="m-vc-bad">{tool.blocked_reason}</div>}
                          <div className="m-vc-tool-meta m-num">
                            调用 {tool.stats.calls} 次 · 失败 {tool.stats.failures} 次 · 最近 {time(tool.stats.last_call_at)}
                          </div>
                        </div>
                        <div className="m-vc-tool-ctrl">
                          <select
                            className="m-vc-select"
                            value={savedPolicy}
                            disabled={busy || Boolean(form)}
                            aria-label={`${tool.name} 权限`}
                            onChange={(e) => policy(record, tool, e.target.value)}
                          >
                            {Object.entries(MCP_POLICIES).map(([k, label]) => (
                              <option value={k} key={k}>{label}</option>
                            ))}
                          </select>
                          {!config.enabled && <div className="m-vc-muted">服务已停用</div>}
                        </div>
                      </div>
                    );
                  })}
                </div>
              )}
            </div>
          );
        })}

        {audit.length > 0 && (
          <details className="m-vc-fold m-vc-fold-flat">
            <summary>
              <ChevronRight size={15} className="m-vc-fold-chev" aria-hidden="true" />
              <span>最近审批与审计（最多 50 条）</span>
            </summary>
            <div className="m-vc-fold-body">
              <div className="m-vc-tool-list" role="list" aria-label="最近审批与审计">
                {audit.map((entry, index) => (
                  <div className="m-vc-audit-item" role="listitem" key={index}>
                    <div className="m-vc-between">
                      <b>{AUDIT[entry.action] || entry.action}</b>
                      <span className="m-vc-muted m-num">{time(entry.at)}</span>
                    </div>
                    <div className="m-vc-muted">
                      <span className="m-mono">{entry.target}</span>
                      {" · "}
                      {entry.result === "ok" ? "已记录" : entry.result === "denied" ? "已拒绝" : "未完成"}
                      {entry.detail?.reason ? ` · ${entry.detail.reason}` : ""}
                    </div>
                  </div>
                ))}
              </div>
            </div>
          </details>
        )}
      </div>
    </VoiceGroup>
  );
}
