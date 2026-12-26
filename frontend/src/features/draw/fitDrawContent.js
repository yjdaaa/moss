// 材料底板只是取景参考。限制视图缩放范围，不改元素坐标或导出尺寸。
export function fitDrawContent(api, elements) {
  const board = document.querySelector("#draw-keepalive .m-draw-board");
  const { width, height } = api.getAppState();
  const x = Math.max(0, (width - (board?.clientWidth || width)) / 2);
  const y = Math.max(0, (height - (board?.clientHeight || height)) / 2);
  api.scrollToContent(elements, {
    fitToContent: true,
    viewportZoomFactor: 0.86,
    canvasOffsets: { left: x, right: x, top: y, bottom: y },
  });
}
