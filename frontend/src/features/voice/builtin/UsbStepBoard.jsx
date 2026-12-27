import React from "react";
import { RefreshCw, Usb } from "lucide-react";
import { Button, CardBlock, Group, Pill, Spinner, Warn } from "../../../ui/index.js";
import { needsBoardIdentityWarning, usbOperationStageHint } from "./usbProvisionModel.js";
import { DEVICE_STATUS_LABELS } from "./useUsbProvision.js";

/** 第 1 步：插上 USB 线、选串口并读取小智板子。 */
export function UsbStepBoard({ usb }) {
  const {
    ports, laserBusy, selectedPort, selectPort, busy, busyElapsedSec, inspectData,
    portSelectRef, loadPorts, inspectBoard, recognizedXiaozhi, setStep,
  } = usb;
  const inspectStage = busy === "inspect" ? usbOperationStageHint("inspect", busyElapsedSec) : "";
  const selectedPortObj = ports.find((p) => p.port_name === selectedPort);

  return (
    <>
      <Group
        label="第 1 步 · 插上 USB 线并读取小智"
        note="自动跳过激光机串口；写入前先备份原配置并保留校准参数，写完自动回读校验，失败会恢复原样。读取会让板子重启一下。"
      >
        <CardBlock className="m-usb-block" data-usb-step-panel="board">
          <div className="m-usb-port-row">
            <select
              ref={portSelectRef}
              id="xiaozhi-usb-port-select"
              className="m-usb-select"
              aria-label="USB 串口"
              value={selectedPort}
              disabled={Boolean(busy) || ports.length === 0}
              onChange={(e) => selectPort(e.target.value)}
            >
              {ports.length === 0 ? (
                <option value="">
                  {busy === "ports" ? "正在扫描 USB 串口…" : "未检测到可用 USB 串口"}
                </option>
              ) : (
                ports.map((item) => (
                  <option
                    key={item.port_name}
                    value={item.port_name}
                    disabled={item.is_laser_port}
                  >
                    {item.port_name}
                    {item.description ? ` — ${item.description}` : ""}
                    {item.is_laser_port ? " [激光端口·已保护]" : ""}
                  </option>
                ))
              )}
            </select>
            <Button
              variant="sec"
              disabled={Boolean(busy)}
              busy={busy === "ports"}
              onClick={() => void loadPorts()}
              icon={<RefreshCw size={15} aria-hidden="true" />}
              title="重新扫描串口"
              id="xiaozhi-usb-refresh"
            >
              刷新
            </Button>
          </div>

          {needsBoardIdentityWarning(selectedPortObj) && (
            <Warn id="xiaozhi-usb-port-identity-warn">
              这个串口用的是 CH340 / CP210x 一类转换芯片，激光控制器也常用：点“读取”会让这个口上的板子重启一下，请确认插着的是小智而不是激光机。
            </Warn>
          )}

          {laserBusy && (
            <Warn>激光雕刻机正在执行任务，已暂停 USB 串口配网。</Warn>
          )}

          {inspectStage && (
            <div id="xiaozhi-usb-inspect-progress" role="status">
              <Spinner size="sm" inline label={inspectStage} />
            </div>
          )}

          <div className="m-usb-footer">
            <Button
              variant="pri"
              disabled={Boolean(busy) || !selectedPort || laserBusy}
              busy={busy === "inspect"}
              onClick={inspectBoard}
              icon={<Usb size={16} aria-hidden="true" />}
              id="xiaozhi-usb-inspect"
            >
              {busy === "inspect" ? "读取中…" : "读取板子配置"}
            </Button>
            {inspectData && recognizedXiaozhi && (
              <Button
                variant="sec"
                disabled={Boolean(busy)}
                id="xiaozhi-usb-next-wifi"
                onClick={() => setStep(1)}
              >
                下一步：选 Wi-Fi
              </Button>
            )}
          </div>
        </CardBlock>
      </Group>

      {inspectData && (
        <Group label="已读取的板子">
          <CardBlock className="m-usb-block">
            <div className="m-usb-board-meta" data-usb-board-chip="true">
              <span>
                <b>{inspectData.device?.chip}</b> · {inspectData.device?.flash_size} · MAC{" "}
                <code className="m-mono">{inspectData.device?.mac_address}</code>
              </span>
              <span>
                分区 <code className="m-mono">{inspectData.partition?.label}</code> ({inspectData.partition?.offset})
              </span>
              {inspectData.known_device && (
                <Pill tone="ok" className="m-usb-mini-pill">
                  MOSS：{inspectData.known_device.name || inspectData.known_device.device_id}（
                  {DEVICE_STATUS_LABELS[inspectData.known_device.status] || inspectData.known_device.status}）
                </Pill>
              )}
            </div>
            {!recognizedXiaozhi && (
              <Warn id="xiaozhi-usb-unrecognized-warn">
                该板卡中未检出小智固件特征，已禁止写入以防误刷非小智开发板。
              </Warn>
            )}
          </CardBlock>
        </Group>
      )}
    </>
  );
}
