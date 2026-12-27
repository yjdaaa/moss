import React from "react";
import { ArrowUp, History, Laptop, Lock, LockOpen, RefreshCw, ScanSearch, Trash2 } from "lucide-react";
import { Button, CardBlock, Chip, Field, Group, IconButton, LinkButton, Pill, Row, Warn } from "../../../ui/index.js";
import {
  filterScannedWifiForBoard,
  pinSavedWifiSlot,
  removeSavedWifiSlot,
  scanFilterLabel,
  utf8ByteLength,
  wifiBandLabel,
} from "./usbProvisionModel.js";
import { DEVICE_STATUS_LABELS } from "./useUsbProvision.js";

/** 第 2 步：选 Wi-Fi（本机当前、扫描附近、复用上次或调整已保存列表）。 */
export function UsbStepWifi({ usb }) {
  const {
    ports, selectedPort, selectPort, busy, inspectData, draft, lastWifi, wifiBusy, wifiNotice,
    wifiScan, setWifiScan, ssidInputRef, lastWifiActionRef, updateDraft, openWifiSettings,
    queryHostWifi, pickScannedWifi, useLastWrittenWifi, clearLastWifi, resetSavedSlots, setStep,
  } = usb;

  const boardChip = inspectData?.device?.chip || "";
  const scanView = Array.isArray(wifiScan) && wifiScan.length > 0
    ? filterScannedWifiForBoard(wifiScan, boardChip)
    : null;
  const ssidBytes = utf8ByteLength(draft.newSsid.trim());
  const ssidEdgeSpaces = draft.newSsid.trim() !== "" && draft.newSsid !== draft.newSsid.trim();
  const slotsModified =
    draft.savedSlots.length !== draft.originalSlotIds.length ||
    draft.savedSlots.some((item, idx) => item.slot !== draft.originalSlotIds[idx]);

  return (
    <>
      {inspectData && (
        <Group>
          <CardBlock className="m-usb-board-bar" data-usb-board-chip="true">
            <div className="m-usb-board-meta">
              <span>
                <b>{inspectData.device?.chip}</b> · MAC{" "}
                <code className="m-mono">{inspectData.device?.mac_address}</code>
              </span>
              {inspectData.known_device && (
                <Pill tone="ok" className="m-usb-mini-pill">
                  {inspectData.known_device.name || inspectData.known_device.device_id}（
                  {DEVICE_STATUS_LABELS[inspectData.known_device.status] || inspectData.known_device.status}）
                </Pill>
              )}
            </div>
            <div className="m-usb-actions">
              {ports.length > 1 && (
                <select
                  id="xiaozhi-usb-port-select"
                  className="m-usb-select"
                  style={{ width: "auto", minHeight: 34 }}
                  aria-label="USB 串口"
                  value={selectedPort}
                  disabled={Boolean(busy)}
                  onChange={(e) => selectPort(e.target.value)}
                >
                  {ports.map((item) => (
                    <option key={item.port_name} value={item.port_name} disabled={item.is_laser_port}>
                      {item.port_name}
                    </option>
                  ))}
                </select>
              )}
              <LinkButton onClick={() => setStep(0)} disabled={Boolean(busy)}>
                换板子
              </LinkButton>
            </div>
          </CardBlock>
        </Group>
      )}

      <Group label="第 2 步 · 选择要连接的 Wi-Fi" note="不添新 Wi-Fi 可以直接点下一步，只改已存顺序或连接地址。">
        <CardBlock className="m-usb-block">
          <div className="m-usb-chips">
            <Chip
              id="xiaozhi-wifi-use-current"
              icon={<Laptop size={14} aria-hidden="true" />}
              disabled={Boolean(busy) || Boolean(wifiBusy)}
              onClick={() => queryHostWifi("wifi_current")}
              title="读取这台电脑当前连接的 Wi-Fi 名称（不读密码）"
            >
              {wifiBusy === "wifi_current" ? "读取中…" : "用本机当前 Wi-Fi"}
            </Chip>
            <Chip
              id="xiaozhi-wifi-scan"
              icon={<ScanSearch size={14} aria-hidden="true" />}
              disabled={Boolean(busy) || Boolean(wifiBusy)}
              onClick={() => queryHostWifi("wifi_scan")}
              title="用这台电脑扫描附近的 Wi-Fi"
            >
              {wifiBusy === "wifi_scan" ? "扫描中…" : "扫描附近"}
            </Chip>
            {lastWifi?.ssid && draft.newSsid !== lastWifi.ssid && (
              <>
                <Chip
                  id="xiaozhi-wifi-use-last"
                  icon={<History size={14} aria-hidden="true" />}
                  disabled={Boolean(busy)}
                  onClick={useLastWrittenWifi}
                  title="填入本次内存会话中刚成功写入的 Wi-Fi 名称与密码（不落盘）"
                >
                  复用上次：{lastWifi.ssid}
                </Chip>
                <Chip
                  id="xiaozhi-wifi-clear-last"
                  disabled={Boolean(busy)}
                  onClick={clearLastWifi}
                  title="清除内存中暂存的上次 Wi-Fi 密码"
                >
                  清除记忆
                </Chip>
              </>
            )}
          </div>

          <div className="m-usb-block">
            <div className="m-usb-field-label">
              <label htmlFor="xiaozhi-wifi-ssid">Wi-Fi 名称（SSID）</label>
              {draft.newSsid.trim() && (
                <span className={ssidBytes > 32 ? "m-usb-byte-over m-num" : "m-usb-muted m-num"}>
                  {ssidBytes}/32 B
                </span>
              )}
            </div>
            <Field
              id="xiaozhi-wifi-ssid"
              ref={ssidInputRef}
              value={draft.newSsid}
              disabled={Boolean(busy)}
              clearable
              placeholder="输入 Wi-Fi 名称，或点上方按钮读取"
              onChange={(val) => updateDraft((prev) => ({ ...prev, newSsid: val }))}
            />
            {ssidEdgeSpaces && (
              <p className="m-usb-err" id="xiaozhi-wifi-ssid-spaces">
                名称首尾有空格，会按原样写入；不是路由器名字的一部分请删掉。
              </p>
            )}
          </div>

          {wifiNotice && (
            <Warn
              id="xiaozhi-wifi-notice"
              tone={wifiNotice.tone === "bad" ? "error" : wifiNotice.tone === "warn" ? "warn" : "info"}
              role={wifiNotice.tone === "bad" ? "alert" : "status"}
              action={
                (wifiNotice.settingsTarget || wifiNotice.recheck) ? (
                  <div className="m-usb-actions">
                    {wifiNotice.settingsTarget && (
                      <Button
                        size="sm"
                        variant="sec"
                        id="xiaozhi-wifi-open-settings"
                        onClick={() => openWifiSettings(wifiNotice.settingsTarget)}
                      >
                        去系统设置打开
                      </Button>
                    )}
                    {wifiNotice.recheck && (
                      <Button
                        size="sm"
                        variant="sec"
                        id="xiaozhi-wifi-recheck"
                        disabled={Boolean(busy) || Boolean(wifiBusy)}
                        onClick={() => queryHostWifi(lastWifiActionRef.current)}
                      >
                        重新检查
                      </Button>
                    )}
                  </div>
                ) : null
              }
            >
              {wifiNotice.text}
            </Warn>
          )}
        </CardBlock>
      </Group>

      {scanView && (
        <Group
          id="xiaozhi-wifi-scan-list"
          label={`附近的 Wi-Fi（${scanView.shown.length}）`}
        >
          <CardBlock className="m-usb-saved-head">
            <span className="m-usb-muted" id="xiaozhi-wifi-scan-filter">
              {scanFilterLabel(boardChip, scanView.hiddenCount)}
            </span>
            <div className="m-usb-actions">
              <Button
                size="sm"
                variant="sec"
                id="xiaozhi-wifi-rescan"
                busy={wifiBusy === "wifi_scan"}
                disabled={Boolean(busy) || Boolean(wifiBusy)}
                icon={<RefreshCw size={13} aria-hidden="true" />}
                onClick={() => queryHostWifi("wifi_scan")}
              >
                {wifiBusy === "wifi_scan" ? "扫描中…" : "重新扫描"}
              </Button>
              <LinkButton onClick={() => setWifiScan(null)}>收起</LinkButton>
            </div>
          </CardBlock>
          {scanView.shown.length === 0 ? (
            <Row title="附近没有这块板子能连的网络" subtitle="可以点“重新扫描”或直接手动输入" />
          ) : (
            <div className="m-usb-scan-list">
              {scanView.shown.map((network) => {
                const picked = network.ssid === draft.newSsid;
                return (
                  <Row
                    key={network.ssid}
                    data-usb-scan-item="true"
                    leading={network.secure === false
                      ? <LockOpen size={15} aria-label="开放网络" />
                      : <Lock size={15} aria-label="加密网络" />}
                    title={<span data-usb-scan-ssid="true">{network.ssid}</span>}
                    subtitle={
                      <span className="m-usb-scan-tags">
                        {network.current && <Pill tone="ok" className="m-usb-mini-pill">电脑当前</Pill>}
                        {network.bands.length === 0 ? (
                          <Pill className="m-usb-mini-pill">频段未知</Pill>
                        ) : (
                          network.bands.map((band) => (
                            <Pill key={band} className="m-usb-mini-pill">{wifiBandLabel(band)}</Pill>
                          ))
                        )}
                        {network.wpa3_only === true && (
                          <Pill tone="warn" className="m-usb-mini-pill" title="部分小智 ESP32 固件只支持 WPA2，纯 WPA3 可能连不上">
                            仅 WPA3
                          </Pill>
                        )}
                        {Number.isInteger(network.signal) && (
                          <span className="m-num">信号 {network.signal}%</span>
                        )}
                      </span>
                    }
                    selected={picked}
                    disabled={Boolean(busy)}
                    onClick={() => pickScannedWifi(network)}
                  />
                );
              })}
            </div>
          )}
        </Group>
      )}

      <Group label="板子里已保存的 Wi-Fi">
        {slotsModified && (
          <CardBlock className="m-usb-saved-head">
            <span className="m-usb-muted">列表已调整，写入后生效</span>
            <LinkButton disabled={Boolean(busy)} onClick={resetSavedSlots}>恢复读取前顺序</LinkButton>
          </CardBlock>
        )}
        {draft.savedSlots.length === 0 ? (
          <Row title={inspectData ? "板子里还没有保存过 Wi-Fi" : "尚未读取板子"} />
        ) : (
          draft.savedSlots.map((slot, index) => (
            <Row
              key={`${slot.slot}-${slot.ssid}`}
              data-usb-saved-item="true"
              title={slot.ssid}
              subtitle={
                <span className="m-usb-scan-tags">
                  {index === 0 && <Pill tone="ok" className="m-usb-mini-pill">首选</Pill>}
                  <Pill className="m-usb-mini-pill">{slot.has_password ? "已存密码" : "无密码"}</Pill>
                </span>
              }
              trailing={
                <div className="m-usb-actions">
                  <IconButton
                    size="sm"
                    shape="square"
                    disabled={Boolean(busy) || index === 0}
                    label={`置顶 ${slot.ssid}`}
                    title="设为首选（置顶）"
                    onClick={() => updateDraft((prev) => ({ ...prev, savedSlots: pinSavedWifiSlot(prev.savedSlots, index) }))}
                  >
                    <ArrowUp size={15} aria-hidden="true" />
                  </IconButton>
                  <IconButton
                    size="sm"
                    shape="square"
                    disabled={Boolean(busy)}
                    label={`删除 ${slot.ssid}`}
                    title="从列表移除"
                    onClick={() => updateDraft((prev) => ({ ...prev, savedSlots: removeSavedWifiSlot(prev.savedSlots, index) }))}
                  >
                    <Trash2 size={15} aria-hidden="true" />
                  </IconButton>
                </div>
              }
            />
          ))
        )}
      </Group>

      <div className="m-usb-footer">
        <Button variant="sec" disabled={Boolean(busy)} onClick={() => setStep(0)}>
          上一步
        </Button>
        <Button
          variant="pri"
          disabled={Boolean(busy)}
          id="xiaozhi-usb-next-write"
          onClick={() => setStep(2)}
        >
          下一步：填密码并写入
        </Button>
      </div>
    </>
  );
}
