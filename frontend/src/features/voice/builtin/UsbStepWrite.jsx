import React from "react";
import { AlertTriangle, CheckCircle2, Play, RefreshCw } from "lucide-react";
import { Button, CardBlock, Check, Chip, Disclosure, Field, Group, LinkButton, Row, Spinner, Warn } from "../../../ui/index.js";
import {
  MAX_TX_POWER_OPTIONS,
  isRevokedInMoss,
  mossOtaQuickFillOptions,
  staleBoardOta,
  usbOperationStageHint,
} from "./usbProvisionModel.js";

/** 第 3 步：填写密码、核对连接地址与高级选项，内联二次确认后写入。 */
export function UsbStepWrite({ usb, serviceStatus }) {
  const {
    busy, busyElapsedSec, inspectData, draft, pendingWrite, setPendingWrite,
    otaTouchedRef, updateDraft, recognizedXiaozhi, requestWrite, confirmWrite,
    advancedOpen, setAdvancedOpen, setStep,
  } = usb;

  const otaQuickOptions = mossOtaQuickFillOptions(serviceStatus);
  const staleOta = staleBoardOta(inspectData, draft.otaUrl, serviceStatus);
  const revoked = isRevokedInMoss(inspectData);
  const writeStage = busy === "write" ? usbOperationStageHint("write", busyElapsedSec) : "";
  const dimVal = String(draft.sleepDimMin ?? "").trim() === "" ? -1 : Number(draft.sleepDimMin);
  const offVal = String(draft.sleepOffMin ?? "").trim() === "" ? -1 : Number(draft.sleepOffMin);

  const renderStaleOta = (id) =>
    staleOta ? (
      <Warn
        id={id}
        action={
          <Button
            size="sm"
            variant="sec"
            disabled={Boolean(busy)}
            onClick={() => {
              otaTouchedRef.current = true;
              updateDraft((prev) => ({ ...prev, otaUrl: staleOta.mossUrl }));
            }}
          >
            换成 MOSS 当前地址
          </Button>
        }
      >
        板子里存的是 <code className="m-usb-ota-code">{staleOta.boardUrl}</code>，MOSS 现在的地址是{" "}
        <code className="m-usb-ota-code">{staleOta.mossUrl}</code>。照原样写入，板子可能连不上 MOSS（除非你是故意指向别的服务器）。
      </Warn>
    ) : null;

  return (
    <>
      <Group label="第 3 步 · 填密码并写入小智">
        <Row
          title={draft.newSsid.trim() ? `Wi-Fi：${draft.newSsid}` : "不新增 Wi-Fi"}
          subtitle={draft.newSsid.trim() ? "密码只写进小智，不会落盘保存" : "仅更新已保存 Wi-Fi 顺序或本机语音地址"}
          trailing={<LinkButton disabled={Boolean(busy)} onClick={() => setStep(1)}>改选 Wi-Fi</LinkButton>}
        />
        <CardBlock className="m-usb-block">
          <Field
            id="xiaozhi-wifi-pass"
            type="password"
            label="Wi-Fi 密码"
            value={draft.newPassword}
            disabled={Boolean(busy)}
            placeholder="开放网络可留空"
            onChange={(val) => updateDraft((prev) => ({ ...prev, newPassword: val }))}
          />
          <div className="m-usb-saved-head" data-usb-ota-preview="true">
            <span className="m-usb-muted">
              本机语音地址：
              <code className="m-usb-ota-code">{draft.otaUrl.trim() || "（擦除自定义键，回退固件默认）"}</code>
            </span>
            <LinkButton disabled={Boolean(busy)} onClick={() => setAdvancedOpen((v) => !v)}>
              {advancedOpen ? "收起高级选项" : "修改地址"}
            </LinkButton>
          </div>
          {renderStaleOta("xiaozhi-ota-stale")}

          <Check
            checked={draft.autoAllow}
            disabled={Boolean(busy)}
            onChange={(checked) => updateDraft((prev) => ({ ...prev, autoAllow: checked }))}
            label="同时在 MOSS 里把这台板子设为“已允许”（板子连上来就能用，不用再手动点允许）"
          />
          {draft.autoAllow && revoked && (
            <Check
              id="xiaozhi-usb-unrevoke"
              checked={draft.unrevoke}
              disabled={Boolean(busy)}
              onChange={(checked) => updateDraft((prev) => ({ ...prev, unrevoke: checked }))}
              label="这台板子之前在 MOSS 里被撤销过，确认解除撤销"
            />
          )}
          {draft.autoAllow && inspectData?.device?.chip === "esp32p4" && (
            <p className="m-usb-muted">
              ESP32-P4 板子上报的设备号与芯片 MAC 不同，不会自动放行：连上 MOSS 后请在设备列表里手动允许。
            </p>
          )}
        </CardBlock>
      </Group>

      <Group>
        <Disclosure
          id="xiaozhi-tab-advanced"
          title="高级选项"
          summary="OTA 地址、发射功率、休眠"
          open={advancedOpen}
          onOpenChange={setAdvancedOpen}
          keepMounted
        >
          <div className="m-usb-block">
            <Field
              id="xiaozhi-ota-url"
              type="url"
              label="自定义 OTA 地址"
              clearable
              value={draft.otaUrl}
              disabled={Boolean(busy)}
              placeholder="留空则擦除自定义 OTA 键（回退固件出厂默认）"
              onChange={(val) => {
                otaTouchedRef.current = true;
                updateDraft((prev) => ({ ...prev, otaUrl: val }));
              }}
            />
            {otaQuickOptions.length > 0 && (
              <div className="m-usb-chips" id="xiaozhi-ota-quick-fills">
                {otaQuickOptions.map((opt) => (
                  <Chip
                    key={opt.url}
                    disabled={Boolean(busy)}
                    title={opt.url}
                    onClick={() => {
                      otaTouchedRef.current = true;
                      updateDraft((prev) => ({ ...prev, otaUrl: opt.url }));
                    }}
                  >
                    {opt.label}
                  </Chip>
                ))}
              </div>
            )}
            {renderStaleOta("xiaozhi-ota-stale-advanced")}

            <div className="m-usb-block">
              <label htmlFor="xiaozhi-max-tx-power" className="m-usb-field-label">最大发射功率</label>
              <select
                id="xiaozhi-max-tx-power"
                className="m-usb-select"
                value={draft.maxTxPower}
                disabled={Boolean(busy)}
                onChange={(e) => updateDraft((prev) => ({ ...prev, maxTxPower: Number(e.target.value) }))}
              >
                {MAX_TX_POWER_OPTIONS.map((opt) => (
                  <option key={opt.value} value={opt.value}>{opt.label}</option>
                ))}
              </select>
            </div>

            <Check
              checked={draft.rememberBssid}
              disabled={Boolean(busy)}
              onChange={(checked) => updateDraft((prev) => ({ ...prev, rememberBssid: checked }))}
              label="记住 BSSID（多台同名路由器下锁定同一 AP）"
            />
            <Check
              checked={draft.sleepMode}
              disabled={Boolean(busy)}
              onChange={(checked) => updateDraft((prev) => ({ ...prev, sleepMode: checked }))}
              label="睡眠模式（闲置自动调暗与息屏节能；出厂默认开启）"
            />
            <p className="m-usb-muted">等待时间留空 = 板型默认，填 0 = 关掉这一步；没改动的项写入时保持板子原样。</p>
            <div className="m-usb-grid2">
              <Field
                id="xiaozhi-sleep-dim"
                type="number"
                label="变暗等待（分钟）"
                min={0}
                max={1440}
                step={1}
                value={draft.sleepDimMin}
                placeholder="板型默认"
                disabled={Boolean(busy)}
                onChange={(val) => updateDraft((prev) => ({ ...prev, sleepDimMin: val }))}
              />
              <Field
                id="xiaozhi-sleep-off"
                type="number"
                label="关屏等待（分钟）"
                min={0}
                max={1440}
                step={1}
                value={draft.sleepOffMin}
                placeholder="板型默认"
                disabled={Boolean(busy)}
                onChange={(val) => updateDraft((prev) => ({ ...prev, sleepOffMin: val }))}
              />
            </div>
            {dimVal > 0 && offVal > 0 && offVal <= dimVal && (
              <p className="m-usb-err">关屏等待时间必须大于变暗等待时间。</p>
            )}
          </div>
        </Disclosure>
      </Group>

      {pendingWrite ? (
        <div className="m-usb-confirm" id="xiaozhi-usb-confirm-box" role="region" aria-label="写入板子确认">
          <div className="m-usb-confirm-title">
            <AlertTriangle size={16} aria-hidden="true" />
            <span>写入后小智将自动重启生效。确认写入小智板子吗？</span>
          </div>
          <ul className="m-usb-confirm-lines">
            {pendingWrite.confirmLines.map((line, idx) => <li key={idx}>{line}</li>)}
          </ul>
          <div className="m-usb-actions">
            <Button
              variant="pri"
              id="xiaozhi-usb-confirm-write"
              disabled={Boolean(busy) || usb.laserBusy || !inspectData || !recognizedXiaozhi}
              onClick={confirmWrite}
            >
              写入并重启小智
            </Button>
            <Button
              variant="sec"
              id="xiaozhi-usb-cancel-write"
              disabled={Boolean(busy)}
              onClick={() => setPendingWrite(null)}
            >
              取消
            </Button>
          </div>
        </div>
      ) : (
        <>
          {writeStage && (
            <div id="xiaozhi-usb-progress" role="status">
              <Spinner size="sm" inline label={writeStage} />
            </div>
          )}
          <div className="m-usb-footer">
            <Button variant="sec" disabled={Boolean(busy)} onClick={() => setStep(1)}>
              上一步
            </Button>
            <Button
              variant="pri"
              id="xiaozhi-usb-write-wifi"
              busy={busy === "write"}
              disabled={Boolean(busy) || !inspectData || !recognizedXiaozhi || usb.laserBusy}
              onClick={requestWrite}
            >
              {busy === "write" ? "正在写入板子 Flash…" : "连接 / 写入板子"}
            </Button>
          </div>
        </>
      )}
    </>
  );
}

