import React, { useEffect, useRef } from "react";
import {
  Check as CheckIcon,
  ChevronRight,
  Copy,
  Download,
  FlaskConical,
  Loader2,
  Play,
  RefreshCw,
  Square,
  Trash2,
  Volume2,
} from "lucide-react";
import { Button, Check, Field, IconButton, Warn } from "../../../ui/index.js";
import { showConfirm } from "../../../ui/appDialog.js";
import { SaveBar } from "../../../ui/VoiceLayout.jsx";
import { useColabBridge } from "./useColabBridge.js";
import "./builtinModels.css";

const confirmDanger = (message, title, confirmText) =>
  showConfirm(message, { title, tone: "warning", danger: true, defaultFocus: "cancel", confirmText });

export function ColabBridgeSection({ builtin }) {
  const { busy } = builtin;
  const c = useColabBridge(builtin);
  const detailsRef = useRef(null);
  const { setOpenOverride } = c;

  useEffect(() => {
    const el = detailsRef.current;
    if (!el) return undefined;
    const onReveal = () => setOpenOverride(true);
    el.addEventListener("moss:details-reveal", onReveal);
    return () => el.removeEventListener("moss:details-reveal", onReveal);
  }, [setOpenOverride]);

  const summary = c.cli.runner_error
    ? { tone: "bad", text: `拉起失败：${c.cli.runner_error}` }
    : c.dirty && c.validationError
      ? { tone: "bad", text: c.validationError }
      : c.active
        ? { tone: "", text: "已开启 · 接管中" }
        : c.runnerBusy
          ? { tone: "warn", text: "正在自动拉起 Colab T4…" }
          : c.form.enabled
            ? { tone: "warn", text: c.cliLoggedIn ? "待自动连接云端 T4" : "待登录 Colab CLI 或填地址" }
            : { tone: "", text: "未开启" };

  return (
    <details
      ref={detailsRef}
      className="m-vm-details m-vm-fold-row"
      id="voice-local-colab-bridge"
      open={c.open}
      onToggle={(e) => setOpenOverride(e.currentTarget.open)}
    >
      <summary className="m-vm-fold-summary">
        <span className="m-vm-fold-title">Colab 联动</span>
        <span
          className={`m-vm-fold-val${summary.tone ? ` is-${summary.tone}` : ""}`}
          id="voice-colab-state-pill"
          title={summary.text}
        >
          {summary.text}
        </span>
        {c.dirty ? <span className="m-vm-fold-dirty" data-voice-dirty="true">未保存</span> : null}
        <ChevronRight size={14} className="m-vm-details-chev" aria-hidden="true" />
      </summary>

      <div className="m-vm-details-body">
        <div className="m-vm-field-head">
          <p className="m-vm-muted m-vm-grow">
            临时接管大模型、看图和克隆声，关闭即恢复原配置。
          </p>
          <Button
            variant="sec"
            size="sm"
            icon={<Download size={13} aria-hidden="true" />}
            busy={c.exporting}
            onClick={() => void c.handleExportNotebook()}
            disabled={Boolean(busy || c.exporting || c.cliBusy)}
            id="voice-colab-export-ipynb"
          >
            {c.exporting ? "导出中…" : "导出 Colab 笔记本（.ipynb）"}
          </Button>
        </div>

        <div className="m-vm-subpanel" id="voice-colab-cli-bar">
          <div className="m-vm-field-head">
            <span id="voice-colab-cli-status" className="m-vm-grow">
              <b>Colab CLI：</b>
              {!c.cliInstalled
                ? "未安装（点右侧一键安装，或点右上角导出笔记本到浏览器手动运行）"
                : c.cliLoggedIn
                  ? `已登录${c.cli.account_hint ? `（${c.cli.account_hint}）` : ""} · 打开下方开关自动拉起云端 T4`
                  : "未登录（点右侧完成 Google 授权，或下方手动填隧道地址）"}
            </span>
            <div className="m-vm-actions">
              {!c.cliInstalled ? (
                <Button
                  variant="pri"
                  size="sm"
                  icon={<Download size={13} aria-hidden="true" />}
                  disabled={Boolean(busy || c.cliBusy)}
                  onClick={async () => {
                    const ok = await showConfirm(
                      "将调用本机 uv 或 Python pip 从 PyPI 联网下载并安装外部命令行工具包 google-colab-cli（安装到当前用户目录，不修改系统 Python）。\n\n如果不想在本机安装外部 CLI，也可以点取消，改用右上角「导出 Colab 笔记本（.ipynb）」在浏览器手动运行。",
                      { title: "确认安装外部 Colab CLI 工具", tone: "warning", confirmText: "联网安装", cancelText: "取消" },
                    );
                    if (!ok) return;
                    await c.runCliAction("install", {}, "已安装 Colab CLI！请接着点击「登录 Colab CLI」完成 Google 授权。");
                  }}
                  id="voice-colab-cli-install"
                >
                  {c.cliBusy === "install" ? "正在安装 Colab CLI…" : "一键安装 Colab CLI"}
                </Button>
              ) : !c.cliLoggedIn ? (
                <Button
                  variant="pri"
                  size="sm"
                  disabled={Boolean(busy || c.cliBusy)}
                  onClick={() => void c.runCliAction("login_start", {}, "已在浏览器打开 Google 授权页，请复制授权码粘贴到下方完成登录")}
                  id="voice-colab-cli-login"
                >
                  {c.cliBusy === "login_start" ? "正在打开授权页…" : "登录 Colab CLI"}
                </Button>
              ) : (
                <>
                  <Button
                    variant="sec"
                    size="sm"
                    icon={<Play size={13} aria-hidden="true" />}
                    disabled={Boolean(busy || c.cliBusy || c.runnerBusy)}
                    onClick={async () => {
                      if (c.active && !(await confirmDanger("重新拉起会中断当前云端 T4 会话并重新部署，期间对话里用到 Colab 的大模型、看图与克隆合成会暂时不可用。", "重新拉起云端 T4？", "中断并重新拉起"))) return;
                      await c.runCliAction("start_session", {}, "已在后台启动 Colab T4 极速并发部署，请稍候…");
                    }}
                    id="voice-colab-cli-start"
                  >
                    {c.runnerBusy ? "云端 T4 启动中…" : c.active ? "重新拉起云端 T4" : "一键拉起云端 T4"}
                  </Button>
                  {(c.runnerBusy || c.active || c.runnerState === "running") ? (
                    <Button
                      variant="ghost"
                      size="sm"
                      icon={<Square size={13} aria-hidden="true" />}
                      disabled={Boolean(busy || c.cliBusy)}
                      onClick={async () => {
                        if (!(await confirmDanger("将结束云端 T4 会话，Colab 联动期间的大模型、看图与克隆合成会立即不可用，要再用需重新拉起。", "释放云端 T4？", "释放 T4"))) return;
                        await c.runCliAction("stop_session", {}, "已释放云端 Colab T4 会话");
                      }}
                      id="voice-colab-cli-stop"
                    >
                      释放云端 T4
                    </Button>
                  ) : null}
                  <Button
                    variant="ghost"
                    size="sm"
                    disabled={Boolean(busy || c.cliBusy || c.runnerBusy)}
                    onClick={async () => {
                      if (!(await confirmDanger("将删除本机保存的 Colab 登录凭据，并中止正在进行的拉起；之后要重新做 Google 授权，才能拉起或释放云端 T4。", "退出 Colab 登录？", "退出登录"))) return;
                      await c.runCliAction("logout", {}, "已退出 Colab CLI 登录");
                    }}
                    id="voice-colab-cli-logout"
                  >
                    退出登录
                  </Button>
                </>
              )}
              <IconButton
                shape="square"
                size="sm"
                label="刷新 Colab CLI 状态"
                disabled={Boolean(busy || c.cliBusy)}
                onClick={() => void c.runCliAction("refresh")}
                id="voice-colab-cli-refresh"
              >
                <RefreshCw size={13} aria-hidden="true" />
              </IconButton>
            </div>
          </div>

          {c.cliInstalled && !c.cliLoggedIn && (c.showAuthInput || c.cli.auth_url) ? (
            <div className="m-vm-inline" id="voice-colab-cli-auth-box">
              <div className="m-vm-grow">
                <Field
                  type="text"
                  inputClassName="m-mono"
                  value={c.authCode}
                  disabled={Boolean(c.cliBusy)}
                  placeholder="粘贴浏览器 Google 授权后显示的 4/0A... 授权码"
                  onChange={c.setAuthCode}
                  spellCheck="false"
                  autoComplete="off"
                  id="voice-colab-cli-auth-code"
                />
              </div>
              {c.cli.auth_url ? (
                <Button
                  variant="ghost"
                  size="sm"
                  icon={<Copy size={13} aria-hidden="true" />}
                  disabled={Boolean(c.cliBusy)}
                  onClick={async () => {
                    try {
                      await navigator.clipboard?.writeText(c.cli.auth_url);
                      c.setSaveResult({ ok: true, text: "已复制 Google 授权链接，可粘贴到任意已登录 Google 的浏览器打开" });
                    } catch {
                      // 忽略剪贴板权限错误
                    }
                  }}
                  id="voice-colab-cli-copy-url"
                >
                  复制授权链接
                </Button>
              ) : null}
              <Button
                variant="pri"
                size="sm"
                icon={<CheckIcon size={13} aria-hidden="true" />}
                disabled={Boolean(c.cliBusy || !c.authCode.trim())}
                onClick={() => void c.runCliAction("login_complete", { code: c.authCode.trim() }, "Colab CLI 登录成功！现在打开开关即可自动启动云端 T4。")}
                id="voice-colab-cli-auth-submit"
              >
                {c.cliBusy === "login_complete" ? "正在验证…" : "完成登录"}
              </Button>
            </div>
          ) : null}

          <div className="m-vm-field-head" id="voice-colab-ref-audio-row">
            <span className="m-vm-grow">
              <b>原声克隆样本（本机保存）：</b>
              {c.refAudioConfigured
                ? `已选「${c.refAudioName}」（启动云端 T4 时自动上传）`
                : "未选（默认内置低沉男声，建议 3~8 秒干净 .wav）"}
              <small className="m-vm-muted" id="voice-colab-ref-audio-note" style={{ display: "block" }}>
                只给 Colab 云端用，与「本机声音克隆」的参考录音、云端阿里百炼的克隆音色是各自独立的。
              </small>
            </span>
            <div className="m-vm-actions">
              <input
                ref={c.refAudioInputRef}
                type="file"
                accept=".wav,audio/wav"
                className="m-sr-only"
                onChange={c.handlePickRefAudio}
                id="voice-colab-ref-audio-input"
              />
              <Button
                variant="sec"
                size="sm"
                icon={<Volume2 size={13} aria-hidden="true" />}
                disabled={Boolean(busy || c.cliBusy)}
                onClick={() => c.refAudioInputRef.current?.click()}
                id="voice-colab-ref-audio-pick"
              >
                {c.refAudioConfigured ? "更换参考音频（.wav）" : "选择参考音频（.wav）"}
              </Button>
              {c.refAudioConfigured ? (
                <Button
                  variant="ghost"
                  size="sm"
                  icon={<Trash2 size={13} aria-hidden="true" />}
                  disabled={Boolean(busy || c.cliBusy)}
                  onClick={async () => {
                    if (!(await confirmDanger(`将删除本机保存的参考音频「${c.refAudioName || "参考音频"}」，之后改用内置低沉男声，不能恢复，需要时重新选择。`, "恢复默认参考音频？", "删除并恢复默认"))) return;
                    await c.runCliAction("clear_ref_audio", {}, "已清除自定义参考音频，恢复内置低沉男声基准");
                  }}
                  id="voice-colab-ref-audio-clear"
                >
                  恢复默认
                </Button>
              ) : null}
            </div>
          </div>

          {c.cli.runner_step ? (
            <div className="m-mono m-vm-inline m-vm-muted" id="voice-colab-cli-runner-step">
              {c.runnerBusy ? <Loader2 size={12} className="m-spinner-ic" aria-hidden="true" /> : c.runnerState === "running" ? <CheckIcon size={12} aria-hidden="true" /> : null}
              <span>{c.cli.runner_step}</span>
            </div>
          ) : null}

          {c.cli.runner_error ? (
            <Warn tone="error" id="voice-colab-cli-runner-error">{c.cli.runner_error}</Warn>
          ) : null}
        </div>

        <div className="m-vm-form-grid">
          <div className="m-vm-wide">
            <Check
              id="voice-colab-enabled"
              label={`启用 Colab T4 专属联动（${c.cliLoggedIn ? "开启后自动拉起云端 T4 并接管三项" : "开启后接管大模型、看图与克隆声"}）`}
              checked={c.form.enabled}
              disabled={Boolean(busy || c.testing || c.cliBusy)}
              onChange={(checked) => void c.handleToggleEnabled(checked)}
            />
          </div>
          <div className="m-vm-wide">
            <Field
              type="text"
              label="Colab 隧道地址（支持整段粘贴配置块）"
              inputClassName="m-mono"
              value={c.form.url}
              disabled={Boolean(busy || c.testing)}
              placeholder={c.cliLoggedIn ? "开启开关后自动回填，也可手动粘贴 https://xxx.trycloudflare.com/v1" : "https://xxx.trycloudflare.com/v1"}
              onChange={c.handleUrlChange}
              spellCheck="false"
              autoComplete="off"
              id="voice-colab-url"
            />
          </div>
          <Field
            type="password"
            label={`Colab 隧道密钥（${c.keyConfigured ? "已保存，留空沿用" : "未设置"}）`}
            inputClassName="m-mono"
            autoComplete="new-password"
            value={c.form.api_key}
            disabled={Boolean(busy || c.testing)}
            placeholder={
              c.keyConfigured
                ? "已保存（换新密钥时再填）"
                : c.cliLoggedIn
                  ? "开启后自动生成并保存"
                  : "粘贴 Colab 打印的 moss-... 密钥"
            }
            onChange={(val) => c.updateField("api_key", val)}
            id="voice-colab-key"
          />
          <Field
            type="text"
            label="克隆合成语速（0.25 ~ 4.0）"
            inputMode="decimal"
            value={c.form.tts_speed}
            disabled={Boolean(busy || c.testing)}
            onChange={(val) => c.updateField("tts_speed", val)}
            id="voice-colab-speed"
          />
        </div>

        {c.dirty && c.validationError ? (
          <Warn tone="error" id="voice-colab-error">{c.validationError}</Warn>
        ) : null}

        {c.testResult ? (
          <Warn tone={c.testResult.ok ? "info" : "error"} id="voice-colab-test-result">
            <div>{c.testResult.text}</div>
            {c.testResult.audio ? (
              <audio controls src={c.testResult.audio} style={{ marginTop: 6, height: 32, maxWidth: "100%" }} id="voice-colab-test-audio" />
            ) : null}
          </Warn>
        ) : null}

        <SaveBar
          id="voice-colab-save"
          target="Colab T4 专属联动"
          dirty={c.dirty}
          busy={Boolean(busy || c.testing || c.cliBusy)}
          saving={busy === "local-save-colab"}
          blocked={c.validationError ? "请先登录 Colab CLI 或补齐地址与密钥" : ""}
          result={c.saveResult}
          onSave={() => void c.commitColab(c.form)}
          extra={(
            <Button
              variant="sec"
              size="sm"
              icon={<FlaskConical size={13} aria-hidden="true" />}
              busy={c.testing}
              onClick={() => void c.handleTest()}
              disabled={Boolean(busy || c.testing || c.runnerBusy)}
              id="voice-colab-test"
            >
              {c.testing ? "正在测试三项…" : "测试联动（对话 + 看图 + 克隆声）"}
            </Button>
          )}
        />
      </div>
    </details>
  );
}
