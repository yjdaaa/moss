import { uploadRawFile } from "../api/client.js";
import { showAlert } from "../ui/appDialog.js";
import { extractDxfVectors, ignoredDxfSummary } from "../shared/engrave/dxfImport.js";
import {
  SVG_IMPORT_LIMITS,
  extractSvgVectors,
  handleWorkbenchSvgFile,
  isSvgFile,
  offerDrawVector,
} from "../shared/engrave/svgImport.js";
import { beginOwnedUpload } from "../shared/engrave/workbenchParams.js";

export const MAX_UPLOAD_BYTES = 20 * 1024 * 1024;
export const SUPPORTED_DROP_FORMATS_TEXT = "照片（PNG、JPG 等）、SVG、DXF 和 G 码（.gcode、.nc）";
export const MAKE_IMAGE_ACCEPT = "image/png,image/jpeg,image/bmp,image/gif,image/webp,image/svg+xml,.png,.jpg,.jpeg,.bmp,.gif,.webp,.svg";
export const MAKE_FILE_ACCEPT = ".svg,.dxf,.gcode,.nc,image/svg+xml";

const IMAGE_EXT_RE = /\.(png|jpe?g|bmp|gif|webp)$/i;
const GCODE_EXT_RE = /\.(gcode|nc)$/i;
const DXF_EXT_RE = /\.dxf$/i;
const DXF_MIME_SET = new Set(["image/vnd.dxf", "application/dxf", "application/x-dxf"]);

/** 按文件后缀与 MIME 分类，用于“打开文件”、“刻张照片”与首页拖放分流。 */
export function classifyMakeFile(file) {
  if (!file) return "unsupported";
  if (isSvgFile(file)) return "svg";
  const name = String(file.name || "");
  if (DXF_EXT_RE.test(name)) return "dxf";
  if (GCODE_EXT_RE.test(name)) return "gcode";
  if (IMAGE_EXT_RE.test(name)) return "image";
  const mime = String(file.type || "").toLowerCase();
  if (mime.startsWith("image/") && mime !== "image/svg+xml") return "image";
  return "unsupported";
}

/**
 * 首页点击「刻张照片」或「打开文件」直选文件后的纯分流决策：
 * - 复用 classifyMakeFile 与 MAX_UPLOAD_BYTES，不另写后缀判断；
 * - 照片（image 入口）与 G 码（file 入口）在大小合规时返回 `open_make`（带 `incomingFile` 打开弹层预览，绝不自动开刻）；
 * - SVG / DXF / 跨入口类型 / 超大 / 不支持格式返回 `route_direct`，直接交 `routeMakeFile` 本地清洗转画板或沿用现有提示，不闪空弹层。
 */
export function decideHomeMakePick(file, mode = "file") {
  const normalizedMode = mode === "image" ? "image" : "file";
  if (!file) return { action: "ignore", kind: "none", mode: normalizedMode };
  const kind = classifyMakeFile(file);
  const overLimit = Number(file.size || 0) > MAX_UPLOAD_BYTES;
  if (normalizedMode === "image" && kind === "image" && !overLimit) {
    return { action: "open_make", kind, mode: "image", file };
  }
  if (normalizedMode === "file" && kind === "gcode" && !overLimit) {
    return { action: "open_make", kind, mode: "file", file };
  }
  return { action: "route_direct", kind, mode: normalizedMode, file };
}

/**
 * 拖动悬停期间探测文件类型：只认浏览器明确给出的文件名或 MIME，拿不到或不确定时返回 `"unknown"` 不猜。
 */
export function classifyDragItem(dataTransfer) {
  if (!dataTransfer) return "unknown";
  const files = dataTransfer.files ? Array.from(dataTransfer.files) : [];
  if (files.length > 1) return "multiple";
  if (files.length === 1 && files[0]?.name) {
    return classifyMakeFile(files[0]);
  }
  const items = dataTransfer.items ? Array.from(dataTransfer.items) : [];
  const fileItems = items.filter((item) => item && item.kind === "file");
  if (fileItems.length > 1) return "multiple";
  if (fileItems.length === 1) {
    const mime = String(fileItems[0].type || "").toLowerCase().trim();
    if (!mime) return "unknown";
    if (mime === "image/svg+xml") return "svg";
    if (DXF_MIME_SET.has(mime)) return "dxf";
    if (mime.startsWith("image/")) return "image";
    return "unknown";
  }
  return "unknown";
}

