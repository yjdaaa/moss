import React, { useEffect, useState, useRef } from "react";
import { ChevronRight } from "lucide-react";
import { Button, CardBlock, Check, Field, Group, LinkButton, Warn } from "../../ui/index.js";
import { voiceApi } from "../../shared/voice/voiceApi.js";
import { showConfirm } from "../../ui/appDialog.js";
import { speakerCalibrationView } from "../../shared/voice/voiceState.js";
import { VOICE_MEMORY_CHANGED_EVENT, gotoMemoryCard } from "./voiceContextState.js";
import { gotoVoiceGroup, useVoiceDirty } from "../../ui/VoiceLayout.jsx";
import "./voice-cards.css";

const MEMORY_POLL_MS = 8000;

export function useSpeaker({ active = true }) {
  const [data, setData] = useState(null);
  const [error, setError] = useState("");
  const [pollError, setPollError] = useState("");
  const [busy, setBusy] = useState(false);
  const [name, setName] = useState("");
  const [session, setSession] = useState("");
  const [drafts, setDrafts] = useState({});
  useVoiceDirty(Object.keys(drafts).length > 0);
  const [memoryOn, setMemoryOn] = useState(null);
  const epoch = useRef(0);
  const mutating = useRef(false);

  useEffect(() => {
    if (!active) return undefined;
    let live = true;
    const load = async () => {
      if (document.hidden) return;
      try {
        const next = await voiceApi.contextManage({ action: "status" });
        if (live) setMemoryOn(typeof next?.retrieval === "boolean" && typeof next?.extraction === "boolean" ? next.retrieval && next.extraction : null);
      } catch {
        if (live) setMemoryOn(null);
      }
    };
    void load();
    const timer = setInterval(load, MEMORY_POLL_MS);
    window.addEventListener(VOICE_MEMORY_CHANGED_EVENT, load);
    return () => {
      live = false;
      clearInterval(timer);
      window.removeEventListener(VOICE_MEMORY_CHANGED_EVENT, load);
    };
  }, [active]);

  useEffect(() => {
    if (!active) return undefined;
    let live = true;
    let pending = false;
    const poll = async () => {
      if (pending || mutating.current || document.hidden) return;
      pending = true;
      const started = epoch.current;
      try {
        const next = await voiceApi.speakerManage({ action: "status" });
        if (live && started === epoch.current) {
          setData(next);
          setPollError("");
        }
      } catch (e) {
        if (live && started === epoch.current) setPollError(e.message);
      } finally {
        pending = false;
      }
    };
    void poll();
    const timer = setInterval(poll, 2000);
    return () => {
      live = false;
      clearInterval(timer);
    };
  }, [active]);

  const act = async (input) => {
    if (mutating.current) return false;
    mutating.current = true;
    epoch.current += 1;
    setBusy(true);
    try {
      setData(await voiceApi.speakerManage(input));
      setError("");
      return true;
    } catch (e) {
      setError(e.message);
      return false;
    } finally {
      epoch.current += 1;
      mutating.current = false;
      setBusy(false);
    }
  };

  useEffect(() => {
    if (!session || !Array.isArray(data?.sessions)) return;
    if (data.sessions.some((row) => JSON.stringify([row.device_id, row.session_id]) === session)) return;
    let prevDeviceId = "";
    try {
      prevDeviceId = JSON.parse(session)?.[0] || "";
    } catch {
      prevDeviceId = "";
    }
    const reconnected = prevDeviceId ? data.sessions.find((row) => row.device_id === prevDeviceId) : null;
    setSession(reconnected ? JSON.stringify([reconnected.device_id, reconnected.session_id]) : "");
  }, [data?.sessions, session]);

  const calibration = speakerCalibrationView(data);
  const memoryOff = memoryOn === false;
  const needMemory = memoryOff && !data?.personal_memory_enabled;
  const enrolledCount = Array.isArray(data?.speakers) ? data.speakers.length : 0;
  const needSecondPerson = enrolledCount < 2 && calibration.state === "none";
  const selectedSession = () => data?.sessions?.find((row) => JSON.stringify([row.device_id, row.session_id]) === session);
  const activeTarget = selectedSession();

  const beginTest = async (row) => {
    const target = selectedSession();
    if (!target) return;
    if (!(await showConfirm(`接下来90秒内，请“${row.name}”对这台设备再说三段2～10秒的测试句（换不同的话）。只生成测试向量用于计算阈值，不保存原始音频，算完即丢弃。`, { title: "录测试音", confirmText: "开始录" }))) return;
    await act({ action: "begin_test", id: row.id, device_id: target.device_id, session_id: target.session_id, confirmed: true });
  };
  const calibrate = async () => {
    if (!(await showConfirm("用刚录的测试音计算识别阈值并自检：有人被认成别人、或本人认对不到三分之二都不会通过。通过后才可以开启按人记忆。声纹始终不能代替任何设备审批。", { title: "计算阈值", confirmText: "计算" }))) return;
    await act({ action: "calibrate", confirmed: true });
  };
  const begin = async () => {
    const target = data?.sessions?.find((row) => JSON.stringify([row.device_id, row.session_id]) === session);
    if (!target) return;
    if (!(await showConfirm("接下来90秒内，这台设备说出的三段2～10秒语音将生成声纹向量并存入本机数据库。原始音频不保存。请仅让登记人说话；这不会开启身份识别或获得设备控制权限。", { title: "同意采集声纹？", confirmText: "开始登记" }))) return;
    await act({ action: "begin", name: name.trim(), device_id: target.device_id, session_id: target.session_id, confirmed: true });
  };

  return {
    data, error, pollError, busy, name, setName, session, setSession, drafts, setDrafts, act,
    calibration, memoryOff, needMemory, needSecondPerson, activeTarget, beginTest, calibrate, begin,
  };
}

