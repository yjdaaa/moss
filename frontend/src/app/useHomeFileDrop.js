import { useCallback, useEffect, useRef, useState } from "react";
import { classifyDragItem, routeMakeFile } from "../engrave/makeFileRouter.js";
import { showAlert } from "../ui/appDialog.js";
import {
  decideDroppedFiles,
  hasBlockingDomOverlay,
  isFileDragEvent,
  isInsideExcalidrawTarget,
} from "./homeDropState.js";

const INITIAL_DRAG = Object.freeze({ active: false, kind: "unknown" });

/**
 * 桌面端整页文件拖放监听：
 * - 仅桌面端、停在首页且无弹窗/抽屉时激活首页拖放遮罩并接收文件；
 * - 照片 → MakeSheet(image)，G 码 → MakeSheet(file)，SVG/DXF → 本地清洗后进画板（绝不上传）；
 * - 其余页面或有弹窗时绝不接收，但阻止浏览器整页跳转到拖入文件；画板内 Excalidraw 自带拖放照常放行；
 * - 手机端不启用拖放遮罩与提示。
 */
export function useHomeFileDrop({
  phone = false,
  onHome = false,
  drawActive = false,
  blocked = false,
  onOpenMakeWithFile,
  onNavigate,
  onLog,
  onNotice,
}) {
  const [dragState, setDragState] = useState(INITIAL_DRAG);
  const dragDepthRef = useRef(0);
  const activeRef = useRef(false);

  const optsRef = useRef({
    phone,
    onHome,
    drawActive,
    blocked,
    onOpenMakeWithFile,
    onNavigate,
    onLog,
    onNotice,
  });
  optsRef.current = {
    phone,
    onHome,
    drawActive,
    blocked,
    onOpenMakeWithFile,
    onNavigate,
    onLog,
    onNotice,
  };

  const clearDrag = useCallback(() => {
    dragDepthRef.current = 0;
    if (activeRef.current) {
      activeRef.current = false;
      setDragState(INITIAL_DRAG);
    }
  }, []);

  const canAcceptHomeDrop = useCallback(() => {
    const o = optsRef.current;
    if (o.phone || !o.onHome || o.blocked) return false;
    return !hasBlockingDomOverlay();
  }, []);

  // 切离首页、弹出任何模态层或进入手机布局时，立即收起拖放遮罩
  useEffect(() => {
    if (phone || !onHome || blocked) {
      clearDrag();
    }
  }, [phone, onHome, blocked, clearDrag]);

  useEffect(() => {
    if (typeof window === "undefined") return undefined;

    const onDragEnter = (e) => {
      if (!isFileDragEvent(e.dataTransfer)) return;
      if (optsRef.current.drawActive && isInsideExcalidrawTarget(e.target)) return;
      if (!canAcceptHomeDrop()) return;
      e.preventDefault();
      dragDepthRef.current += 1;
      const detected = classifyDragItem(e.dataTransfer);
      if (!activeRef.current) {
        activeRef.current = true;
        setDragState({ active: true, kind: detected });
      } else if (detected !== "unknown") {
        setDragState((prev) => (prev.kind === detected ? prev : { active: true, kind: detected }));
      }
    };

    const onDragOver = (e) => {
      if (!isFileDragEvent(e.dataTransfer)) return;
      if (optsRef.current.drawActive && isInsideExcalidrawTarget(e.target)) return;
      if (canAcceptHomeDrop()) {
        e.preventDefault();
        try {
          e.dataTransfer.dropEffect = "copy";
        } catch {
          // 部分合成事件对象不允许写入 dropEffect
        }
        if (!activeRef.current) {
          dragDepthRef.current = Math.max(1, dragDepthRef.current);
          activeRef.current = true;
          setDragState({ active: true, kind: classifyDragItem(e.dataTransfer) });
        }
        return;
      }
      // 有弹窗或在其他页面：不接收，但阻止浏览器把当前页跳成拖入的文件
      if (!e.defaultPrevented) {
        e.preventDefault();
        try {
          e.dataTransfer.dropEffect = "none";
        } catch {
          // 忽略只读 dropEffect
        }
      }
    };

    const onDragLeave = (e) => {
      if (!activeRef.current) return;
      dragDepthRef.current = Math.max(0, dragDepthRef.current - 1);
      const leftWindow =
        e.relatedTarget === null
        && (e.clientX <= 0
          || e.clientY <= 0
          || e.clientX >= window.innerWidth
          || e.clientY >= window.innerHeight);
      if (dragDepthRef.current === 0 || leftWindow) {
        clearDrag();
      }
    };

    const onDrop = (e) => {
      if (!isFileDragEvent(e.dataTransfer)) return;
      if (optsRef.current.drawActive && isInsideExcalidrawTarget(e.target)) {
        clearDrag();
        return;
      }
      const wasAccepted = canAcceptHomeDrop();
      clearDrag();
      if (!wasAccepted) {
        if (!e.defaultPrevented) e.preventDefault();
        return;
      }
      e.preventDefault();
      const decision = decideDroppedFiles(e.dataTransfer?.files);
      if (decision.action === "ignore") return;
      if (decision.action === "reject") {
        optsRef.current.onNotice?.(decision.message);
        return;
      }
      if (decision.action === "make") {
        optsRef.current.onOpenMakeWithFile?.(decision.file, decision.mode);
        return;
      }
      if (decision.action === "vector") {
        void routeMakeFile(decision.file, {
          mode: "file",
          onNavigate: optsRef.current.onNavigate,
          addLog: optsRef.current.onLog,
          alert: showAlert,
        });
      }
    };

    const onKeyDown = (e) => {
      if (e.key === "Escape" && activeRef.current) {
        e.preventDefault();
        clearDrag();
      }
    };

    const onVisibility = () => {
      if (document.hidden) clearDrag();
    };

    window.addEventListener("dragenter", onDragEnter);
    window.addEventListener("dragover", onDragOver);
    window.addEventListener("dragleave", onDragLeave);
    window.addEventListener("drop", onDrop);
    window.addEventListener("dragend", clearDrag);
    window.addEventListener("blur", clearDrag);
    window.addEventListener("keydown", onKeyDown);
    document.addEventListener("visibilitychange", onVisibility);

    return () => {
      window.removeEventListener("dragenter", onDragEnter);
      window.removeEventListener("dragover", onDragOver);
      window.removeEventListener("dragleave", onDragLeave);
      window.removeEventListener("drop", onDrop);
      window.removeEventListener("dragend", clearDrag);
      window.removeEventListener("blur", clearDrag);
      window.removeEventListener("keydown", onKeyDown);
      document.removeEventListener("visibilitychange", onVisibility);
    };
  }, [canAcceptHomeDrop, clearDrag]);

  return {
    active: !phone && dragState.active,
    kind: dragState.kind,
    clearDrag,
  };
}