/**
 * 本地解析并清洗 `.dxf` 文件后通过内存移交给创作画板：
 * 绝不调用 `/api/upload` 或 `/api/upload/raw` 上传到后端。
 */
export async function handleMakeDxfFile(
  file,
  {
    extractDxf = extractDxfVectors,
    offerVector = offerDrawVector,
    onNavigate = null,
    addLog = null,
    alert = showAlert,
    limits = SVG_IMPORT_LIMITS,
  } = {},
) {
  if (!file || !DXF_EXT_RE.test(String(file.name || ""))) return { handled: false };
  try {
    if (Number(file.size) > limits.maxBytes) {
      throw new Error(`DXF 文件太大（上限 ${Math.round(limits.maxBytes / 1024 / 1024)} MB），请先在 CAD 里简化`);
    }
    addLog?.("FILE", `正在本地解析 DXF 矢量图: ${file.name}...`, "info");
    const text = await file.text();
    const parsed = extractDxf(text, { limits });
    offerVector({
      name: file.name || "import.dxf",
      data: parsed.data,
      sizeMm: parsed.sizeMm,
      ignored: parsed.ignored,
      svg: parsed.svg,
      fromWorkbench: true,
      kind: "dxf",
    });
    const detail = ignoredDxfSummary(parsed.ignored);
    const sizeText = `${parsed.sizeMm.width.toFixed(1)} × ${parsed.sizeMm.height.toFixed(1)} mm`;
    addLog?.(
      "FILE",
      `已解析 DXF 矢量图 ${file.name}（${sizeText}${detail ? `；${detail}` : ""}），已转入创作画板按矢量规划`,
      detail ? "warn" : "ok",
    );
    onNavigate?.("/draw");
    return { handled: true, ok: true, parsed };
  } catch (error) {
    const msg = error?.message || String(error);
    addLog?.("FILE", `DXF 导入失败: ${msg}`, "error");
    alert?.(msg, { title: "无法导入 DXF 矢量图", tone: "warning" });
    return { handled: true, ok: false, error: msg };
  }
}

/**
 * 创作弹层统一文件分流器（【安全】）：
 * - `.svg` / `.dxf`：仅在浏览器内存清洗并移交画板，绝不上传后端；
 * - `.gcode` / `.nc`（仅 `mode="file"`）：限 20 MB 后上传解析；
 * - 位图（仅 `mode="image"`）：限 20 MB 后上传并生成本地缩略图；
 * - 其他后缀直接拒绝，绝不上传。
 */
