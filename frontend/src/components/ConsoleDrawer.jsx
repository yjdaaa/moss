import React, { useState, useEffect, useRef } from "react";
import {
  Terminal,
  Radio,
  FileCode,
  Trash2,
  Cpu,
  Wifi,
  WifiOff,
  ChevronDown,
} from "lucide-react";
import { readFoldOpen, writeFoldOpen } from "../shared/lib/foldState.js";
import { mcpPillState } from "../state/mcpStatus.js";

const DRAWER_FOLD_ID = "wb-console-drawer";
const PILL_TONE_CLASS = {
  unconfigured: "ob-pill--off",
  disconnected: "ob-pill--bad",
  waiting_device: "ob-pill--warn",
  connected: "ob-pill--ok",
};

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
  const [open, setOpen] = useState(() => readFoldOpen(DRAWER_FOLD_ID, true));
  const [gcodeScrollTop, setGcodeScrollTop] = useState(0);
  const consoleFeedRef = useRef(null);
  const gcodeViewerRef = useRef(null);
  const isAutoScrollRef = useRef(true);
  const lastRequestedGcodeKeyRef = useRef("");

  const selectTab = (nextTab) => {
    setActiveTab(nextTab);
    if (!open) {
      setOpen(true);
      writeFoldOpen(DRAWER_FOLD_ID, true);
    }
  };

  const toggleOpen = () => {
    setOpen((prev) => {
      const next = !prev;
      writeFoldOpen(DRAWER_FOLD_ID, next);
      return next;
    });
  };

  const GCODE_ROW_HEIGHT = 22;
  const GCODE_OVERSCAN = 20;
  const GCODE_VIEWPORT_ROWS = 24;

  // 统一兼容「MOSS 内置服务」与「官方小智 MCP 桥」两条链路状态（与顶栏小智胶囊一致）
  const isBuiltinVoice = voiceStatus?.mode === "builtin";
  const mcpPill = mcpPillState(mcpStatus, voiceStatus);
  const isMcpConfigured = isBuiltinVoice ? true : Boolean(mcpStatus?.configured);
  const isMcpOnline = mcpPill.key === "connected" || mcpPill.key === "waiting_device";
  const hasVoiceDevices = Number(voiceStatus?.device_sessions) > 0;
  const mcpEndpoint =
    mcpStatus?.endpoint || (onOpenVoice ? "未配置（在语音中心填写官方接入点）" : "未配置（在偏好设置填写接入点）");

  // 仅当 G 码标签页实际展开时才拆分 G-code 行，避免在终端视图下拆分几十 MB 的长文本
  const isGcodeViewOpen = open && activeTab === "gcode";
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
    if (open && activeTab === "console" && consoleFeedRef.current && isAutoScrollRef.current) {
      consoleFeedRef.current.scrollTop = consoleFeedRef.current.scrollHeight;
    }
  }, [logs, activeTab, open]);

  // G-code 实时行高亮滚动跟随；切回 G 码标签页且未在跟随时恢复上次手动滚动偏移，避免新挂载容器 scrollTop=0 与虚拟窗口错位
  useEffect(() => {
    if (!open || activeTab !== "gcode" || !gcodeViewerRef.current) return;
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
  }, [currentLine, activeTab, open]); // eslint-disable-line react-hooks/exhaustive-deps

  const gcodeStartIdx = Math.max(
    0,
    Math.min(gcodeLines.length, Math.floor(gcodeScrollTop / GCODE_ROW_HEIGHT) - GCODE_OVERSCAN),
  );
  const gcodeEndIdx = Math.min(
    gcodeLines.length,
    gcodeStartIdx + GCODE_VIEWPORT_ROWS + GCODE_OVERSCAN * 2,
  );

  // 格式化 Tag 色彩类
  const getTagClass = (tag = "") => {
    const t = tag.toUpperCase();
    if (t.includes("DISPATCH") || t.includes("STREAM")) return "tag-cyan";
    if (t.includes("SUCCESS") || t.includes("OK")) return "tag-green";
    if (t.includes("ESTOP") || t.includes("ERROR") || t.includes("ALARM") || t.includes("CANCEL")) return "tag-red";
    if (t.includes("GRBL") || t.includes("DEVICE") || t.includes("GATE") || t.includes("SERIAL")) return "tag-yellow";
    if (t.includes("MCP") || t.includes("AI") || t.includes("PREVIEW")) return "tag-purple";
    if (t.includes("FILE") || t.includes("GCODE")) return "tag-blue";
    return "tag-blue";
  };

  const getMsgClass = (level = "info") => {
    if (level === "ok" || level === "success") return "msg-success";
    if (level === "error" || level === "fail") return "msg-error";
    if (level === "warn") return "msg-warn";
    return "msg-info";
  };

  return (
    <div className="bottom-drawer" id="bottomDrawer" data-collapsed={open ? "false" : "true"}>
      {/* 抽屉导航 Tab 栏 */}
      <div className="drawer-nav">
        <div className="drawer-tabs" role="tablist" aria-label="底部控制台视图">
          <button
            type="button"
            role="tab"
            aria-selected={open && activeTab === "console"}
            aria-controls="consoleFeed"
            className={`drawer-tab ${open && activeTab === "console" ? "active" : ""}`}
            onClick={() => selectTab("console")}
            id="tab-console-feed"
          >
            <Terminal size={13} className="drawer-icon" aria-hidden="true" />
            <span title="通信终端与状态监控">终端</span>
          </button>

          <button
            type="button"
            role="tab"
            aria-selected={open && activeTab === "mcp"}
            aria-controls="drawer-mcp-panel"
            className={`drawer-tab ${open && activeTab === "mcp" ? "active" : ""}`}
            onClick={() => selectTab("mcp")}
            id="tab-mcp-bridge"
          >
            <Radio size={13} className="drawer-icon" aria-hidden="true" />
            <span title={`小智语音与网关状态（${mcpPill.label}）`}>小智网关</span>
            <span className={`drawer-mcp-dot${isMcpOnline ? " is-online" : ""}`} aria-hidden="true" />
          </button>

          <button
            type="button"
            role="tab"
            aria-selected={open && activeTab === "gcode"}
            aria-controls="drawer-gcode-panel"
            className={`drawer-tab ${open && activeTab === "gcode" ? "active" : ""}`}
            onClick={() => selectTab("gcode")}
            id="tab-gcode-view"
          >
            <FileCode size={13} className="drawer-icon" aria-hidden="true" />
            <span title="G-CODE 实时行视图">G 码行视图</span>
            {displayGcodeLineCount > 0 && (
              <span className="drawer-text">
                [{currentLine}/{displayGcodeLineCount} 行]
              </span>
            )}
          </button>
        </div>

        <div className="drawer-row">
          {/* 辅助工具：清空控制台日志 */}
          {open && activeTab === "console" && onClear && logs.length > 0 && (
            <button
              type="button"
              className="btn btn-ghost drawer-btn"
              onClick={onClear}
              title="清空控制台日志"
            >
              <Trash2 size={12} className="drawer-icon-2" aria-hidden="true" />
              清空终端
            </button>
          )}

          <button
            type="button"
            className="btn btn-ghost drawer-fold-btn"
            id="drawer-fold-toggle"
            aria-expanded={open}
            onClick={toggleOpen}
            title={open ? "收起底部控制台" : "展开底部控制台"}
          >
            <ChevronDown size={13} className="drawer-fold-chevron" aria-hidden="true" />
            <span>{open ? "收起" : "展开"}</span>
          </button>
        </div>
      </div>

      {/* Tab 1: 通信终端与状态监控 */}
      {open && activeTab === "console" && (
        <div
          className="console-feed"
          id="consoleFeed"
          role="tabpanel"
          aria-labelledby="tab-console-feed"
          ref={consoleFeedRef}
          onScroll={(e) => {
            const { scrollTop, scrollHeight, clientHeight } = e.currentTarget;
            // 距离底部 30px 内认为是在底部
            isAutoScrollRef.current = scrollHeight - scrollTop - clientHeight < 30;
          }}
        >
          {logs.length === 0 ? (
            <div className="console-empty">
              开始雕刻或探测设备后，这里显示与雕刻机的实时通信记录
            </div>
          ) : (
            logs.map((item, idx) => (
              <div key={idx} className="console-line">
                <span className="console-time">{item.time || "--:--:--"}</span>
                <span className={`console-tag ${getTagClass(item.tag)}`}>
                  [{item.tag || "HOST"}]
                </span>
                <span className={`console-msg ${getMsgClass(item.level)}`}>
                  {item.message}
                </span>
              </div>
            ))
          )}
        </div>
      )}

      {/* Tab 2: 小智语音与网关状态 */}
      {open && activeTab === "mcp" && (
        <div className="mcp-bridge-panel" id="drawer-mcp-panel" role="tabpanel" aria-labelledby="tab-mcp-bridge">
          <div className="drawer-grid">
            <div className="mcp-card">
              <div className="mcp-card-header">
                <div className="drawer-row-2">
                  {isMcpOnline ? (
                    <Wifi size={16} className="drawer-icon-3" />
                  ) : (
                    <WifiOff size={16} className="drawer-icon-4" />
                  )}
                  <span className="drawer-text-2">{isBuiltinVoice ? "内置服务与小智" : "官方小智协议网关"}</span>
                </div>
                <span className={`ob-pill ${PILL_TONE_CLASS[mcpPill.key] || "ob-pill--off"}`}>
                  {isBuiltinVoice
                    ? hasVoiceDevices
                      ? "小智已连接"
                      : voiceStatus?.device_sessions === 0
                        ? "服务运行 · 待小智"
                        : "服务未启动"
                    : mcpPill.label}
                </span>
              </div>
              <div className="mcp-card-body">
                {isBuiltinVoice ? (
                  <>
                    <div className="mcp-row">
                      <span className="mcp-label">内置服务</span>
                      <span className={`mcp-val ${isMcpOnline ? "mcp-val--online" : "mcp-val--offline"}`}>
                        {isMcpOnline ? "运行中（本机直连）" : "未启动"}
                      </span>
                    </div>
                    <div className="mcp-row">
                      <span className="mcp-label">小智连接</span>
                      <span className={`mcp-val ${hasVoiceDevices ? "mcp-val--online" : "mcp-val--offline"}`}>
                        {voiceStatus?.device_sessions == null
                          ? "未连接（内置服务未启动）"
                          : hasVoiceDevices
                            ? `已连接（${voiceStatus.device_sessions} 台在线）`
                            : "未连接（等待小智接入）"}
                      </span>
                    </div>
                    {onOpenVoice && (
                      <div className="mcp-row">
                        <span className="mcp-label">语音与设备管理</span>
                        <button type="button" className="btn btn-ghost drawer-btn-2" onClick={onOpenVoice}>
                          打开语音中心
                        </button>
                      </div>
                    )}
                  </>
                ) : (
                  <>
                    <div className="mcp-row">
                      <span className="mcp-label">客户端标识</span>
                      <span className="mcp-val mono drawer-text-3">
                        {mcpStatus?.client_info || "—"}
                      </span>
                    </div>
                    <div className="mcp-row">
                      <span className="mcp-label">网关端点</span>
                      <span className="mcp-val mono drawer-text-4">{mcpEndpoint}</span>
                    </div>
                    <div className="mcp-row">
                      <span className="mcp-label">协议版本</span>
                      <span className="mcp-val mono">{mcpStatus?.protocol_version ? `MCP ${mcpStatus.protocol_version}` : "未知（尚未握手）"}</span>
                    </div>
                    <div className="mcp-row">
                      <span className="mcp-label">连接状态</span>
                      <span className={`mcp-val ${isMcpOnline ? "mcp-val--online" : "mcp-val--offline"}`}>
                        {isMcpOnline ? "已连接接入点" : isMcpConfigured ? "未连接（正在重连或接入点不可达）" : "未配置"}
                      </span>
                    </div>
                    {onOpenVoice && !isMcpConfigured && (
                      <div className="mcp-row">
                        <span className="mcp-label">配置入口</span>
                        <button type="button" className="btn btn-ghost drawer-btn-2" onClick={onOpenVoice}>
                          去语音中心配置
                        </button>
                      </div>
                    )}
                  </>
                )}
              </div>
            </div>

            <div className="mcp-card">
              <div className="mcp-card-header">
                <div className="drawer-row-2">
                  <Cpu size={16} className="drawer-icon-5" />
                  <span className="drawer-text-2">AI 工具路由与安全门禁</span>
                </div>
                <span className="ob-pill ob-pill--info">{mcpStatus?.tools_count ?? "—"} 项工具</span>
              </div>
              <div className="mcp-card-body">
                <div className="mcp-row">
                  <span className="mcp-label">核心调度工具（固定）</span>
                  <span className="mcp-val mono">{mcpStatus?.core_tool || "laser_workflow_tool"}</span>
                </div>
                <div className="mcp-row">
                  <span className="mcp-label">最新处理请求</span>
                  <span className="mcp-val mono drawer-text-5">
                    {mcpStatus?.last_request || "—"}
                  </span>
                </div>
                <div className="mcp-row">
                  <span className="mcp-label">发送门禁（固定规则）</span>
                  <span className="mcp-val drawer-icon-5">
                    {mcpStatus?.safety_gate || "发送前校验 G-code 文件完整性，确保与确认时一致"}
                  </span>
                </div>
                <div className="mcp-row">
                  <span className="mcp-label">急停方式（固定规则）</span>
                  <span className="mcp-val drawer-icon-4">
                    {mcpStatus?.estop_channel || "急停走实时通道、不排队；发出指令后仍需现场确认停机"}
                  </span>
                </div>
              </div>
            </div>
          </div>

          {/* 真实 JSON-RPC 交互流审计终端 */}
          <div className="drawer-spacer">
            <div className="drawer-row-3">
              <span className="drawer-text-6">
                小智实时交互记录
              </span>
              <span className="drawer-text-7">
                已收到: {mcpStatus?.messages_count ?? 0} 帧
              </span>
            </div>
            <div className="console-feed drawer-box">
              {mcpStatus?.recent_events && mcpStatus.recent_events.length > 0 ? (
                mcpStatus.recent_events.map((evt, i) => (
                  <div key={i} className="console-line drawer-box-2">
                    <span className="console-msg drawer-text-8">
                      {evt}
                    </span>
                  </div>
                ))
              ) : (
                <div className="console-empty drawer-spacer-2">
                  暂无小智工具交互记录
                </div>
              )}
            </div>
          </div>
        </div>
      )}

      {/* Tab 3: G-CODE 实时行视图（虚拟滚动，10 万行光栅刀路只挂载可视区行） */}
      {open && activeTab === "gcode" && (
        <div
          className="gcode-viewer-container"
          id="drawer-gcode-panel"
          role="tabpanel"
          aria-labelledby="tab-gcode-view"
          ref={gcodeViewerRef}
          onScroll={(e) => setGcodeScrollTop(e.currentTarget.scrollTop)}
        >
          {gcodeLines.length === 0 ? (
            <div className="console-empty">
              {gcodeLoading ? (
                "正在按需加载 G-code 刀路..."
              ) : gcodeFileKey && onRequestGcode ? (
                <button
                  type="button"
                  className="btn btn-ghost drawer-btn"
                  onClick={() => {
                    lastRequestedGcodeKeyRef.current = gcodeFileKey;
                    void onRequestGcode();
                  }}
                >
                  重新加载 G-code 刀路
                </button>
              ) : (
                "暂无 G-code 刀路数据，请先计算加工轨迹"
              )}
            </div>
          ) : (
            <div className="gcode-lines-list">
              {gcodeStartIdx > 0 && (
                <div style={{ height: gcodeStartIdx * GCODE_ROW_HEIGHT }} aria-hidden="true" />
              )}
              {gcodeLines.slice(gcodeStartIdx, gcodeEndIdx).map((lineText, offset) => {
                const idx = gcodeStartIdx + offset;
                const lineNum = idx + 1;
                const isCurrent = lineNum === currentLine;
                const isPassed = lineNum < currentLine;

                return (
                  <div
                    key={idx}
                    className={`gcode-line ${isCurrent ? "active-line" : ""} ${isPassed ? "passed-line" : ""}`}
                  >
                    <span className="gcode-lineno">{lineNum}</span>
                    <span className="gcode-pointer">{isCurrent ? "►" : " "}</span>
                    <span className="gcode-code">{lineText}</span>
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
