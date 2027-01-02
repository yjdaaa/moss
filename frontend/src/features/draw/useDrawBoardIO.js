import { fitDrawContent } from "./fitDrawContent.js";
import { useCallback, useEffect, useRef } from "react";
import { convertToExcalidrawElements, exportToBlob, getCommonBounds, newElementWith, restoreElements } from "@excalidraw/excalidraw";
import { apiFetch } from "../../api/client.js";
import { showAlert } from "../../ui/appDialog.js";
import {
  computeSceneRevision,
  drawInkExportMode,
  hasSceneImageElements,
  parseImportedSceneJson,
} from "../../shared/engrave/drawConnection.js";
import {
  DRAW_REFERENCE_EVENT,
  drawReferenceSkeleton,
  isDrawReferenceElement,
  isTemporaryDrawReferenceElement,
  stripTemporaryDrawReferences,
  takeDrawReference,
} from "../../shared/engrave/drawReference.js";
import { computeDrawElementsBounds, needsDrawImageFrame, serializeDrawLayersState } from "./drawLayers.js";
import { extractDxfVectors, ignoredDxfSummary } from "../../shared/engrave/dxfImport.js";
import { getLaserExportDimensions } from "./laserExportDimensions.js";
import { prepareRasterExportElements } from "./rasterInkElements.js";
import { exportFile, savedMessage } from "../../shared/lib/saveFile.js";
import {
  DRAW_VECTOR_EVENT,
  MIN_VECTOR_IMAGE_MM,
  SVG_CANVAS_PX_PER_MM,
  SVG_IMPORT_LIMITS,
  extractSvgVectors,
  svgDataUrl,
  svgImportNotice,
  takeDrawVector,
} from "../../shared/engrave/svgImport.js";
import { blobToDataUrl } from "./blobToDataUrl.js";

export { blobToDataUrl };

/**
 * 元素外框只到线条中心，留白要补上越出去的部分（画板单位，4 单位 = 1 mm）。只有图片和文字时不留白。
 * 普通线条是半个线宽；手写笔迹压得最重时半径约 4.1 倍线宽；箭头头部和手绘抖动再各留一点。
 * 宁可多留零点几毫米，也不切线。
 */
function strokePadding(elements) {
  return elements.reduce((padding, el) => {
    if (el.type === "image" || el.type === "text") return padding;
    if (el.type === "freedraw") return Math.max(padding, 4.25 * el.strokeWidth);
    const dash = el.strokeStyle === "solid" ? 0 : 0.5;
    const head = el.startArrowhead || el.endArrowhead ? 10 : 0;
    return Math.max(padding, el.strokeWidth / 2 + dash + head + 3 * (el.roughness || 0));
  }, 0);
}

async function exportFramedImage(options) {
  const elements = restoreElements(options.elements, null);
  const bounds = getCommonBounds(elements);
  const exportPadding = strokePadding(elements);
  let frame;
  const blob = await exportToBlob({
    ...options,
    exportPadding,
    getDimensions(width, height) {
      frame = { x: bounds[0] - exportPadding, y: bounds[1] - exportPadding, width, height };
      return getLaserExportDimensions(width, height);
    },
  });
  return { blob, frame };
}

/** 从 `/preview?path=...` 下载地址取出文件名；取不到时用默认名 */
function fileNameFromUrl(url, fallback) {
  try {
    const parsed = new URL(url, "http://localhost");
    const path = parsed.searchParams.get("path") || parsed.pathname;
    const name = path.split(/[\\/]/).pop();
    return name && name.includes(".") ? name : fallback;
  } catch {
    return fallback;
  }
}

/**
 * 创作画板的场景 JSON / SVG / DXF / 摄像头参考底图导入，以及 PNG / 场景 JSON / 刀路文件导出。
 */
