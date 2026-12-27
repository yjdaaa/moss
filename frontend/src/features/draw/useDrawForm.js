import { useEffect, useRef, useState } from "react";
import { drawRequestMode, readDrawDefaultForm } from "../../shared/engrave/drawConnection.js";
import { useDeviceConnection } from "../../shared/device/useDeviceConnection.js";
import { useEngraveRoute } from "../../shared/engrave/useEngraveRoute.js";

/**
 * 创作画板表单、雕刻路线、自定义功率/速度/遍数、只刻选中开关与连接字段双向同步 Hook：
 * - 连接字段跟随全局 `useDeviceConnection`，修改时写回全局连接状态，不只改本地 `form`；
 * - `dirtyFormKeysRef` 记录本会话用户亲手改过的配置键，确保 `/api/draw/state` 恢复时不覆盖用户刚改的项。
 */
export function useDrawForm() {
  const {
    connectionMode,
    setConnectionMode,
    serialPort,
    setSerialPort,
    baudrate,
    setBaudrate,
    networkHost,
    setNetworkHost,
    telnetPort,
    setTelnetPort,
  } = useDeviceConnection();

  const [form, setForm] = useState(() => ({
    ...readDrawDefaultForm(),
    connection_mode: connectionMode,
    port: serialPort,
    baudrate: String(baudrate),
    network_host: networkHost,
    network_telnet_port: String(telnetPort),
  }));

  useEffect(() => {
    setForm((current) => {
      const nextBaud = String(baudrate);
      const nextTelnet = String(telnetPort);
      if (
        current.connection_mode === connectionMode
        && current.port === serialPort
        && current.baudrate === nextBaud
        && current.network_host === networkHost
        && current.network_telnet_port === nextTelnet
      ) {
        return current;
      }
      return {
        ...current,
        connection_mode: connectionMode,
        port: serialPort,
        baudrate: nextBaud,
        network_host: networkHost,
        network_telnet_port: nextTelnet,
      };
    });
  }, [connectionMode, serialPort, baudrate, networkHost, telnetPort]);

  const formRef = useRef(form);
  formRef.current = form;

  const dirtyFormKeysRef = useRef(new Set());

  const {
    route: engraveRoute,
    setRoute: setEngraveRoute,
    saving: engraveRouteSaving,
    readOnly: engraveRouteReadOnly,
  } = useEngraveRoute();
  const drawMode = drawRequestMode(engraveRoute, form.image_strategy);

  // 自定义功率 / 速度 / 遍数与「只刻选中图形」并入持久化 form（localStorage + /api/draw/state），重启恢复后预览不误报过期
  const customParams = form.custom_params === true || form.custom_params === "true";
  const customPower = String(form.custom_power ?? "40");
  const customFeed = String(form.custom_feed ?? "1500");
  const customPasses = String(form.custom_passes ?? "1");

  const setCustomParams = (next) => {
    dirtyFormKeysRef.current.add("custom_params");
    setForm((current) => {
      const prev = current.custom_params === true || current.custom_params === "true";
      const resolved = typeof next === "function" ? next(prev) : next;
      return { ...current, custom_params: resolved ? "true" : "false" };
    });
  };

  const setCustomPower = (next) => {
    dirtyFormKeysRef.current.add("custom_power");
    setForm((current) => ({
      ...current,
      custom_power: String(typeof next === "function" ? next(String(current.custom_power ?? "40")) : next),
    }));
  };

  const setCustomFeed = (next) => {
    dirtyFormKeysRef.current.add("custom_feed");
    setForm((current) => ({
      ...current,
      custom_feed: String(typeof next === "function" ? next(String(current.custom_feed ?? "1500")) : next),
    }));
  };

  const setCustomPasses = (next) => {
    dirtyFormKeysRef.current.add("custom_passes");
    setForm((current) => ({
      ...current,
      custom_passes: String(typeof next === "function" ? next(String(current.custom_passes ?? "1")) : next),
    }));
  };

  // 只刻选中的图形（矢量模式）：选区变化计入预览签名，开关本身随表单持久化
  const selectedOnly = form.selected_only === true || form.selected_only === "true";
  const setSelectedOnly = (next) => {
    dirtyFormKeysRef.current.add("selected_only");
    setForm((current) => {
      const prev = current.selected_only === true || current.selected_only === "true";
      const resolved = typeof next === "function" ? next(prev) : next;
      return { ...current, selected_only: resolved ? "true" : "false" };
    });
  };

  function updateForm(key, value) {
    if (key === "connection_mode") {
      setConnectionMode(value);
      return;
    }
    if (key === "port") {
      setSerialPort(value);
      return;
    }
    if (key === "baudrate") {
      setBaudrate(value);
      return;
    }
    if (key === "network_host") {
      setNetworkHost(value);
      return;
    }
    if (key === "network_telnet_port") {
      setTelnetPort(value);
      return;
    }
    dirtyFormKeysRef.current.add(key);
    setForm((current) => ({ ...current, [key]: value }));
  }

  function handleThicknessSelectChange(value) {
    updateForm("thickness_mm", value);
  }

  return {
    form,
    formRef,
    setForm,
    updateForm,
    handleThicknessSelectChange,
    dirtyFormKeysRef,
    engraveRoute,
    setEngraveRoute,
    engraveRouteSaving,
    engraveRouteReadOnly,
    drawMode,
    customParams,
    setCustomParams,
    customPower,
    setCustomPower,
    customFeed,
    setCustomFeed,
    customPasses,
    setCustomPasses,
    selectedOnly,
    setSelectedOnly,
  };
}
