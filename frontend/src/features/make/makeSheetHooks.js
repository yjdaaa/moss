import { useCallback, useEffect, useRef, useState } from "react";
import { routeMakeFile } from "../../engrave/makeFileRouter.js";
import { showAlert } from "../../ui/appDialog.js";

/**
 * 手机软键盘弹出时，根据 visualViewport 收缩弹层高度并把聚焦输入框滚入可视区。
 */
export function usePhoneViewportHeight(open, isPhone) {
  const [vvHeight, setVvHeight] = useState(null);

  useEffect(() => {
    if (!open || !isPhone || typeof window === "undefined" || !window.visualViewport) {
      setVvHeight(null);
      return undefined;
    }
    const vv = window.visualViewport;
    const sync = () => {
      setVvHeight(vv.height > 0 && vv.height < window.innerHeight - 60 ? Math.round(vv.height) : null);
      const active = document.activeElement;
      if (active && (active.tagName === "TEXTAREA" || active.tagName === "INPUT")) {
        active.scrollIntoView?.({ block: "nearest" });
      }
    };
    vv.addEventListener("resize", sync);
    return () => {
      vv.removeEventListener("resize", sync);
      setVvHeight(null);
    };
  }, [open, isPhone]);

  const handleInputFocus = useCallback(
    (e) => {
      if (!isPhone) return;
      const target = e.currentTarget;
      window.setTimeout(() => {
        target?.scrollIntoView?.({ block: "center", behavior: "smooth" });
      }, 120);
    },
    [isPhone],
  );

  return { vvHeight, handleInputFocus };
}

/**
 * 判断并消费来自外壳层的 `incomingFile`（`{ seq, file, mode }`）：
 * 仅在弹层打开、文件有效且该 `seq` 尚未处理过时返回待载入载荷，并立即登记已处理集合；
 * 同一 `seq` 在重渲染、StrictMode 双执行或弹层收起再打开后绝不重复处理。
 */
export function claimIncomingMakeFile(open, incomingFile, handledSeqs) {
  if (!open || !incomingFile || typeof incomingFile !== "object") return null;
  const { seq, file, mode } = incomingFile;
  if (typeof seq !== "number" || !Number.isFinite(seq) || !file) return null;
  if (handledSeqs.has(seq)) return null;
  handledSeqs.add(seq);
  return {
    seq,
    file,
    mode: mode === "image" ? "image" : "file",
  };
}

/**
 * 消费 `MakeSheet` 的 `incomingFile` 属性并转发给既有 `handleFileChange`。
 * `handledSeqsRef` 由外层常驻的 `MakeSheet` 持有，避免弹层收起再打开时重放旧 `seq`。
 */
export function useIncomingMakeFile({ open, incomingFile, handledSeqsRef, onFile }) {
  const onFileRef = useRef(onFile);
  onFileRef.current = onFile;
  const seq = incomingFile?.seq;
  const file = incomingFile?.file;
  const mode = incomingFile?.mode;

  useEffect(() => {
    if (!handledSeqsRef.current) {
      handledSeqsRef.current = new Set();
    }
    const claimed = claimIncomingMakeFile(open, { seq, file, mode }, handledSeqsRef.current);
    if (!claimed) return;
    void onFileRef.current?.(claimed.file, claimed.mode);
  }, [open, seq, file, mode, handledSeqsRef]);
}

/**
 * 创作弹层统一文件载入（含外部传入 `incomingFile` 消费与载入态追踪，避免首帧闪空态）。
 */
export function useMakeFileLoader({
  open,
  incomingFile,
  handledSeqsRef,
  imageUploadSeqRef,
  gcodeUploadSeqRef,
  ownerMountedRef,
  onLoadedImage,
  onLoadedGcode,
  onHandoffNavigate,
  onLog,
}) {
  const [uploadingFile, setUploadingFile] = useState(false);

  const handleFileChange = async (file, mode) => {
    if (!file) return;
    setUploadingFile(true);
    try {
      const result = await routeMakeFile(file, {
        mode,
        uploadSeqRef: mode === "image" ? imageUploadSeqRef : gcodeUploadSeqRef,
        ownerMountedRef,
        onNavigate: onHandoffNavigate,
        addLog: onLog,
        alert: showAlert,
      });
      if (!result.ok) return;
      if (result.route === "image") onLoadedImage(result, file);
      else if (result.route === "gcode") onLoadedGcode(result);
    } finally {
      setUploadingFile(false);
    }
  };

  useIncomingMakeFile({ open, incomingFile, handledSeqsRef, onFile: handleFileChange });

  const pendingIncoming = Boolean(
    open
    && incomingFile?.file
    && typeof incomingFile.seq === "number"
    && !handledSeqsRef.current?.has(incomingFile.seq),
  );

  return { loadingFile: uploadingFile || pendingIncoming, handleFileChange };
}
