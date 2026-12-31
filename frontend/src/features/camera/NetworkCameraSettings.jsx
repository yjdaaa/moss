import React from "react";
import { Lock } from "lucide-react";
import { Button, CardBlock, Check, Chip, Disclosure, Field, Pill, Row } from "../../ui/index.js";
import { MJPEG_QUICK_PRESETS } from "./cameraState.js";
import { VoiceCameraSwitch } from "./VoiceCameraAccess.jsx";

export function NetworkCameraSettings({
  embedded = false,
  showSourceTabs,
  mjpegCaps,
  mjpegStatusPill,
  handleSaveMjpegSettings,
  mjpegUrlInputRef,
  mjpegUrlInput,
  mjpeg,
  handleMjpegUrlChange,
  handleApplyMjpegPreset,
  mjpegAuthOpen,
  setMjpegAuthOpen,
  mjpegHasSavedCreds,
  mjpegCredMode,
  mjpegUrlChanged,
  mjpegIsHttpsUrl,
  mjpegCredUrlRef,
  trimmedMjpegUrl,
  setMjpegCredMode,
  mjpegUsername,
  setMjpegUsername,
  mjpegPassword,
  setMjpegPassword,
  mjpegCorrupted,
  mjpegCorruptUnresolved,
  mjpegDirty,
  mjpegBusy,
  handleSaveAndConnectMjpeg,
  handleForgetMjpegSettings,
  voiceAccess,
  onNavigate,
}) {
  const showInlineStatusRow = (!embedded || !showSourceTabs) && (
    mjpeg.isConnecting || mjpeg.isReconnecting || mjpeg.isInterrupted || mjpeg.status === "error"
  );

  return (
    <div
      className="m-camera-panel"
      id={showSourceTabs ? "camera-source-panel-mjpeg" : "camera-mjpeg-panel"}
      role={showSourceTabs ? "tabpanel" : undefined}
      aria-labelledby={showSourceTabs ? "camera-source-mjpeg" : undefined}
    >
      <div id={showSourceTabs ? "camera-mjpeg-panel" : undefined}>
        {showInlineStatusRow ? (
          <Row
            title={mjpegCaps.canWatchShare ? "电脑分享画面" : "网络摄像头"}
            trailing={(
              <Pill tone={mjpegStatusPill.tone} id="camera-mjpeg-status-pill">
                {mjpegStatusPill.label}
              </Pill>
            )}
          />
        ) : null}

        {mjpegCaps.canWatchShare ? (
          <CardBlock id="camera-mjpeg-remote-card">
            <p className="m-camera-note">
              请在电脑端「摄像头 → 手机 / 网络」勾选「本次允许已配对手机观看」并点击连接后，再点「观看分享」。同时仅允许 1 台已配对手机观看，手机端不显示摄像头地址与账号密码。
            </p>
          </CardBlock>
        ) : (
          <form onSubmit={handleSaveMjpegSettings} noValidate>
            <CardBlock className="m-camera-stack">
              <Field
                ref={mjpegUrlInputRef}
                id="camera-mjpeg-url"
                type="url"
                label="视频流地址"
                placeholder="http://<device-ip>:81/stream"
                value={mjpegUrlInput}
                disabled={mjpeg.savingSettings}
                autoComplete="off"
                spellCheck={false}
                onChange={(val) => handleMjpegUrlChange(val)}
              />

              <div className="m-camera-actions" id="camera-mjpeg-presets" aria-label="常见设备地址模板">
                {MJPEG_QUICK_PRESETS.map((preset) => (
                  <Chip
                    key={preset.id}
                    id={`camera-mjpeg-preset-${preset.id}`}
                    disabled={mjpeg.savingSettings}
                    onClick={() => handleApplyMjpegPreset(preset)}
                  >
                    {preset.label}
                  </Chip>
                ))}
              </div>

              <p className="m-camera-note">
                仅限同局域网 IPv4，支持端口 80/81/8080/8081/443/8443 与路径 /video、/videofeed、/stream、/live、/mjpeg、/mjpeg/1、/cam.mjpeg。
              </p>

              <Disclosure
                id="camera-mjpeg-auth"
                title={(
                  <span className="m-camera-actions">
                    <Lock size={14} aria-hidden="true" />
                    <span>需要登录（仅 HTTPS）</span>
                    {mjpegHasSavedCreds && mjpegCredMode === "keep" && !mjpegUrlChanged ? (
                      <Pill tone="ok" className="m-camera-pill-sm" id="camera-mjpeg-cred-badge">已保存</Pill>
                    ) : null}
                  </span>
                )}
                open={mjpegAuthOpen}
                onOpenChange={setMjpegAuthOpen}
              >
                <div className="m-camera-stack" id="camera-mjpeg-auth-fields">
                  {!mjpegIsHttpsUrl ? (
                    <p className="m-camera-note">
                      明文 HTTP 视频流仅支持匿名访问；如需账号密码请把地址改为 https:// 开头。
                    </p>
                  ) : mjpegHasSavedCreds && mjpegCredMode === "keep" && !mjpegUrlChanged ? (
                    <div className="m-camera-stack">
                      <p className="m-camera-note">当前地址已安全保存登录凭据（不回显密码）。</p>
                      <div className="m-camera-actions">
                        <Button
                          size="sm"
                          variant="sec"
                          id="camera-mjpeg-cred-replace"
                          onClick={() => {
                            mjpegCredUrlRef.current = trimmedMjpegUrl;
                            setMjpegCredMode("set");
                          }}
                        >
                          更换凭据
                        </Button>
                        <Button
                          size="sm"
                          variant="sec"
                          id="camera-mjpeg-cred-clear"
                          onClick={() => setMjpegCredMode("clear")}
                        >
                          删除凭据
                        </Button>
                      </div>
                    </div>
                  ) : (
                    <>
                      {mjpegHasSavedCreds && mjpegUrlChanged ? (
                        <p className="m-camera-note">
                          更换视频地址后不会沿用旧凭据；留空保存将按匿名访问，如需登录请填写新账号密码。
                        </p>
                      ) : null}
                      <Field
                        id="camera-mjpeg-username"
                        label="用户名"
                        value={mjpegUsername}
                        autoComplete="off"
                        onChange={(val) => {
                          setMjpegUsername(val);
                          mjpegCredUrlRef.current = trimmedMjpegUrl;
                          setMjpegCredMode("set");
                        }}
                      />
                      <Field
                        id="camera-mjpeg-password"
                        type="password"
                        label="密码"
                        value={mjpegPassword}
                        autoComplete="new-password"
                        onChange={(val) => {
                          setMjpegPassword(val);
                          mjpegCredUrlRef.current = trimmedMjpegUrl;
                          setMjpegCredMode("set");
                        }}
                      />
                      {mjpegCredMode === "set" ? (
                        <div className="m-camera-actions">
                          <Button
                            size="sm"
                            variant="sec"
                            onClick={() => {
                              setMjpegUsername("");
                              setMjpegPassword("");
                              mjpegCredUrlRef.current = "";
                              setMjpegCredMode(
                                mjpegCorrupted && !mjpegUrlChanged
                                  ? "corrupt"
                                  : mjpegHasSavedCreds && !mjpegUrlChanged
                                    ? "keep"
                                    : "clear",
                              );
                            }}
                          >
                            取消填写（匿名/保留原设置）
                          </Button>
                        </div>
                      ) : null}
                    </>
                  )}
                </div>
              </Disclosure>

              {mjpegCorruptUnresolved ? (
                <div className="m-camera-stack" id="camera-mjpeg-corrupt-actions">
                  <p className="m-camera-note">
                    已保存的凭据缺失或损坏，请显式选择修复方式（不会在保存时静默改为匿名）：
                  </p>
                  <div className="m-camera-actions">
                    {mjpegIsHttpsUrl ? (
                      <Button
                        size="sm"
                        variant="sec"
                        id="camera-mjpeg-corrupt-reenter"
                        onClick={() => {
                          setMjpegAuthOpen(true);
                          mjpegCredUrlRef.current = trimmedMjpegUrl;
                          setMjpegCredMode("set");
                        }}
                      >
                        重新填写凭据
                      </Button>
                    ) : null}
                    <Button
                      size="sm"
                      variant="sec"
                      id="camera-mjpeg-corrupt-clear"
                      onClick={() => setMjpegCredMode("clear")}
                    >
                      改用匿名保存
                    </Button>
                  </div>
                </div>
              ) : null}

              <div className="m-camera-actions">
                <Button
                  type="submit"
                  size="sm"
                  variant="pri"
                  id="camera-mjpeg-save-btn"
                  busy={mjpeg.savingSettings}
                  disabled={!trimmedMjpegUrl || mjpegCorruptUnresolved}
                >
                  保存摄像头设置
                </Button>
                {mjpegDirty && !mjpegCorruptUnresolved ? (
                  <Button
                    size="sm"
                    variant="sec"
                    id="camera-mjpeg-save-connect-btn"
                    disabled={mjpeg.savingSettings || !trimmedMjpegUrl || mjpegBusy}
                    onClick={() => void handleSaveAndConnectMjpeg()}
                  >
                    保存并连接
                  </Button>
                ) : null}
                {(mjpeg.settings?.configured || mjpegCorrupted) ? (
                  <Button
                    size="sm"
                    variant="sec"
                    id="camera-mjpeg-forget-btn"
                    disabled={mjpeg.savingSettings}
                    onClick={() => void handleForgetMjpegSettings()}
                  >
                    清除配置
                  </Button>
                ) : null}
              </div>

              <Check
                id="camera-mjpeg-share-lan"
                checked={mjpeg.shareLan}
                disabled={mjpegBusy}
                onChange={(checked) => mjpeg.setShareLan(checked)}
                label="本次允许已配对手机观看"
                description={mjpeg.shareLan || mjpeg.activeShareLan ? (
                  <span id="camera-mjpeg-share-note">
                    仅本次连接生效，最多 1 台已配对手机可看（局域网明文 HTTP 传输）；电脑断开、重连、切页或收进托盘后自动停止分享。
                  </span>
                ) : null}
              />

              <Check
                id="camera-mjpeg-auto-reconnect"
                checked={mjpeg.autoReconnect}
                onChange={(checked) => mjpeg.setAutoReconnect(checked)}
                label="断流自动重连（最多 3 次）"
                description="仅在已正常出图后意外断流时退避重连，绝不续开手机分享"
              />
            </CardBlock>

            {voiceAccess ? (
              <div className="m-camera-divider-top">
                <VoiceCameraSwitch
                  source="lan"
                  access={voiceAccess}
                  lanConfigured={Boolean(mjpeg.settings?.configured)}
                  onNavigate={onNavigate}
                />
              </div>
            ) : null}
          </form>
        )}
      </div>
    </div>
  );
}