/** 第 4 步：写入完成，等待小智重启连网并向 MOSS 报到。 */
export function UsbStepDone({ usb }) {
  const { noticeText, checkinView, startingService, startBuiltinService, retryCheckin, resetBoardDraft, setStep } = usb;
  return (
    <Group label="第 4 步 · 等待小智重启报到">
      <CardBlock className="m-usb-block">
        {noticeText && (
          <Warn tone="info" role="status" title="配置已写入">
            {noticeText}
          </Warn>
        )}
        {checkinView && (
          <Warn
            id="xiaozhi-usb-checkin"
            data-phase={checkinView.phase}
            tone={checkinView.tone === "warn" ? "warn" : "info"}
            role="status"
            action={
              checkinView.phase === "service_stopped" ? (
                <Button
                  size="sm"
                  variant="pri"
                  busy={startingService}
                  icon={<Play size={13} aria-hidden="true" />}
                  onClick={startBuiltinService}
                >
                  {startingService ? "启动中…" : "启动内置服务"}
                </Button>
              ) : checkinView.phase === "timeout" ? (
                <Button
                  size="sm"
                  variant="sec"
                  id="xiaozhi-usb-checkin-retry"
                  icon={<RefreshCw size={13} aria-hidden="true" />}
                  onClick={retryCheckin}
                >
                  重新检查
                </Button>
              ) : null
            }
          >
            {checkinView.phase === "online" || checkinView.phase === "checked_in" ? (
              <span className="m-usb-actions">
                <CheckCircle2 size={15} aria-hidden="true" />
                <span>{checkinView.text}</span>
              </span>
            ) : checkinView.phase === "waiting" || checkinView.phase === "ota_seen" ? (
              <Spinner size="sm" inline label={checkinView.text} />
            ) : (
              checkinView.text
            )}
          </Warn>
        )}
        <div className="m-usb-footer">
          <Button variant="sec" onClick={() => setStep(1)}>返回修改 Wi-Fi</Button>
          <Button variant="pri" id="xiaozhi-usb-next-board" onClick={resetBoardDraft}>
            配好下一台小智
          </Button>
        </div>
      </CardBlock>
    </Group>
  );
}