export async function routeMakeFile(
  file,
  {
    mode = "file",
    uploadRaw = uploadRawFile,
    uploadSeqRef = null,
    ownerMountedRef = null,
    extractSvg = extractSvgVectors,
    extractDxf = extractDxfVectors,
    offerVector = offerDrawVector,
    onNavigate = null,
    addLog = null,
    alert = showAlert,
    limits = SVG_IMPORT_LIMITS,
    createObjectUrl = typeof URL !== "undefined" && typeof URL.createObjectURL === "function"
      ? (f) => URL.createObjectURL(f)
      : null,
  } = {},
) {
  if (!file) return { kind: "none", route: "none", ok: false };
  const kind = classifyMakeFile(file);

  if (kind === "svg") {
    const res = await handleWorkbenchSvgFile(file, {
      extractSvg,
      offerVector,
      onNavigate,
      addLog,
      alert,
      limits,
    });
    return { kind: "svg", route: "draw", ok: Boolean(res.ok), error: res.error || "" };
  }

  if (kind === "dxf") {
    const res = await handleMakeDxfFile(file, {
      extractDxf,
      offerVector,
      onNavigate,
      addLog,
      alert,
      limits,
    });
    return { kind: "dxf", route: "draw", ok: Boolean(res.ok), error: res.error || "" };
  }

  if (kind === "gcode") {
    if (mode === "image") {
      const msg = "这是 G 码刀路文件，请到「打开文件」里导入。";
      alert?.(msg, { title: "文件类型不匹配", tone: "info" });
      return { kind: "gcode", route: "rejected", ok: false, error: msg };
    }
    if (Number(file.size) > MAX_UPLOAD_BYTES) {
      const msg = "G-code 刀路文件过大（在线上传上限 20 MB）。";
      alert?.(msg, { title: "刀路超出大小限制", tone: "warning" });
      return { kind: "gcode", route: "rejected", ok: false, error: msg };
    }
    const stillCurrent = uploadSeqRef && ownerMountedRef ? beginOwnedUpload(uploadSeqRef, ownerMountedRef) : () => true;
    addLog?.("FILE", `正在上传刀路文件: ${file.name}...`, "info");
    try {
      const res = await uploadRaw(file, file.name);
      if (!stillCurrent()) return { kind: "gcode", route: "stale", ok: false };
      if (res?.ok && res.data?.success) {
        const filePath = res.data.result?.file_path || file.name;
        addLog?.("FILE", `已载入 G-code 刀路: ${file.name}`, "ok");
        return { kind: "gcode", route: "gcode", ok: true, filePath, fileName: file.name };
      }
      const err = res?.data?.result || "载入失败";
      addLog?.("FILE", `G-code 载入失败: ${err}`, "error");
      alert?.(err, { title: "G-code 载入失败", tone: "error" });
      return { kind: "gcode", route: "gcode", ok: false, error: err };
    } catch (err) {
      if (!stillCurrent()) return { kind: "gcode", route: "stale", ok: false };
      const msg = err?.message || String(err);
      addLog?.("FILE", `网络或系统异常: ${msg}`, "error");
      alert?.(msg, { title: "载入异常", tone: "error" });
      return { kind: "gcode", route: "gcode", ok: false, error: msg };
    }
  }

  if (kind === "image") {
    if (mode === "file") {
      const msg = "图片请使用「刻张照片」打开；「打开文件」支持 .svg、.dxf（转画板）和 .gcode、.nc（直接刻）。";
      alert?.(msg, { title: "请选矢量或 G 码文件", tone: "info" });
      return { kind: "image", route: "rejected", ok: false, error: msg };
    }
    if (Number(file.size) > MAX_UPLOAD_BYTES) {
      const msg = "图片文件过大（上限 20 MB），请先压缩分辨率后再上传。";
      alert?.(msg, { title: "图片超出大小限制", tone: "warning" });
      return { kind: "image", route: "rejected", ok: false, error: msg };
    }
    const stillCurrent = uploadSeqRef && ownerMountedRef ? beginOwnedUpload(uploadSeqRef, ownerMountedRef) : () => true;
    addLog?.("FILE", `正在上传素材: ${file.name}...`, "info");
    try {
      const res = await uploadRaw(file, file.name);
      if (!stillCurrent()) return { kind: "image", route: "stale", ok: false };
      if (res?.ok && res.data?.success) {
        const filePath = res.data.result?.file_path || file.name;
        const thumbUrl = createObjectUrl ? createObjectUrl(file) : res.data.result?.preview_url || "";
        addLog?.("FILE", `已保存至工作区: ${file.name}`, "ok");
        return { kind: "image", route: "image", ok: true, filePath, fileName: file.name, thumbUrl };
      }
      const err = res?.data?.result || "上传失败";
      addLog?.("FILE", `图片上传失败: ${err}`, "error");
      alert?.(err, { title: "图片上传失败", tone: "error" });
      return { kind: "image", route: "image", ok: false, error: err };
    } catch (err) {
      if (!stillCurrent()) return { kind: "image", route: "stale", ok: false };
      const msg = err?.message || String(err);
      addLog?.("FILE", `网络或系统异常: ${msg}`, "error");
      alert?.(msg, { title: "上传异常", tone: "error" });
      return { kind: "image", route: "image", ok: false, error: msg };
    }
  }

  const msg =
    mode === "image"
      ? "不支持的文件格式，请选 PNG、JPG、BMP、GIF、WebP 图片或 SVG 矢量图。"
      : "不支持的文件格式，请选 .svg、.dxf（转进画板）或 .gcode、.nc（直接雕刻）。";
  alert?.(msg, { title: "不支持的文件格式", tone: "warning" });
  return { kind: "unsupported", route: "rejected", ok: false, error: msg };
}