export function useDrawBoardIO({
  excalidrawAPI,
  excalidrawApiRef,
  sceneDirtyRef,
  drawMode,
  imageMode,
  setSceneRev,
  setHasSceneImages,
  setStatus,
  maxWidthMm = null,
  layersState = null,
  onImportLayers = null,
}) {
  const handleImportSceneFile = async (event) => {
    const file = event.target.files?.[0];
    event.target.value = "";
    if (!file || !excalidrawAPI) return;
    try {
      const text = await file.text();
      const parsed = parseImportedSceneJson(text);
      if (parsed.error) {
        setStatus(`导入场景失败：${parsed.error}`);
        void showAlert(parsed.error, { title: "无法导入场景", tone: "warning" });
        return;
      }
      if (parsed.files) {
        const fileEntries = Object.values(parsed.files).filter((item) => item && typeof item === "object");
        if (fileEntries.length > 0) excalidrawAPI.addFiles?.(fileEntries);
      }
      sceneDirtyRef.current = true;
      excalidrawAPI.updateScene({
        elements: parsed.elements,
        appState: { ...parsed.appState, viewBackgroundColor: "transparent" },
      });
      setTimeout(() => fitDrawContent(excalidrawAPI, parsed.elements), 40);
      setSceneRev(computeSceneRevision(parsed.elements));
      setHasSceneImages(hasSceneImageElements(parsed.elements));
      onImportLayers?.(parsed.layers || null, parsed.elements);
      if (parsed.rejectedFilesCount > 0) {
        const notice = `已忽略场景中 ${parsed.rejectedFilesCount} 个非 data: 链接的外部图片，其余内容已正常导入`;
        setStatus(`已导入场景：${file.name}（${notice}）`);
        void showAlert(`${notice}。仅允许内嵌的本地图片数据（data:）。`, { title: "已跳过外部图片链接", tone: "warning" });
      } else {
        setStatus(`已导入场景：${file.name}`);
      }
    } catch (error) {
      const msg = error?.message || String(error);
      setStatus(`导入场景失败：${msg}`);
      void showAlert(msg, { title: "导入失败", tone: "error" });
    }
  };

  // 摄像头画面设为参考底图（2026-11-26）：放到最底层、锁定半透明，不参与雕刻
  useEffect(() => {
    if (!excalidrawAPI) return undefined;
    let cancelled = false;
    const place = async () => {
      const reference = takeDrawReference();
      if (!reference || cancelled) return;
      const knownW = Math.round(Number(reference.width) || 0);
      const knownH = Math.round(Number(reference.height) || 0);
      const size = knownW > 0 && knownH > 0
        ? { w: knownW, h: knownH }
        : await new Promise((resolve) => {
            const img = new Image();
            img.onload = () => resolve({ w: img.naturalWidth, h: img.naturalHeight });
            img.onerror = () => resolve({ w: 0, h: 0 });
            img.src = reference.dataUrl;
          });
      if (cancelled) return;
      const mimeType = /^data:([^;,]+)/.exec(reference.dataUrl)?.[1] || "image/jpeg";
      const fileId = `moss-ref-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
      excalidrawAPI.addFiles([{ id: fileId, dataURL: reference.dataUrl, mimeType, created: Date.now() }]);
      const current = excalidrawAPI.getSceneElements();
      const live = current.filter((el) => !el.isDeleted && !isDrawReferenceElement(el));
      const at = live.length > 0
        ? { x: Math.min(...live.map((el) => el.x)), y: Math.min(...live.map((el) => el.y)) }
        : { x: 0, y: 0 };
      const [element] = convertToExcalidrawElements([
        drawReferenceSkeleton({
          fileId,
          naturalWidth: size.w,
          naturalHeight: size.h,
          mirror: reference.mirror,
          flip180: reference.flip180,
          device: reference.device,
          temporary: Boolean(reference.temporary),
          widthMm: maxWidthMm,
          at,
        }),
      ]);
      // 替换上一张摄像头参考底图，避免多张锁定底图重复叠压
      const hadPersistentRef = current.some(
        (el) => isDrawReferenceElement(el) && !isTemporaryDrawReferenceElement(el) && !el.isDeleted,
      );
      const cleaned = current.map((el) => (isDrawReferenceElement(el) && !el.isDeleted ? newElementWith(el, { isDeleted: true }) : el));
      const next = [element, ...cleaned];
      if (!reference.temporary || hadPersistentRef) {
        sceneDirtyRef.current = true;
      }
      excalidrawAPI.updateScene({ elements: next });
      setTimeout(() => fitDrawContent(excalidrawAPI, next.filter((el) => !el.isDeleted)), 40);
      setSceneRev(computeSceneRevision(next.filter((el) => !el.isDeleted)));
      setStatus(
        reference.temporary
          ? "已放入摄像头临时参考底图（可选中拖动、半透明、不参与雕刻，也不会自动存盘）：照片没有和激光平台标定，只能看着摆位置，需要固定时可右键锁定，开刻前请用“走边框”核对；需要保存照片请在摄像头页点「保存」"
          : "已放入摄像头参考底图（可选中拖动、半透明、不参与雕刻）：照片没有和激光平台标定，只能看着摆位置，需要固定时可右键锁定，开刻前请用“走边框”核对",
      );
    };
    void place();
    const onOffer = () => void place();
    window.addEventListener(DRAW_REFERENCE_EVENT, onOffer);
    return () => {
      cancelled = true;
      window.removeEventListener(DRAW_REFERENCE_EVENT, onOffer);
    };
  }, [excalidrawAPI, maxWidthMm, sceneDirtyRef, setSceneRev, setStatus]);

  /** 只建导入矢量元素（加文件、排位置），不写回画布；AI 生图用它，再经撤销入口一次写回。 */
  const buildImportedVectorElement = useCallback(
    ({ name, data, sizeMm, naturalMm = sizeMm, svg, api: apiOverride = null, existingElements = null }) => {
      const api = apiOverride || excalidrawApiRef.current;
      if (!api) return null;
      const fileId = `moss-svg-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
      api.addFiles([{ id: fileId, dataURL: svgDataUrl(svg), mimeType: "image/svg+xml", created: Date.now() }]);
      const live = (existingElements || api.getSceneElements()).filter((el) => !el.isDeleted);
      let x = 0;
      let y = 0;
      if (live.length > 0) {
        x = Math.max(...live.map((el) => el.x + Math.abs(el.width || 0))) + 40;
        y = Math.min(...live.map((el) => el.y));
      }
      // 框比图形大一圈线条粗细（`data.size`）；图形本身按 sizeMm 放大缩小
      const scale = naturalMm.width > 0 ? sizeMm.width / naturalMm.width : sizeMm.height / naturalMm.height;
      const scaleY = naturalMm.height > 0 ? sizeMm.height / naturalMm.height : scale;
      const [element] = convertToExcalidrawElements([
        {
          type: "image",
          x,
          y,
          width: Math.max(data.size[0] * scale, MIN_VECTOR_IMAGE_MM) * SVG_CANVAS_PX_PER_MM,
          height: Math.max(data.size[1] * scaleY, MIN_VECTOR_IMAGE_MM) * SVG_CANVAS_PX_PER_MM,
          fileId,
          status: "saved",
          customData: {
            moss_vector: { ...data, canvas_mm_per_unit: 1 / SVG_CANVAS_PX_PER_MM, content_mm: [naturalMm.width, naturalMm.height] },
            source_name: name,
          },
        },
      ]);
      return element;
    },
    [excalidrawApiRef],
  );

  const placeImportedVector = useCallback(
    ({ name, kind = "SVG", data, sizeMm, ignored, report = null, svg, units = null, api: apiOverride = null }) => {
      const api = apiOverride || excalidrawApiRef.current;
      if (!api) return false;
      const element = buildImportedVectorElement({ name, data, sizeMm, svg, api });
      const current = api.getSceneElements();
      const next = [...current, element];
      sceneDirtyRef.current = true;
      api.updateScene({ elements: next });
      setTimeout(() => fitDrawContent(api, [element]), 40);
      setSceneRev(computeSceneRevision(next.filter((el) => !el.isDeleted)));
      setHasSceneImages(hasSceneImageElements(next));
      const notice = kind === "DXF"
        ? { status: `已导入 ${name}${units?.assumed ? "，文件没写单位，按毫米算" : ""}`, lost: ignoredDxfSummary(ignored) }
        : svgImportNotice({ name, ignored, report });
      setStatus(notice.status);
      if (notice.lost) void showAlert(`${notice.lost}。这些不会刻出来。`, { title: "有内容没导入", tone: "warning" });
      return element;
    },
    [excalidrawApiRef, buildImportedVectorElement, sceneDirtyRef, setHasSceneImages, setSceneRev, setStatus],
  );

  // 工作台直接导入 .svg（r80）：前端本地解析清洗后经内存移交到画板
  useEffect(() => {
    if (!excalidrawAPI) return undefined;
    const consume = () => {
      const incoming = takeDrawVector();
      if (!incoming) return;
      placeImportedVector({ ...incoming, kind: "SVG", api: excalidrawAPI });
    };
    consume();
    window.addEventListener(DRAW_VECTOR_EVENT, consume);
    return () => window.removeEventListener(DRAW_VECTOR_EVENT, consume);
  }, [excalidrawAPI, placeImportedVector]);

  const vectorImportQueueRef = useRef(Promise.resolve());

  const importVectorFiles = useCallback(
    (rawFiles) => {
      const list = Array.from(rawFiles || []).filter(Boolean);
      if (list.length === 0) return Promise.resolve();
      const task = vectorImportQueueRef.current.then(async () => {
        const api = excalidrawApiRef.current || excalidrawAPI;
        if (!api) return;
        const addedElements = [];
        const importedNames = [];
        const lostNotices = [];
        const errors = [];
        let singleStatus = "";
        let workingElements = api.getSceneElements();

        for (const file of list) {
          try {
            const isDxf = /\.dxf$/i.test(file.name);
            const kind = isDxf ? "DXF" : "SVG";
            if (file.size > SVG_IMPORT_LIMITS.maxBytes) {
              throw new Error(`${kind} 文件太大（上限 ${Math.round(SVG_IMPORT_LIMITS.maxBytes / 1024 / 1024)} MB），请先简化`);
            }
            const text = await file.text();
            const parsed = isDxf ? extractDxfVectors(text) : extractSvgVectors(text);
            const element = buildImportedVectorElement({
              name: file.name,
              data: parsed.data,
              sizeMm: parsed.sizeMm,
              svg: parsed.svg,
              api,
              existingElements: workingElements,
            });
            if (!element) continue;
            workingElements = [...workingElements, element];
            addedElements.push(element);
            importedNames.push(file.name);
            sceneDirtyRef.current = true;
            api.updateScene({ elements: workingElements });
            setSceneRev(computeSceneRevision(workingElements.filter((el) => !el.isDeleted)));
            setHasSceneImages(hasSceneImageElements(workingElements));
            const notice = kind === "DXF"
              ? { status: `已导入 ${file.name}${parsed.units?.assumed ? "，文件没写单位，按毫米算" : ""}`, lost: ignoredDxfSummary(parsed.ignored) }
              : svgImportNotice({ name: file.name, ignored: parsed.ignored, report: parsed.report || null });
            singleStatus = notice.status;
            if (notice.lost) {
              lostNotices.push(list.length > 1 ? `${file.name}：${notice.lost}` : notice.lost);
            }
          } catch (error) {
            const msg = error?.message || String(error);
            errors.push(list.length > 1 ? `${file.name}：${msg}` : msg);
          }
        }

        if (addedElements.length > 0) {
          setTimeout(() => fitDrawContent(api, addedElements), 40);
          setStatus(list.length === 1 ? singleStatus : `已导入 ${importedNames.join("、")}`);
        } else if (errors.length > 0) {
          setStatus(`导入矢量图失败：${errors[0]}`);
        }
        if (lostNotices.length > 0) {
          void showAlert(`${lostNotices.join("；")}。这些不会刻出来。`, { title: "有内容没导入", tone: "warning" });
        }
        if (errors.length > 0) {
          void showAlert(errors.join("\n"), { title: "无法导入矢量图", tone: "warning" });
        }
      });
      vectorImportQueueRef.current = task.catch(() => {});
      return task;
    },
    [excalidrawAPI, excalidrawApiRef, buildImportedVectorElement, sceneDirtyRef, setHasSceneImages, setSceneRev, setStatus],
  );

  const handleImportSvgFile = async (event) => {
    const files = Array.from(event.target.files || []);
    event.target.value = "";
    await importVectorFiles(files);
  };

  const exportScene = async ({
    forLaser = false,
    previewForm = null,
    exportElementsOverride = null,
    rasterLayerElements = null,
  } = {}) => {
    if (!excalidrawAPI) {
      throw new Error("画板还没有加载完成");
    }
    const elements = excalidrawAPI.getSceneElements();
    const activeElements = elements.filter((element) => !element.isDeleted);
    if (activeElements.length === 0) {
      throw new Error("画板是空的");
    }
    const appState = excalidrawAPI.getAppState();
    const files = excalidrawAPI.getFiles();
    const laserElements = forLaser
      ? (Array.isArray(exportElementsOverride) && exportElementsOverride.length > 0
        ? exportElementsOverride.filter((element) => !isDrawReferenceElement(element))
        : activeElements.filter((element) => !isDrawReferenceElement(element)))
      : activeElements;
    if (forLaser && laserElements.length === 0) {
      throw new Error("画板里只有摄像头参考底图，没有要刻的图形");
    }
    const framed = forLaser && needsDrawImageFrame(laserElements, drawMode, previewForm, rasterLayerElements);
    const exportElements = forLaser
      ? prepareRasterExportElements(laserElements, drawInkExportMode(drawMode, imageMode))
      : activeElements;
    const exportAppState = {
      ...appState,
      exportBackground: true,
      exportWithDarkMode: false,
      viewBackgroundColor: "#ffffff",
    };
    const options = { elements: exportElements, appState: exportAppState, files, mimeType: "image/png", quality: 1 };
    const { blob, frame: imageFrame } = framed
      ? await exportFramedImage(options)
      : { blob: await exportToBlob({
          ...options,
          exportPadding: 16,
          ...(forLaser ? { getDimensions: getLaserExportDimensions } : {}),
        }), frame: null };
    let rasterBlob = null;
    let rasterFrame = null;
    if (forLaser && rasterLayerElements?.length) {
      const rasterOptions = {
        ...options,
        elements: prepareRasterExportElements(rasterLayerElements, drawInkExportMode("raster", imageMode)),
      };
      if (framed) {
        ({ blob: rasterBlob, frame: rasterFrame } = await exportFramedImage(rasterOptions));
      } else {
        rasterFrame = computeDrawElementsBounds(rasterLayerElements);
        rasterBlob = await exportToBlob({ ...rasterOptions, exportPadding: 0, getDimensions: getLaserExportDimensions });
      }
    }
    const serializedLayers = !forLaser ? serializeDrawLayersState(layersState) : null;
    const stripped = stripTemporaryDrawReferences(elements, files);
    const scene = {
      type: "excalidraw",
      version: 2,
      source: "excalidraw-laser-lab",
      elements: stripped.elements,
      appState: {
        gridSize: appState.gridSize,
        name: appState.name,
        viewBackgroundColor: appState.viewBackgroundColor,
      },
      files: stripped.files,
      ...(serializedLayers ? { moss_layers: serializedLayers } : {}),
    };
    return { blob, scene, activeElements, imageFrame, rasterBlob, rasterFrame };
  };

  const downloadPng = async () => {
    try {
      const { blob } = await exportScene();
      const saved = await exportFile(blob, "excalidraw-laser-lab.png", "PNG ");
      setStatus(savedMessage("PNG ", saved));
    } catch (error) {
      const message = `导出 PNG 失败：${error.message || error}`;
      setStatus(message);
      void showAlert(message, { title: "导出失败", tone: "error" });
    }
  };

  const downloadScene = async () => {
    try {
      const { scene } = await exportScene();
      const blob = new Blob([JSON.stringify(scene, null, 2)], { type: "application/json" });
      const saved = await exportFile(blob, "excalidraw-laser-lab.excalidraw.json", "场景 JSON ");
      setStatus(savedMessage("场景 JSON ", saved));
    } catch (error) {
      const message = `导出场景失败：${error.message || error}`;
      setStatus(message);
      void showAlert(message, { title: "导出失败", tone: "error" });
    }
  };

  const downloadFromUrl = async (url, fallbackName, label) => {
    try {
      const response = await apiFetch(url);
      if (!response.ok) throw new Error(`读取文件失败（HTTP ${response.status}）`);
      const blob = await response.blob();
      const saved = await exportFile(blob, fileNameFromUrl(url, fallbackName), label);
      setStatus(savedMessage(label, saved));
    } catch (error) {
      const message = `下载${label}失败：${error.message || error}`;
      setStatus(message);
      void showAlert(message, { title: "下载失败", tone: "error" });
    }
  };

  const clearReferenceElements = useCallback(() => {
    if (!excalidrawAPI) return;
    const current = excalidrawAPI.getSceneElements();
    if (!current.some((el) => isDrawReferenceElement(el) && !el.isDeleted)) return;
    const hasPersistentRef = current.some(
      (el) => isDrawReferenceElement(el) && !isTemporaryDrawReferenceElement(el) && !el.isDeleted,
    );
    const next = current.map((el) => (isDrawReferenceElement(el) && !el.isDeleted ? newElementWith(el, { isDeleted: true }) : el));
    if (hasPersistentRef) {
      sceneDirtyRef.current = true;
    }
    excalidrawAPI.updateScene({ elements: next });
    setSceneRev(computeSceneRevision(next.filter((el) => !el.isDeleted)));
    setStatus("已移除摄像头参考底图");
  }, [excalidrawAPI, sceneDirtyRef, setSceneRev, setStatus]);

  return {
    handleImportSceneFile,
    handleImportSvgFile,
    importVectorFiles,
    buildImportedVectorElement,
    clearReferenceElements,
    exportScene,
    downloadPng,
    downloadScene,
    downloadFromUrl,
  };
}
