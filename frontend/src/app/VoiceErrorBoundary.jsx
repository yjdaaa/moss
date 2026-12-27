import React from "react";
import { reportBoundaryError } from "../shared/lib/errorReport.js";
import { Button, CardBlock, Group, Warn } from "../ui/index.js";

/**
 * Prevent a voice plug-in/card render error from unmounting the entire desktop
 * shell. Do not expose raw exceptions here: they can contain user settings.
 */
export class VoiceErrorBoundary extends React.Component {
  constructor(props) {
    super(props);
    this.state = { failed: false };
  }

  static getDerivedStateFromError() {
    return { failed: true };
  }

  componentDidCatch(error) {
    // Log only the error class, never raw message/stack/voice credentials.
    console.error("语音中心渲染异常，已隔离该页面：", error?.name || "RenderError");
    reportBoundaryError(error);
  }

  render() {
    if (!this.state.failed) return this.props.children;
    return (
      <div className="m-page">
        <div className="m-page-in">
          <Group id="voice-render-error" role="alert">
            <CardBlock>
              <Warn tone="error" title="语音中心暂时无法显示">
                语音中心的某个模块发生了页面异常。其他页面仍可正常使用；这不代表设备已停止。
              </Warn>
              <div className="m-sub-actions">
                <Button variant="pri" onClick={() => this.setState({ failed: false })}>重试语音中心</Button>
                <Button variant="sec" onClick={() => this.props.onBack?.("/")}>{this.props.backLabel || "返回工作台"}</Button>
              </div>
            </CardBlock>
          </Group>
        </div>
      </div>
    );
  }
}
