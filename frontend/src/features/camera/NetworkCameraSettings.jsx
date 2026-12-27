import React from "react";
import { MJPEG_QUICK_PRESETS } from "./cameraState.js";
import { Lock, ChevronUp, ChevronDown } from "lucide-react";
import { VoiceCameraSwitch } from "./VoiceCameraAccess.jsx";

export function NetworkCameraSettings({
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
  return (
        <div
          className="camera-mjpeg-panel"
          id={showSourceTabs ? "camera-source-panel-mjpeg" : "camera-mjpeg-panel"}
          role={showSourceTabs ? "tabpanel" : undefined}
          aria-labelledby={showSourceTabs ? "camera-source-mjpeg" : undefined}
        >
          <div id={showSourceTabs ? "camera-mjpeg-panel" : undefined} className="camera-mjpeg-inner">
            <div className="camera-section-head">
              <h2>{mjpegCaps.canWatchShare ? "电脑分享画面" : "局域网视频"}</h2>
              <span className={`ob-pill ${mjpegStatusPill.tone}`} id="camera-mjpeg-status-pill">
                {mjpegStatusPill.label}
              </span>
            </div>

            {mjpegCaps.canWatchShare ? (
              <div className="camera-empty-devices" id="camera-mjpeg-remote-card">
                <p>观看电脑端分享的局域网视频</p>
                <small>
                  请在电脑桌面端「摄像头 → 局域网视频」勾选「本次允许已配对手机观看」并点击连接后，再点右侧「观看分享」。同时仅允许 1 台已配对手机观看，手机端不显示摄像头地址与账号密码。
                </small>
              </div>
            ) : (
              <form className="camera-mjpeg-form" onSubmit={handleSaveMjpegSettings} noValidate>
                <label className="camera-usb-field">
                  <span>MJPEG 视频流地址</span>
                  <input
                    ref={mjpegUrlInputRef}
                    id="camera-mjpeg-url"
                    type="url"
                    className="text-input camera-mjpeg-input"
                    placeholder="http://<device-ip>:81/stream"
                    value={mjpegUrlInput}
                    disabled={mjpeg.savingSettings}
                    autoComplete="off"
                    spellCheck={false}
                    onChange={(e) => handleMjpegUrlChange(e.target.value)}
                  />
                </label>
                <div className="camera-mjpeg-presets" id="camera-mjpeg-presets" aria-label="常见设备地址模板">
                  {MJPEG_QUICK_PRESETS.map((preset) => (
                    <button
                      key={preset.id}
                      type="button"
                      id={`camera-mjpeg-preset-${preset.id}`}
                      className="camera-preset-chip"
                      disabled={mjpeg.savingSettings}
                      onClick={() => handleApplyMjpegPreset(preset)}
                    >
                      {preset.label}
                    </button>
                  ))}
                </div>
                <p className="camera-usb-note">
                  仅限同局域网 IPv4，支持端口 80/81/8080/8081/443/8443 与路径 /video、/videofeed、/stream、/live、/mjpeg、/mjpeg/1、/cam.mjpeg（如闲置手机 IP Webcam、ESP32-CAM）。
                </p>

                <div className="camera-mjpeg-auth-box">
                  <button
                    type="button"
                    id="camera-mjpeg-auth-toggle"
                    className="camera-mjpeg-auth-toggle"
                    aria-expanded={mjpegAuthOpen}
                    onClick={() => setMjpegAuthOpen((prev) => !prev)}
                  >
                    <span className="camera-mjpeg-auth-title">
                      <Lock size={13} aria-hidden="true" />
                      <span>需要登录（仅 HTTPS）</span>
                      {mjpegHasSavedCreds && mjpegCredMode === "keep" && !mjpegUrlChanged && (
                        <span className="ob-pill ob-pill--ok" id="camera-mjpeg-cred-badge">已保存</span>
                      )}
                    </span>
                    {mjpegAuthOpen ? <ChevronUp size={14} aria-hidden="true" /> : <ChevronDown size={14} aria-hidden="true" />}
                  </button>

                  {mjpegAuthOpen && (
                    <div className="camera-mjpeg-auth-fields" id="camera-mjpeg-auth-fields">
                      {!mjpegIsHttpsUrl ? (
                        <p className="camera-usb-note">
                          明文 HTTP 视频流仅支持匿名访问；如需账号密码请把地址改为 https:// 开头。
                        </p>
                      ) : mjpegHasSavedCreds && mjpegCredMode === "keep" && !mjpegUrlChanged ? (
                        <div className="camera-mjpeg-cred-actions">
                          <span className="camera-usb-note">当前地址已安全保存登录凭据（不回显密码）。</span>
                          <div className="camera-mjpeg-btn-row">
                            <button
                              type="button"
                              className="m-btn m-btn-sec"
                              id="camera-mjpeg-cred-replace"
                              onClick={() => {
                                mjpegCredUrlRef.current = trimmedMjpegUrl;
                                setMjpegCredMode("set");
                              }}
                            >
                              更换凭据
                            </button>
                            <button
                              type="button"
                              className="m-btn m-btn-sec"
                              id="camera-mjpeg-cred-clear"
                              onClick={() => setMjpegCredMode("clear")}
                            >
                              删除凭据
                            </button>
                          </div>
                        </div>
                      ) : (
                        <>
                          {mjpegHasSavedCreds && mjpegUrlChanged && (
                            <p className="camera-usb-note">
                              更换视频地址后不会沿用旧凭据；留空保存将按匿名访问，如需登录请填写新账号密码。
                            </p>
                          )}
                          <label className="camera-usb-field">
                            <span>用户名</span>
                            <input
                              id="camera-mjpeg-username"
                              type="text"
                              className="text-input camera-mjpeg-input"
                              value={mjpegUsername}
                              autoComplete="off"
                              onChange={(e) => {
                                setMjpegUsername(e.target.value);
                                mjpegCredUrlRef.current = trimmedMjpegUrl;
                                setMjpegCredMode("set");
                              }}
                            />
                          </label>
                          <label className="camera-usb-field">
                            <span>密码</span>
                            <input
                              id="camera-mjpeg-password"
                              type="password"
                              className="text-input camera-mjpeg-input"
                              value={mjpegPassword}
                              autoComplete="new-password"
                              onChange={(e) => {
                                setMjpegPassword(e.target.value);
                                mjpegCredUrlRef.current = trimmedMjpegUrl;
                                setMjpegCredMode("set");
                              }}
                            />
                          </label>
                          {mjpegCredMode === "set" && (
                            <button
                              type="button"
                              className="m-btn m-btn-sec"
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
                            </button>
                          )}
                        </>
                      )}
                    </div>
                  )}
                </div>

                {mjpegCorruptUnresolved && (
                  <div className="camera-mjpeg-corrupt-actions" id="camera-mjpeg-corrupt-actions">
                    <p className="camera-usb-note">
                      已保存的凭据缺失或损坏，请显式选择修复方式（不会在保存时静默改为匿名）：
                    </p>
                    <div className="camera-mjpeg-btn-row">
                      {mjpegIsHttpsUrl && (
                        <button
                          type="button"
                          className="m-btn m-btn-sec"
                          id="camera-mjpeg-corrupt-reenter"
                          onClick={() => {
                            setMjpegAuthOpen(true);
                            mjpegCredUrlRef.current = trimmedMjpegUrl;
                            setMjpegCredMode("set");
                          }}
                        >
                          重新填写凭据
                        </button>
                      )}
                      <button
                        type="button"
                        className="m-btn m-btn-sec"
                        id="camera-mjpeg-corrupt-clear"
                        onClick={() => setMjpegCredMode("clear")}
                      >
                        改用匿名保存
                      </button>
                    </div>
                  </div>
                )}

                <div className="camera-mjpeg-btn-row">
                  <button
                    type="submit"
                    className="btn btn-hud-primary"
                    id="camera-mjpeg-save-btn"
                    disabled={mjpeg.savingSettings || !trimmedMjpegUrl || mjpegCorruptUnresolved}
                  >
                    {mjpeg.savingSettings ? "保存中…" : "保存摄像头设置"}
                  </button>
                  {mjpegDirty && !mjpegCorruptUnresolved && (
                    <button
                      type="button"
                      className="m-btn m-btn-sec"
                      id="camera-mjpeg-save-connect-btn"
                      disabled={mjpeg.savingSettings || !trimmedMjpegUrl || mjpegBusy}
                      onClick={() => void handleSaveAndConnectMjpeg()}
                    >
                      保存并连接
                    </button>
                  )}
                  {(mjpeg.settings?.configured || mjpegCorrupted) && (
                    <button
                      type="button"
                      className="m-btn m-btn-sec"
                      id="camera-mjpeg-forget-btn"
                      disabled={mjpeg.savingSettings}
                      onClick={() => void handleForgetMjpegSettings()}
                    >
                      清除配置
                    </button>
                  )}
                </div>

                <label
                  className="camera-mjpeg-share-row"
                  title={mjpegBusy ? "请先断开当前视频后再更改手机分享开关" : "勾选后仅本次连接允许 1 台已配对手机观看，断开或重连后自动重置"}
                >
                  <input
                    id="camera-mjpeg-share-lan"
                    type="checkbox"
                    checked={mjpeg.shareLan}
                    disabled={mjpegBusy}
                    onChange={(e) => mjpeg.setShareLan(e.target.checked)}
                  />
                  <span>本次允许已配对手机观看</span>
                </label>
                {(mjpeg.shareLan || mjpeg.activeShareLan) && (
                  <p className="camera-usb-note" id="camera-mjpeg-share-note">
                    仅本次连接生效，最多 1 台已配对手机可看（局域网明文 HTTP 传输）；电脑断开、重连、切页或收进托盘后自动停止分享。
                  </p>
                )}
                <label
                  className="camera-mjpeg-share-row"
                  title="仅在已正常出图后意外断流时退避重连最多 3 次（2s / 4s / 8s），自动重连绝不续开手机分享"
                >
                  <input
                    id="camera-mjpeg-auto-reconnect"
                    type="checkbox"
                    checked={mjpeg.autoReconnect}
                    onChange={(e) => mjpeg.setAutoReconnect(e.target.checked)}
                  />
                  <span>断流自动重连（最多 3 次）</span>
                </label>
                {voiceAccess && (
                  <VoiceCameraSwitch
                    source="lan"
                    access={voiceAccess}
                    lanConfigured={Boolean(mjpeg.settings?.configured)}
                    onNavigate={onNavigate}
                  />
                )}
              </form>
            )}
          </div>
        </div>
  );
}