export default function VoiceSpeakerCard({ active = true }) {
  const {
    data, error, pollError, busy, name, setName, session, setSession, drafts, setDrafts, act,
    calibration, memoryOff, needMemory, needSecondPerson, activeTarget, beginTest, calibrate, begin,
  } = useSpeaker({ active });

  const calibrating = calibration.ready && !name.trim();
  return (
    <section className="m-vc-card" data-speaker-card="true">
      <Group>
        <CardBlock className="m-vc-stack">
          <div className="m-vc-head">
            <h2 className="m-vc-subhead">声纹登记</h2>
            <p className="m-vc-muted" id="voice-speaker-prereq">
              声纹只用来区分是谁在说话，不能授权加工或家居动作；开启“按人记忆”需先打开“让小智记住我的习惯”、登记 2 人以上并标定。
            </p>
          </div>
          <details className="m-vc-fold m-vc-fold-flat">
            <summary>
              <ChevronRight size={15} className="m-vc-fold-chev" aria-hidden="true" />
              <span>了解更多</span>
            </summary>
            <div className="m-vc-fold-body">
              <p className="m-vc-muted">
                开启前还需在“模型 → 本地模型”下载 CampPlus 声纹模型。每人说三段不同句子，避开多人同时说话与噪声；删除声纹会一并删除其个人摘要，开启前不会生效。
              </p>
            </div>
          </details>
          {typeof data?.personal_memory_enabled !== "boolean" ? (
            <p role="status">{data == null && !pollError ? "正在读取声纹设置…" : "按人记忆状态未知"}</p>
          ) : needMemory ? (
            <Warn
              id="voice-speaker-memory-needed"
              role="status"
              action={<Button size="sm" variant="sec" id="voice-speaker-goto-memory" onClick={gotoMemoryCard}>去「记忆」打开</Button>}
            >
              “让小智记住我的习惯”还没打开，按人记忆暂时没法用。
            </Warn>
          ) : (
            <Check
              checked={data.personal_memory_enabled}
              disabled={busy || !data?.recognition_enabled}
              onChange={async (enabled) => {
                if (enabled && !(await showConfirm("开启后只按当前句识别到的人读取或总结个人记忆；未知身份不回退到共享设备摘要。总结会使用当前大模型，云模型会收到筛选后的对话文字。声纹不能代替任何设备审批。", { title: "开启按人记忆？", confirmText: "开启" }))) return;
                await act({ action: "personal_mode", enabled, confirmed: true });
              }}
              label={`按人使用对话记忆${data?.recognition_enabled ? "" : "（先登记 2 人并标定后才能开）"}`}
            />
          )}
          {memoryOff && data?.personal_memory_enabled && (
            <Warn
              id="voice-speaker-memory-off-note"
              role="status"
              action={<Button size="sm" variant="sec" onClick={gotoMemoryCard}>去「记忆」打开</Button>}
            >
              “让小智记住我的习惯”现在是关的：个人偏好和习惯不会按人记。
            </Warn>
          )}
          {data?.warning && (
            <Warn
              role="status"
              action={(String(data.warning).includes("模型") || String(data.warning).includes("下载")) ? (
                <LinkButton onClick={() => gotoVoiceGroup("models", "local-models", "voice-local-group-speaker")}>
                  去下载声纹模型
                </LinkButton>
              ) : null}
            >
              {data.warning}
            </Warn>
          )}
          {error && <Warn tone="error" role="alert">{error}</Warn>}
          {pollError && <Warn tone="error" role="alert">状态刷新失败：{pollError}</Warn>}
        </CardBlock>
      </Group>

      <Group label="登记新成员">
        <CardBlock className="m-vc-stack">
          <div className="m-vc-grid2">
            <Field
              label="姓名"
              value={name}
              maxLength={64}
              disabled={busy || data?.enrollment?.active}
              onChange={setName}
            />
            <div className="m-vc-field-group">
              <label htmlFor="voice-speaker-session" className="m-vc-field-label">采集设备</label>
              <select
                id="voice-speaker-session"
                className="m-vc-select"
                value={session}
                onChange={(e) => setSession(e.target.value)}
                disabled={busy || data?.enrollment?.active}
              >
                <option value="">选择当前会话</option>
                {data?.sessions?.map((row) => {
                  const devName = String(row.name || "").trim();
                  return (
                    <option key={JSON.stringify([row.device_id, row.session_id])} value={JSON.stringify([row.device_id, row.session_id])}>
                      {devName ? `${devName} (${row.device_id})` : row.device_id}
                    </option>
                  );
                })}
              </select>
            </div>
          </div>
          <div className="m-vc-row">
            <Button variant={calibrating ? "sec" : "pri"} disabled={busy || !activeTarget || !name.trim() || data?.enrollment?.active} onClick={begin}>
              开始三段登记
            </Button>
            {data?.enrollment?.active && (
              <Button variant="sec" disabled={busy} onClick={() => act({ action: "cancel" })}>
                取消并丢弃片段
              </Button>
            )}
          </div>
          <p className="m-vc-muted" role="status">
            {data?.enrollment?.message || "正在加载"}{data?.enrollment?.active && data.enrollment.collected != null && ` · ${data.enrollment.collected}/3`}{data?.enrollment?.processing ? " · 计算中" : ""}
          </p>
        </CardBlock>
      </Group>

      {!data ? null : needSecondPerson ? (
        <p className="m-vc-muted" id="voice-speaker-calibration-note">登记两个人以上后才需要标定。</p>
      ) : (
        <Group label="简易标定（开启身份识别前必须完成）" id="voice-speaker-calibration">
          <CardBlock className="m-vc-stack">
            <p className="m-vc-item-text" role="status">{calibration.status}</p>
            <p className="m-vc-muted">步骤：至少登记 2 人 → 选上方设备，为每人点“录测试音”各说三段新句子 → 点“计算阈值并自检”。增删或重新登记后需重新标定。</p>
            <div className="m-vc-row">
              <Button variant={calibrating ? "pri" : "sec"} disabled={busy || !calibration.ready || data?.enrollment?.active} onClick={calibrate} title={calibration.blocked || "计算阈值并自检"}>
                计算阈值并自检
              </Button>
              {calibration.state !== "none" && (
                <Button
                  variant="sec"
                  disabled={busy}
                  onClick={async () => {
                    if (await showConfirm("清除标定后身份识别与按人记忆立即停用，需要重新标定。", { title: "清除标定", danger: true, confirmText: "清除" })) {
                      await act({ action: "reset_calibration", confirmed: true });
                    }
                  }}
                >
                  清除标定
                </Button>
              )}
              {calibration.blocked && <span className="m-vc-muted">{calibration.blocked}</span>}
            </div>
          </CardBlock>
        </Group>
      )}

      {data?.speakers?.map((row) => (
        <Group key={row.id} label={row.name}>
          <CardBlock className="m-vc-stack">
            {!needSecondPerson && (
              <div className="m-vc-between">
                <span className="m-vc-muted">标定测试音{calibration.counts[row.id] > 0 && ` ${calibration.counts[row.id]}/3`}</span>
                <Button size="sm" variant="sec" disabled={busy || !activeTarget || data?.enrollment?.active} onClick={() => beginTest(row)}>
                  录测试音
                </Button>
              </div>
            )}
            <Field
              type="textarea"
              label="个人摘要"
              rows={3}
              maxLength={1500}
              value={drafts[row.id]?.text ?? row.memory_summary ?? ""}
              disabled={busy}
              onChange={(val) => setDrafts((old) => ({ ...old, [row.id]: { text: val, revision: old[row.id]?.revision ?? row.memory_revision } }))}
            />
            {drafts[row.id] && drafts[row.id].revision !== row.memory_revision && (
              <Warn role="status">个人摘要已被其他操作更新。你的草稿仍保留；请核对后重新编辑。</Warn>
            )}
            <div className="m-vc-row">
              <Button
                size="sm"
                variant="sec"
                disabled={busy || !drafts[row.id]}
                onClick={async () => {
                  const draft = drafts[row.id];
                  if (await act({ action: "save_memory", id: row.id, revision: draft.revision, summary: draft.text })) {
                    setDrafts((old) => { const next = { ...old }; delete next[row.id]; return next; });
                  }
                }}
              >
                保存个人摘要
              </Button>
              {drafts[row.id] && (
                <Button
                  size="sm"
                  variant="sec"
                  disabled={busy}
                  onClick={() => setDrafts((old) => { const next = { ...old }; delete next[row.id]; return next; })}
                >
                  丢弃草稿并加载最新摘要
                </Button>
              )}
              <Button
                size="sm"
                variant="ghost"
                disabled={busy}
                onClick={async () => {
                  if (await showConfirm(`删除“${row.name}”的声纹及个人记忆？`, { title: "删除声纹", danger: true, confirmText: "删除" })) {
                    if (await act({ action: "delete", id: row.id, revision: row.revision, confirmed: true })) {
                      setDrafts((old) => { const next = { ...old }; delete next[row.id]; return next; });
                    }
                  }
                }}
              >
                删除声纹和记忆
              </Button>
            </div>
          </CardBlock>
        </Group>
      ))}
    </section>
  );
}
