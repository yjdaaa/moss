import React, { useEffect, useState } from "react";
import { postJson } from "../../api/client.js";
import { showAlert, showConfirm } from "../../ui/appDialog.js";
import {
  appUpdateActionLabel,
  appUpdateAvailable,
  appUpdateBusy,
  appUpdateInstall,
  appUpdateProgressView,
  appUpdateScopeProgress,
  appUpdateStatus,
} from "../../shared/lib/appUpdate.js";
import {
  Button,
  CardBlock,
  Group,
  LinkButton,
  ProgressBar,
  Row,
  SplitPaneHeader,
  Switch,
  Warn,
} from "../../ui/index.js";

export function SettingsUpdateSection({
  systemInfo,
  fallbackVersion,
  startupUpdate,
  onUpdateReport,
  onBack,
  phone,
  embedded = false,
}) {
  const [autoCheck, setAutoCheck] = useState(() => Boolean(systemInfo?.auto_check_update ?? true));
  const [prerelease, setPrerelease] = useState(() => Boolean(systemInfo?.check_prerelease));
  const [checking, setChecking] = useState(false);
  const [report, setReport] = useState(() => startupUpdate);
  const [errorText, setErrorText] = useState("");
  const [installInfo, setInstallInfo] = useState(null);
  const [installProgress, setInstallProgress] = useState(null);

  useEffect(() => {
    if (systemInfo) {
      setAutoCheck(Boolean(systemInfo.auto_check_update ?? true));
      setPrerelease(Boolean(systemInfo.check_prerelease));
    }
  }, [systemInfo]);

  useEffect(() => {
    if (startupUpdate && (!report || startupUpdate.latest_version !== report.latest_version)) {
      setReport(startupUpdate);
    }
  }, [startupUpdate, report]);

  useEffect(() => {
    if (!report?.has_update || !appUpdateAvailable()) return undefined;
    let alive = true;
    appUpdateStatus()
      .then((info) => {
        if (!alive) return;
        setInstallInfo(info);
        setInstallProgress(appUpdateScopeProgress(info, report.latest_version));
      })
      .catch((err) => {
        if (alive) setInstallInfo({ supported: false, unsupported_reason: err.message });
      });
    return () => {
      alive = false;
    };
  }, [report]);

  const activeProgress = appUpdateScopeProgress(installProgress, report?.latest_version);
  const installBusy = appUpdateBusy(activeProgress);

  useEffect(() => {
    if (!installBusy) return undefined;
    let alive = true;
    let inFlight = false;
    const timer = setInterval(() => {
      if (inFlight) return;
      inFlight = true;
      appUpdateStatus()
        .then((next) => { if (alive) setInstallProgress(next); })
        .catch(() => {})
        .finally(() => { inFlight = false; });
    }, 500);
    return () => {
      alive = false;
      clearInterval(timer);
    };
  }, [installBusy]);

  const togglePref = async (key, next) => {
    if (key === "auto_check_update") setAutoCheck(next);
    if (key === "check_prerelease") setPrerelease(next);
    const res = await postJson("/api/settings", { [key]: next });
    if (!(res?.ok && res?.data?.success)) {
      if (key === "auto_check_update") setAutoCheck(!next);
      if (key === "check_prerelease") setPrerelease(!next);
      await showAlert(res?.data?.result || "保存失败", { title: "更新设置保存失败", tone: "error" });
    }
  };

  const checkNow = async () => {
    if (checking) return;
    setChecking(true);
    setErrorText("");
    try {
      const res = await postJson("/api/system/check-update", { include_prerelease: prerelease });
      if (res?.ok && res?.data?.success && res?.data?.result) {
        setReport(res.data.result);
        onUpdateReport?.(res.data.result);
      } else {
        setErrorText(res?.data?.result || "检查更新失败，请稍后重试");
      }
    } finally {
      setChecking(false);
    }
  };

  const installNow = async () => {
    if (!report?.has_update || installBusy) return;
    const ver = report.latest_version;
    const isAndroid = installInfo?.platform === "android";
    if (!(isAndroid && activeProgress?.phase === "installer_launched")) {
      const ok = await showConfirm(
        isAndroid
          ? `下载 MOSS v${ver} 安装包并校验签名，完成后打开系统安装界面由你确认升级。\n\n设备正在加工或等待确认停机时不能更新。`
          : `下载 MOSS v${ver}，校验签名后安装并自动重启。\n\n重启前会先停止激光任务通道和语音服务；设备正在加工或等待确认停机时不能更新。`,
        {
          title: isAndroid ? "下载并安装更新？" : "下载并重启更新？",
          confirmText: isAndroid ? "下载并安装" : "下载并更新",
        },
      );
      if (!ok) return;
    }
    try {
      setInstallProgress(await appUpdateInstall(`v${ver}`));
    } catch (err) {
      setInstallProgress({ phase: "error", version: ver, error: err.message });
    }
  };

  const currentVersion = systemInfo?.version || fallbackVersion;
  const progressView = appUpdateProgressView(activeProgress);
  const statusSubtitle = errorText ? "检查失败" : report
    ? report.has_update
      ? `发现新版本 v${report.latest_version}${report.prerelease ? "（预览版）" : ""}`
      : "已经是最新的"
    : "点击右侧立即检查";

  return (
    <div className="m-page" data-page="settings-sub">
      <div className={`m-page-in${embedded ? " m-split-readable" : ""}`}>
        {embedded ? (
          <SplitPaneHeader
            title="软件更新"
            subtitle={`现在是 v${currentVersion} · ${statusSubtitle}`}
            actions={
              <Button
                size="sm"
                variant={report?.has_update ? "sec" : "pri"}
                id="settings-check-update-btn"
                busy={checking}
                onClick={() => void checkNow()}
              >
                检查
              </Button>
            }
          />
        ) : (
          <>
            {!phone ? (
              <div className="m-page-back">
                <LinkButton back onClick={onBack}>
                  设置
                </LinkButton>
              </div>
            ) : null}
            <h1 className="m-page-h1">软件更新</h1>
          </>
        )}

        <Group>
          {!embedded ? (
            <Row
              title={`现在是 v${currentVersion}`}
              subtitle={statusSubtitle}
              trailing={
                <Button
                  size="sm"
                  variant={report?.has_update ? "sec" : "pri"}
                  id="settings-check-update-btn"
                  busy={checking}
                  onClick={() => void checkNow()}
                >
                  检查
                </Button>
              }
            />
          ) : null}
          <Row
            title="打开时自动检查"
            subtitle="有新版只提醒，不自动装"
            trailing={
              <Switch
                id="settings-auto-check-update"
                label="打开时自动检查更新"
                checked={autoCheck}
                onChange={(v) => void togglePref("auto_check_update", v)}
              />
            }
          />
          <Row
            title="也要试用版"
            subtitle="更早用上新功能，可能不太稳"
            trailing={
              <Switch
                id="settings-check-prerelease"
                label="检查更新时包含预览版"
                checked={prerelease}
                onChange={(v) => void togglePref("check_prerelease", v)}
              />
            }
          />
        </Group>

        {errorText ? (
          <Warn tone="error">{errorText}</Warn>
        ) : null}

        {report?.has_update ? (
          <Group label={`新版本 v${report.latest_version}`}>
            <CardBlock>
              {report.notes ? <p className="m-muted">{report.notes}</p> : null}
              <div className="m-sub-actions">
                {installInfo?.supported ? (
                  <Button
                    variant="pri"
                    id="settings-install-update-btn"
                    busy={installBusy}
                    onClick={() => void installNow()}
                  >
                    {appUpdateActionLabel(installInfo, activeProgress)}
                  </Button>
                ) : null}
                {report.release_url ? (
                  <a href={report.release_url} target="_blank" rel="noreferrer" className="m-link">
                    查看更新说明 / 手动下载
                  </a>
                ) : null}
              </div>
              {installInfo && !installInfo.supported && installInfo.unsupported_reason ? (
                <p className="m-muted">{installInfo.unsupported_reason}</p>
              ) : null}
              {progressView.text ? (
                <div className="m-sub-actions app-update-progress" role="status" data-phase={activeProgress?.phase}>
                  {installBusy ? (
                    <ProgressBar
                      value={progressView.percent ?? 0}
                      indeterminate={progressView.percent === null}
                    />
                  ) : null}
                  <span className="m-muted">{progressView.text}</span>
                </div>
              ) : null}
            </CardBlock>
          </Group>
        ) : null}
      </div>
    </div>
  );
}
