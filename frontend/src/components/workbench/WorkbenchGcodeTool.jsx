import React, { useEffect, useRef } from "react";
import { Upload, X } from "lucide-react";
import { uploadRawFile } from "../../api/client.js";
import { showAlert } from "../../ui/appDialog.js";
import { beginOwnedUpload } from "../../shared/engrave/workbenchParams.js";

/** 雕刻工作台 ② 加工内容 · 已有 G 码：导入现有 .gcode / .nc 刀路文件。原样搬自 pages/HomePage.jsx（2026-11-16 按职责拆分） */
export function WorkbenchGcodeTool({
  addLog,
  uploadedGcodePath,
  setUploadedGcodePath,
  uploadedGcodeName,
  setUploadedGcodeName,
  uploadSeqRef: ownerUploadSeqRef = null,
  ownerMountedRef = null,
}) {
  // 上传序号与存活标志优先用状态拥有者（HomePage）传下来的：切换工具标签卸载本组件时，已发出的上传返回后
  // 仍写回拥有者状态；未传时（单独渲染）退回组件自己的
  const localSeqRef = useRef(0);
  const localMountedRef = useRef(true);
  useEffect(() => {
    localMountedRef.current = true;
    return () => {
      localMountedRef.current = false;
    };
  }, []);
  const uploadSeqRef = ownerUploadSeqRef || localSeqRef;
  const liveRef = ownerMountedRef || localMountedRef;
  return (
    <div className="tool-body wb-spacer">
      <div className="wb-spacer-2">
        <label className="wb-label-2">
          导入现有 G-code / NC 刀路文件 (.gcode / .nc)
        </label>
        <div className="wb-file-picker-row">
          <label className="btn btn-ghost wb-file-picker-btn" id="wb-gcode-picker-btn">
            <Upload size={14} aria-hidden="true" />
            <span>{uploadedGcodePath ? "更换 G-code 文件…" : "选择 G-code / NC 文件…"}</span>
            <input
              id="wb-gcode-file-input"
              type="file"
              accept=".gcode,.nc"
              onChange={async (e) => {
                const file = e.target.files?.[0];
                e.target.value = "";
                if (!file) return;
                if (file.size > 20 * 1024 * 1024) {
                  showAlert("G-code 刀路文件过大（在线上传上限 20 MB）。", {
                    title: "刀路超出大小限制",
                    tone: "warning",
                  });
                  return;
                }
                const stillCurrent = beginOwnedUpload(uploadSeqRef, liveRef);
                addLog("FILE", `正在上传刀路文件: ${file.name}...`, "info");
                try {
                  const res = await uploadRawFile(file, file.name);
                  if (!stillCurrent()) return;
                  if (res.ok && res.data?.success) {
                    setUploadedGcodePath(res.data.result?.file_path || file.name);
                    setUploadedGcodeName(file.name);
                    addLog("FILE", `已载入 G-code 刀路: ${file.name}`, "ok");
                  } else {
                    const err = res.data?.result || "载入失败";
                    addLog("FILE", `G-code 载入失败: ${err}`, "error");
                    showAlert(err, { title: "G-code 载入失败", tone: "error" });
                  }
                } catch (err) {
                  if (!stillCurrent()) return;
                  addLog("FILE", `网络或系统异常: ${err.message}`, "error");
                  showAlert(err.message, { title: "载入异常", tone: "error" });
                }
              }}
              className="sr-only-file file-input wb-field-6"
            />
          </label>
          {uploadedGcodePath && (
            <button
              type="button"
              id="wb-gcode-clear-btn"
              className="btn btn-ghost wb-file-clear-btn"
              onClick={() => {
                uploadSeqRef.current += 1;
                setUploadedGcodePath("");
                setUploadedGcodeName("");
              }}
              title="移除已载入的刀路文件"
              aria-label="移除已载入的刀路文件"
            >
              <X size={13} aria-hidden="true" />
              <span>移除</span>
            </button>
          )}
        </div>
        {uploadedGcodePath && (
          <div className="wb-box-2" id="wb-gcode-selected">
            ✓ 载入刀路: {uploadedGcodeName || uploadedGcodePath}
          </div>
        )}
      </div>
    </div>
  );
}
