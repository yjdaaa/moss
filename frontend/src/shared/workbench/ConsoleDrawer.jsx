import React, { useState, useEffect, useRef } from "react";
import { Button, Disclosure, Group, Row, Segmented } from "../../ui/index.js";
import { mcpPillState } from "../../state/mcpStatus.js";
import "./workbench.css";

export function ConsoleDrawer({
  logs = [],
  onClear,
  gcodeText = "",
  gcodeLineCount = 0,
  gcodeLoading = false,
  gcodeFileKey = "",
  onRequestGcode = null,
  currentLine = 0,
  totalLines = 0,
  mcpStatus = null,
  voiceStatus = null,
  onOpenVoice = null,
}) {
  const [activeTab, setActiveTab] = useState("console"); // console | mcp | gcode
  const [gcodeScrollTop, setGcodeScrollTop] = useState(0);
  const consoleFeedRef = useRef(null);
  const gcodeViewerRef = useRef(null);
  const isAutoScrollRef = useRef(true);
  const lastRequestedGcodeKeyRef = useRef("");

  const GCODE_ROW_HEIGHT = 22;
  const GCODE_OVERSCAN = 20;
  const GCODE_VIEWPORT_ROWS = 24;

  // 统一兼容「MOSS 内置服务」与「官方小智 MCP 桥」两条链路状态（与顶栏小智胶囊一致）
  const isBuiltinVoice = voiceStatus?.mode === "builtin";
  const mcpPill = mcpPillState(mcpStatus, voiceStatus);
  const isMcpOnline = mcpPill.key === "connected" || mcpPill.key === "waiting_device";
  const hasVoiceDevices = Number(voiceStatus?.device_sessions) > 0;
  const mcpEndpoint =
    mcpStatus?.endpoint || (onOpenVoice ? "未配置（在「设备 → 小智」填写小智接入地址）" : "未配置（在「设置」填写小智接入地址）");

  // 仅当 G 码标签页实际展开时才拆分 G-code 行，避免在终端视图下拆分几十 MB 的长文本
  const isGcodeViewOpen = activeTab === "gcode";
  const gcodeLines = React.useMemo(() => {
    if (!isGcodeViewOpen || !gcodeText) return [];
    return gcodeText.split("\n");
  }, [isGcodeViewOpen, gcodeText]);
  const displayGcodeLineCount = gcodeLines.length || gcodeLineCount || 0;

  // 切到「G 码行视图」或重算新刀路时按需懒加载完整 G-code 文本（同一文件只自动请求一次，防异常死循环）
  useEffect(() => {
    if (!isGcodeViewOpen) {
      lastRequestedGcodeKeyRef.current = "";
      return;
    }
    if (gcodeText || !gcodeFileKey || !onRequestGcode || gcodeLoading) return;
    if (lastRequestedGcodeKeyRef.current === gcodeFileKey) return;
    lastRequestedGcodeKeyRef.current = gcodeFileKey;
    void onRequestGcode();
  }, [isGcodeViewOpen, gcodeText, gcodeFileKey, gcodeLoading, onRequestGcode]);

  useEffect(() => {
    setGcodeScrollTop(0);
    if (gcodeViewerRef.current) {
      gcodeViewerRef.current.scrollTop = 0;
    }
  }, [gcodeText]);

  // 控制台自动吸底
  useEffect(() => {
    if (activeTab === "console" && consoleFeedRef.current && isAutoScrollRef.current) {
      consoleFeedRef.current.scrollTop = consoleFeedRef.current.scrollHeight;
    }
  }, [logs, activeTab]);

  // G-code 实时行高亮滚动跟随；切回 G 码标签页且未在跟随时恢复上次手动滚动偏移，避免新挂载容器 scrollTop=0 与虚拟窗口错位
  useEffect(() => {
    if (activeTab !== "gcode" || !gcodeViewerRef.current) return;
    if (currentLine > 0) {
      const targetScrollTop = Math.max(0, (currentLine - 5) * GCODE_ROW_HEIGHT);
      setGcodeScrollTop(targetScrollTop);
      gcodeViewerRef.current.scrollTo({
        top: targetScrollTop,
        behavior: "smooth",
      });
    } else if (gcodeViewerRef.current.scrollTop !== gcodeScrollTop) {
      gcodeViewerRef.current.scrollTop = gcodeScrollTop;
    }
  }, [currentLine, activeTab]); // eslint-disable-line react-hooks/exhaustive-deps

  const gcodeStartIdx = Math.max(
    0,
    Math.min(gcodeLines.length, Math.floor(gcodeScrollTop / GCODE_ROW_HEIGHT) - GCODE_OVERSCAN),
  );
  const gcodeEndIdx = Math.min(
    gcodeLines.length,
    gcodeStartIdx + GCODE_VIEWPORT_ROWS + GCODE_OVERSCAN * 2,
  );

  return (
    <div className="m-wb-console">
      <Segmented label="查看记录" value={activeTab} onChange={setActiveTab} options={[
        { value: "console", label: "终端" },
        { value: "gcode", label: "G 码" },
        { value: "mcp", label: "小智网关" },
      ]} />
      {Boolean(totalLines || displayGcodeLineCount) && <p className="m-gnote">G 码 [{currentLine}/{totalLines || displayGcodeLineCount} 行]</p>}
      {activeTab === "console" && (
        <>
          <div className="m-laser-feed" id="consoleFeed" ref={consoleFeedRef} role="log"
            onScroll={({ currentTarget: el }) => {
              isAutoScrollRef.current = el.scrollHeight - el.scrollTop - el.clientHeight < 30;
            }}>
            {!logs.length && "开始雕刻或探测设备后，这里显示与雕刻机的实时通信记录"}
            {logs.map((item, idx) => (
              <p key={idx} data-level={item.level}>
                <small>{item.time || "--:--:--"} [{item.tag || "HOST"}] </small>{item.message}
              </p>
            ))}
          </div>
          <Button onClick={onClear} disabled={!logs.length}>清空显示</Button>
        </>
      )}
      {activeTab === "mcp" && (
        <div id="drawer-mcp-panel">
          <Group label={mcpPill.text}>
            {isBuiltinVoice ? <>
              <Row title="内置服务" value={isMcpOnline ? "运行中（本机直连）" : "未启动"} />
              <Row title="小智连接" subtitle={voiceStatus.device_sessions == null ? "未连接（内置服务未启动）"
                : hasVoiceDevices ? "已连接（" + voiceStatus.device_sessions + " 台在线）" : "未连接（等待小智接入）"} />
            </> : <>
              <Row title="客户端标识" subtitle={mcpStatus?.client_info || "未知"} />
              <Row title="小智接入地址" subtitle={mcpEndpoint} />
              <Row title="协议版本" value={mcpStatus?.protocol_version || "未知"} />
              <Row title="连接状态" value={mcpPill.label} />
            </>}
            {onOpenVoice && <Row title="打开小智" onClick={onOpenVoice} chevron />}
          </Group>
          <Group label="AI 工具路由与安全门禁">
            <Row title="工具数量" value={mcpStatus?.tools_count ?? "未知"} />
            <Row title="核心调度能力" subtitle="雕刻任务调度（预览、开刻、走边框）" />
            <Row title="最新处理请求" subtitle={mcpStatus?.last_request || "未知"} />
            <Row title="发送门禁（固定规则）" subtitle={mcpStatus?.safety_gate || "发送前校验 G 码文件完整性，确保与确认时一致"} />
            <Row title="急停方式（固定规则）" subtitle={mcpStatus?.estop_channel || "急停走实时通道、不排队；发出指令后仍需现场确认停机"} />
            <Disclosure title="技术详情" summary="工具标识">
              <p className="m-gnote">调度工具标识：{mcpStatus?.core_tool || "laser_workflow_tool"}</p>
            </Disclosure>
          </Group>
          <Group label="最近事件">
            <Row title="已收到的帧数" value={mcpStatus?.messages_count ?? "未知"} />
            {mcpStatus?.recent_events?.map((event, i) => <Row key={i} title={event} />)}
          </Group>
        </div>
      )}

      {activeTab === "gcode" && (
        <div
          className="m-laser-lines"
          id="drawer-gcode-panel"
          aria-label="G 码行视图" role="region"
          ref={gcodeViewerRef}
          onScroll={(e) => setGcodeScrollTop(e.currentTarget.scrollTop)}
        >
          {gcodeLines.length === 0 ? (
            <div className="m-gnote">
              {gcodeLoading ? (
                "正在按需加载 G 码刀路…"
              ) : gcodeFileKey && onRequestGcode ? (
                <Button
                  onClick={() => {
                    lastRequestedGcodeKeyRef.current = gcodeFileKey;
                    void onRequestGcode();
                  }}
                >
                  重新加载 G 码刀路
                </Button>
              ) : (
                "暂无 G 码刀路数据，请先生成预览"
              )}
            </div>
          ) : (
            <div className="m-laser-list">
              {gcodeStartIdx > 0 && (
                <div style={{ height: gcodeStartIdx * GCODE_ROW_HEIGHT }} aria-hidden="true" />
              )}
              {gcodeLines.slice(gcodeStartIdx, gcodeEndIdx).map((lineText, offset) => {
                const idx = gcodeStartIdx + offset;
                const lineNum = idx + 1;
                const isCurrent = lineNum === currentLine;
                const isPassed = lineNum < currentLine;

                return (
                  <div key={idx} aria-current={isCurrent ? "step" : undefined} data-passed={isPassed}>
                    <span>{lineNum}</span>{lineText}
                  </div>
                );
              })}
              {gcodeEndIdx < gcodeLines.length && (
                <div style={{ height: (gcodeLines.length - gcodeEndIdx) * GCODE_ROW_HEIGHT }} aria-hidden="true" />
              )}
            </div>
          )}
        </div>
      )}
    </div>
  );
}
