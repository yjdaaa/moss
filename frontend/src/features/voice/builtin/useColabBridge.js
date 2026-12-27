// Colab T4 专属联动业务逻辑钩子（CLI 登录/启停/释放、参考音频、隧道解析、三项测试、笔记本导出）。
import { useEffect, useRef, useState } from "react";
import { showAlert } from "../../../ui/appDialog.js";
import { voiceApi } from "../../../shared/voice/voiceApi.js";
import { useVoiceDirty } from "../../../ui/VoiceLayout.jsx";
import {
  colabBridgeDefaultOpen,
  colabSavePayload,
  colabSettingsError,
  colabSettingsForm,
  parseColabPaste,
  savedNoteText,
  voiceErrorText,
} from "../../../shared/voice/voiceState.js";
import { restartEffect } from "./shared.js";

export function useColabBridge(builtin) {
  const colab = builtin.status?.local?.colab || {};
  const cli = colab.cli || {};
  const cliInstalled = Boolean(cli.installed);
  const cliLoggedIn = Boolean(cli.logged_in);
  const runnerState = cli.runner_state || "idle";
  const runnerBusy = runnerState === "starting";
  const keyConfigured = Boolean(colab.key_configured);
  const active = Boolean(colab.active);
  const baseline = colabSettingsForm(colab);
  const baselineSig = JSON.stringify({ ...baseline, keyConfigured });

  const [form, setForm] = useState(baseline);
  const [testing, setTesting] = useState(false);
  const [testResult, setTestResult] = useState(null);
  const [saveResult, setSaveResult] = useState(null);
  const [exporting, setExporting] = useState(false);
  const [cliBusy, setCliBusy] = useState("");
  const [authCode, setAuthCode] = useState("");
  const [showAuthInput, setShowAuthInput] = useState(false);
  const [openOverride, setOpenOverride] = useState(null);
  const open = openOverride ?? colabBridgeDefaultOpen(colab);
  const refAudioInputRef = useRef(null);

  const latestBaselineRef = useRef(baseline);
  useEffect(() => {
    latestBaselineRef.current = baseline;
  });
  useEffect(() => {
    setForm((prev) => ({ ...latestBaselineRef.current, api_key: prev.api_key || "" }));
  }, [baselineSig]);

  const hasLegacyModelOverride = Boolean(
    (colab.llm_model && colab.llm_model !== baseline.llm_model)
      || (colab.tts_model && colab.tts_model !== baseline.tts_model)
      || (colab.tts_voice && colab.tts_voice !== baseline.tts_voice),
  );
  const dirty =
    form.enabled !== baseline.enabled
    || form.url.trim() !== baseline.url.trim()
    || String(form.tts_speed).trim() !== String(baseline.tts_speed).trim()
    || Boolean(form.api_key.trim())
    || hasLegacyModelOverride;
  useVoiceDirty(dirty);
  const validationError = colabSettingsError(form, keyConfigured, cliLoggedIn);

  const updateField = (key, value) => {
    setForm((current) => ({ ...current, [key]: value }));
    setSaveResult(null);
  };

  const handleUrlChange = (raw) => {
    const parsed = parseColabPaste(raw);
    setForm((current) => ({ ...current, url: parsed.url, api_key: parsed.api_key || current.api_key }));
    setSaveResult(null);
    setTestResult(null);
  };

  const runCliAction = async (action, extra = {}, successNote = "") => {
    setCliBusy(action);
    setSaveResult(null);
    try {
      const next = await voiceApi.localSave({ colab_cli: { action, ...extra } });
      builtin.setStatus(next);
      setForm(colabSettingsForm(next?.local?.colab));
      if (action === "login_start") setShowAuthInput(true);
      else if (action === "login_complete") { setShowAuthInput(false); setAuthCode(""); }
      if (successNote) setSaveResult({ ok: true, text: successNote });
      return next;
    } catch (error) {
      setSaveResult({ ok: false, text: voiceErrorText(error) });
      return null;
    } finally {
      setCliBusy("");
    }
  };

  const commitColab = async (nextForm, noteTarget = "Colab T4 专属联动") => {
    const err = colabSettingsError(nextForm, keyConfigured, cliLoggedIn);
    if (err) { setSaveResult({ ok: false, text: err }); return false; }
    builtin.setBusy("local-save-colab");
    setSaveResult(null);
    try {
      const next = await voiceApi.localSave({ colab: colabSavePayload(nextForm) });
      builtin.setStatus(next);
      setForm(colabSettingsForm(next?.local?.colab));
      const nextCli = next?.local?.colab?.cli || {};
      const autoStarting = Boolean(nextForm.enabled && nextCli.runner_state === "starting");
      setSaveResult({
        ok: true,
        text: savedNoteText(
          noteTarget,
          autoStarting
            ? "已通过 Colab CLI 在后台自动分配云端 T4 并启动模型，就绪后自动接管"
            : `${nextForm.enabled ? "已接管大模型、看图与克隆合成" : "已关闭联动并恢复原配置"} · ${restartEffect(next)}`,
        ),
      });
      return true;
    } catch (error) {
      setSaveResult({ ok: false, text: `保存失败：${voiceErrorText(error)}` });
      return false;
    } finally {
      builtin.setBusy("");
    }
  };

  const handleToggleEnabled = async (checked) => {
    const nextForm = { ...form, enabled: checked };
    setSaveResult(null);
    if (!checked) {
      setForm(nextForm);
      if (baseline.enabled) await commitColab(nextForm, "关闭 Colab T4 联动");
      return;
    }
    const err = colabSettingsError(nextForm, keyConfigured, cliLoggedIn);
    if (err) {
      setForm((prev) => ({ ...prev, enabled: false }));
      setSaveResult({ ok: false, text: err });
      return;
    }
    setForm(nextForm);
    await commitColab(nextForm, "开启 Colab T4 联动");
  };

  const handlePickRefAudio = (e) => {
    const file = e.target.files?.[0];
    e.target.value = "";
    if (!file) return;
    if (file.size > 15 * 1024 * 1024) {
      setSaveResult({ ok: false, text: "参考音频文件不能超过 15 MB（建议裁剪为 3~8 秒干净 WAV 人声）" });
      return;
    }
    const reader = new FileReader();
    reader.onload = async () => {
      await runCliAction(
        "set_ref_audio",
        { file_name: file.name, wav_base64: String(reader.result || "") },
        `已保存参考音频（${file.name}），云端 T4 启动时将自动上传克隆`,
      );
    };
    reader.onerror = () => setSaveResult({ ok: false, text: "读取参考音频文件失败" });
    reader.readAsDataURL(file);
  };

  const handleTest = async () => {
    const err = colabSettingsError({ ...form, enabled: true }, keyConfigured, false);
    if (err) { setTestResult({ ok: false, text: err, audio: null }); return; }
    setTesting(true);
    setTestResult(null);
    try {
      const res = await voiceApi.builtinModelsTest("colab", { target: "all", ...colabSavePayload(form) });
      setTestResult({
        ok: Boolean(res?.ok),
        text: res?.detail || (res?.ok ? "联动测试通过" : "联动测试未通过"),
        audio: res?.audio_data_url || null,
      });
    } catch (error) {
      setTestResult({ ok: false, text: `测试失败：${voiceErrorText(error)}`, audio: null });
    } finally {
      setTesting(false);
    }
  };

  const handleExportNotebook = async () => {
    setExporting(true);
    try {
      const res = await voiceApi.colabExportNotebook();
      if (res?.saved) {
        setSaveResult({
          ok: true,
          text: `已导出 ${res.file_name || "moss-colab-t4.ipynb"}，上传到 Google Colab 选 T4 GPU 按顺序运行 3 个单元格即可。`,
        });
      }
    } catch (error) {
      await showAlert(voiceErrorText(error), { title: "导出 Colab 笔记本失败", tone: "error" });
    } finally {
      setExporting(false);
    }
  };

  return {
    cli,
    cliInstalled,
    cliLoggedIn,
    runnerState,
    runnerBusy,
    keyConfigured,
    active,
    form,
    dirty,
    validationError,
    testing,
    testResult,
    saveResult,
    setSaveResult,
    exporting,
    cliBusy,
    authCode,
    setAuthCode,
    showAuthInput,
    open,
    setOpenOverride,
    refAudioInputRef,
    refAudioConfigured: Boolean(cli.ref_audio_configured),
    refAudioName: cli.ref_audio_name || "",
    updateField,
    handleUrlChange,
    runCliAction,
    commitColab,
    handleToggleEnabled,
    handlePickRefAudio,
    handleTest,
    handleExportNotebook,
  };
}
