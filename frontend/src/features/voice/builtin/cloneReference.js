import { voiceApi } from "../../../shared/voice/voiceApi.js";
import { showConfirm } from "../../../ui/appDialog.js";

const MAX_CLONE_WAV_BYTES = 7 * 1024 * 1024;

function readFileAsDataUrl(file) {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result || ""));
    reader.onerror = () => reject(new Error("读取本地录音文件失败"));
    reader.readAsDataURL(file);
  });
}

export async function uploadLocalCloneReference(file, transcript = "") {
  if (file.size > MAX_CLONE_WAV_BYTES) throw new Error("参考录音超过 7 MB，请截取 5 ~ 20 秒片段后再上传");
  return voiceApi.localTtsCloneManage({
    action: "upload",
    file_name: file.name || "reference.wav",
    audio_base64: await readFileAsDataUrl(file),
    transcript,
  });
}

/** 已配置参考录音时，上传新 WAV 前确认替换；返回 true 表示可以继续。 */
export function confirmReplaceCloneReference(currentName, newName) {
  return showConfirm(
    `替换当前参考录音「${currentName || "reference.wav"}」？旧录音会被删除、不能恢复，换成「${newName || "新录音"}」。`,
    { title: "替换参考录音？", tone: "warning", danger: true, defaultFocus: "cancel", confirmText: "替换录音" },
  );
}

/** 移除本机克隆参考录音前确认。 */
export function confirmRemoveCloneReference(currentName) {
  return showConfirm(
    `将删除本机克隆参考录音「${currentName || "reference.wav"}」和它的参考原话，不能恢复。移除后要重新上传录音才能用本机声音克隆。`,
    { title: "移除参考录音？", tone: "warning", danger: true, defaultFocus: "cancel", confirmText: "移除录音" },
  );
}
