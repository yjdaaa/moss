import React, { useRef, useState } from "react";
import { Button, Sheet } from "../ui/index.js";
import { trayActionCopy } from "../shared/lib/platform.js";
import "../ui/pages/tools.css";

export function CloseConfirmModal({ visible, onClose, onConfirm }) {
  // 关闭即卸载内层状态，防止取消后残留“完全退出+记住选择”在下次打开时误杀进程
  if (!visible) return null;
  return <CloseConfirmModalBody onClose={onClose} onConfirm={onConfirm} />;
}

function CloseConfirmModalBody({ onClose, onConfirm }) {
  const [selectedAction, setSelectedAction] = useState("tray");
  const [remember, setRemember] = useState(false);
  const cancelRef = useRef(null);
  const trayCopy = trayActionCopy();
  const handleConfirm = () => onConfirm(selectedAction, remember);

  return (
    <Sheet open layer="close" size="sm" title="关闭主窗口" headerLeft={null}
      id="close-confirm" onClose={onClose} initialFocusRef={cancelRef} className="m-tools-dialog"
      onKeyDown={(e) => {
        if (e.defaultPrevented || e.isComposing || e.keyCode === 229) return;
        if (e.key === "Enter" && selectedAction === "tray" && e.target?.tagName === "INPUT") {
          e.preventDefault();
          handleConfirm();
        }
      }}
      footer={
        <>
          <Button ref={cancelRef} onClick={onClose}>取消</Button>
          <Button variant={selectedAction === "exit" ? "danger" : "pri"} onClick={handleConfirm}>
            {selectedAction === "exit" ? "退出程序" : trayCopy.title}
          </Button>
        </>
      }
    >
      {[
        ["tray", trayCopy.title, trayCopy.modalDetail],
        ["exit", "完全退出程序", "停止激光任务与语音服务并直接退出程序"],
      ].map(([value, title, detail]) => (
        <label key={value} className="m-close-choice">
          <input type="radio" name="closeAction" value={value} checked={selectedAction === value}
            onChange={() => setSelectedAction(value)} />
          <span>{title}<small>{detail}</small></span>
        </label>
      ))}
      <label className="m-close-remember">
        <input type="checkbox" checked={remember} onChange={(e) => setRemember(e.target.checked)} />
        <span>记住我的选择，以后可在「设置 → 关窗口时」更改</span>
      </label>
    </Sheet>
  );
}
