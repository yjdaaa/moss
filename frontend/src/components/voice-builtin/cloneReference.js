import { voiceApi } from "../../voiceApi.js";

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
