import test from "node:test";
import assert from "node:assert/strict";
import { getViteSsrServer } from "./_viteSsr.mjs";
import {
  actualParamsText,
  buildMaterialRecommendationQuery,
  checkDerivedWorkbenchAdoption,
  DEFAULT_IMAGE_EXTRAS,
  IMAGE_MODE_OPTIONS,
  imageAdvancedSummary,
  imageModeFields,
  midtoneLabel,
  imageParamsPayload,
  isWorkbenchPreviewStale,
  manualParamsPayload,
  materialRecommendationModes,
  resolveImageMidtone,
  resolveTextStyle,
  beginOwnedUpload,
  runExclusive,
  workflowMidtoneNote,
  workflowParamSourceInfo,
  workbenchConfirmSendPrompt,
  workbenchFeedbackInputs,
  workbenchInputSignature,
  workbenchResumeSendPrompt,
  workbenchStatusLabel,
} from "../src/shared/engrave/workbenchParams.js";
import { getCurrentDialog, resetDialogs, resolveDialog, showPrompt, subscribe } from "../src/ui/appDialog.js";
import { readFileSync } from "node:fs";
import { readPageSource } from "./pageSource.mjs";

test("n73 工作台自定义参数：没开不提交，填对转成 manual_params，越界给出原因", () => {
  assert.equal(manualParamsPayload({ enabled: false, powerPercent: 60, feedRate: 1200, passes: 1 }), null);
  assert.deepEqual(manualParamsPayload({ enabled: true, powerPercent: "60", feedRate: "1500", passes: "2" }), {
    power_percent: 60, feed_rate: 1500, passes: 2,
  });
  assert.match(manualParamsPayload({ enabled: true, powerPercent: 0, feedRate: 1200, passes: 1 }).error, /功率/);
  assert.match(manualParamsPayload({ enabled: true, powerPercent: 60, feedRate: 50, passes: 1 }).error, /速度/);
  assert.match(manualParamsPayload({ enabled: true, powerPercent: 60, feedRate: 1200.5, passes: 1 }).error, /速度/);
  assert.match(manualParamsPayload({ enabled: true, powerPercent: 60, feedRate: 1200, passes: 6 }).error, /遍数/);
});

test("n73 刀路摘要显示这次实际用的参数并注明来源与文字刻法", () => {
  const wf = { artifacts: { actual_params: { laser_max_power: 370, feed_rate: 900, passes: 2, power_scale: 1000 } }, input: {} };
  assert.equal(actualParamsText(wf), "功率 37% · 900 mm/min · 2 遍（材料库推荐）");
  wf.input.manual_params = { power_percent: 37 };
  assert.equal(actualParamsText(wf), "功率 37% · 900 mm/min · 2 遍（本次自定义）");
  wf.artifacts.text_fill = "fill";
  assert.equal(actualParamsText(wf), "实心填充 · 功率 37% · 900 mm/min · 2 遍（本次自定义）");
  assert.equal(actualParamsText({}), "");
});

test("文字刻法映射对齐后端 text_fill，且切换图片时材料推荐自动回到 raster", () => {
  assert.deepEqual(resolveTextStyle("outline"), {
    style: "outline", label: "轮廓描边", laserMode: "engrave", engravingMode: "outline", textFill: "outline",
  });
  assert.deepEqual(resolveTextStyle("fill"), {
    style: "fill", label: "实心填充（矢量密排线）", laserMode: "engrave", engravingMode: "raster", textFill: "fill",
  });
  // 兼容旧版 localStorage 里残留的 raster，自动归一为真实的 fill 实心填充
  assert.equal(resolveTextStyle("raster").textFill, "fill");
  assert.deepEqual(resolveTextStyle("hatch"), {
    style: "hatch", label: "排线填充（线距更宽、更快）", laserMode: "engrave", engravingMode: "outline", textFill: "hatch",
  });
  assert.deepEqual(resolveTextStyle("cut"), {
    style: "cut", label: "外框切割", laserMode: "cut", engravingMode: "cut", textFill: "outline",
  });

  assert.deepEqual(materialRecommendationModes({ activeTool: "text", textStyle: "cut" }), {
    laserMode: "cut", engravingMode: null,
  });
  assert.deepEqual(materialRecommendationModes({ activeTool: "image", textStyle: "cut" }), {
    laserMode: "engrave", engravingMode: "raster",
  });
});

test("图片尺寸与转换方式校验：留空自动推算，非法宽高直接报错拦截", () => {
  assert.deepEqual(imageParamsPayload({ widthMm: "", heightMm: "  ", imageMode: "auto" }), { image_mode: "auto" });
  assert.deepEqual(imageParamsPayload({ widthMm: "45.5", heightMm: "", imageMode: "dither" }), {
    image_mode: "dither", width_mm: 45.5,
  });
  assert.match(imageParamsPayload({ widthMm: "0", heightMm: "" }).error, /成品宽度/);
  assert.match(imageParamsPayload({ widthMm: "50", heightMm: "1500" }).error, /成品高度/);
});

test("LightBurn 对齐的图片模式：选项与后端一致，高级项只在相关模式下发送", () => {
  assert.deepEqual(
    IMAGE_MODE_OPTIONS.map((opt) => opt.value),
    ["auto", "dither", "threshold", "jarvis", "stucki", "atkinson", "ordered", "halftone", "newsprint", "sketch", "grayscale"],
  );
  // 空白高级项不改变旧请求
  assert.deepEqual(imageParamsPayload({ imageMode: "jarvis", extras: DEFAULT_IMAGE_EXTRAS }), { image_mode: "jarvis" });
  const extras = {
    ...DEFAULT_IMAGE_EXTRAS,
    negative: true,
    passThrough: true,
    dotWidthMm: "0.05",
    halftoneCellMm: "0.8",
    halftoneAngleDeg: "30",
    grayMinPowerPercent: "15",
  };
  assert.deepEqual(imageParamsPayload({ imageMode: "halftone", extras }), {
    image_mode: "halftone", negative: true, pass_through: true, dot_width_mm: 0.05,
    halftone_cell_mm: 0.8, halftone_angle_deg: 30,
  });
  assert.deepEqual(imageParamsPayload({ imageMode: "grayscale", extras }), {
    image_mode: "grayscale", negative: true, pass_through: true, dot_width_mm: 0.05,
    gray_min_power_percent: 15,
  });
  assert.deepEqual(imageModeFields("halftone"), { halftone: true, grayscale: false });
  assert.deepEqual(imageModeFields("dither"), { halftone: false, grayscale: false });
  assert.match(imageParamsPayload({ imageMode: "halftone", extras: { halftoneCellMm: "20" } }).error, /网点网格/);
  assert.match(imageParamsPayload({ imageMode: "halftone", extras: { halftoneAngleDeg: "120" } }).error, /网点角度/);
  assert.match(imageParamsPayload({ imageMode: "grayscale", extras: { grayMinPowerPercent: "100" } }).error, /灰度最小功率/);
  assert.match(imageParamsPayload({ imageMode: "auto", extras: { dotWidthMm: "-0.1" } }).error, /点宽补偿/);
  // 隐藏模式的无效输入不拦截当前模式
  assert.deepEqual(imageParamsPayload({ imageMode: "dither", extras: { halftoneCellMm: "abc" } }), { image_mode: "dither" });
  assert.equal(imageParamsPayload({ imageMode: "bogus" }).image_mode, "auto");
});

test("图片高级项改动使预览过期，隐藏模式的输入不影响签名", () => {
  const base = {
    activeTool: "image",
    uploadedImagePath: "a.png",
    imageMode: "halftone",
    imageExtras: { ...DEFAULT_IMAGE_EXTRAS },
    selectedMaterial: "椴木",
    selectedThickness: "3",
  };
  const sig = workbenchInputSignature(base);
  const changed = (patch) =>
    isWorkbenchPreviewStale(sig, workbenchInputSignature({ ...base, imageExtras: { ...base.imageExtras, ...patch } }));
  assert.equal(changed({}), false);
  assert.equal(changed({ negative: true }), true, "反相");
  assert.equal(changed({ passThrough: true }), true, "直通");
  assert.equal(changed({ dotWidthMm: "0.05" }), true, "点宽补偿");
  assert.equal(changed({ halftoneCellMm: "0.8" }), true, "网点网格");
  assert.equal(changed({ halftoneAngleDeg: "30" }), true, "网点角度");
  assert.equal(changed({ grayMinPowerPercent: "10" }), false, "网点模式下灰度最小功率不生效");
  assert.equal(changed({ midtoneGamma: "1.25" }), true, "中间调");
  assert.equal(changed({ midtoneGamma: "1" }), false, "中间调为 1 与留空相同，旧签名不变");
  assert.equal(
    isWorkbenchPreviewStale(sig, workbenchInputSignature({ ...base, imageMode: "grayscale" })),
    true,
    "换模式",
  );
  const graySig = workbenchInputSignature({ ...base, imageMode: "grayscale" });
  assert.equal(
    isWorkbenchPreviewStale(
      graySig,
      workbenchInputSignature({ ...base, imageMode: "grayscale", imageExtras: { ...base.imageExtras, grayMinPowerPercent: "10" } }),
    ),
    true,
    "灰度最小功率",
  );
});

test("左侧输入或参数修改后，预览签名立即判定为已过期以防误刻旧刀路", () => {
  const base = {
    activeTool: "text",
    textContent: "MOSS",
    fontSizeMm: 12,
    textStyle: "outline",
    textOrigin: "center",
    selectedMaterial: "椴木",
    selectedThickness: "3",
    customParams: false,
  };
  const sig0 = workbenchInputSignature(base);
  assert.equal(isWorkbenchPreviewStale("", sig0), false, "尚未生成预览时不算过期");
  assert.equal(isWorkbenchPreviewStale(sig0, workbenchInputSignature({ ...base })), false);
  assert.equal(isWorkbenchPreviewStale(sig0, workbenchInputSignature({ ...base, textContent: "HELLO" })), true, "改文字变过期");
  assert.equal(isWorkbenchPreviewStale(sig0, workbenchInputSignature({ ...base, textStyle: "fill" })), true, "改刻法变过期");
  assert.equal(isWorkbenchPreviewStale(sig0, workbenchInputSignature({ ...base, selectedMaterial: "亚克力" })), true, "换材料变过期");
  assert.equal(isWorkbenchPreviewStale(sig0, workbenchInputSignature({ ...base, activeTool: "image" })), true, "切工具变过期");
  assert.equal(
    isWorkbenchPreviewStale(sig0, workbenchInputSignature({ ...base, customParams: true, customPower: "60", customFeed: "1200", customPasses: "1" })),
    true,
    "开自定义参数变过期",
  );
  const sigPreset = workbenchInputSignature({ ...base, presetParams: "42/1800/1" });
  assert.equal(
    isWorkbenchPreviewStale(sigPreset, workbenchInputSignature({ ...base, presetParams: "42/1800/3" })),
    true,
    "修改材料库预设功率/速度/遍数后旧预览立即判定为过期",
  );
});

test("后台落盘刀路 SHA 未冻结时开刻确认框明说无法比对重复，不静默跳过防重刻提醒", () => {
  const base = {
    artifacts: { gcode_materializing: true, actual_params: { laser_max_power: 500, feed_rate: 1200, passes: 1, power_scale: 1000 } },
    input: {},
  };
  const pending = workbenchConfirmSendPrompt({ workflow: base, material: "椴木", thickness: "3", lastSentSha256: "a".repeat(64) });
  assert.equal(pending.sha256, "");
  assert.equal(pending.repeatUnknown, true);
  assert.match(pending.message.split("\n")[0], /仍在后台生成.*无法比对/);
  assert.match(pending.message, /挪动材料/);

  // 从没下发过：没有可比对的对象，不加这句
  const firstEver = workbenchConfirmSendPrompt({ workflow: base, material: "椴木", thickness: "3", lastSentSha256: "" });
  assert.equal(firstEver.repeatUnknown, false);
  assert.doesNotMatch(firstEver.message, /无法比对/);

  // 已冻结且不同：正常确认；已冻结且相同：仍走相同刀路提醒
  const frozen = { ...base, artifacts: { ...base.artifacts, gcode_materializing: false, gcode_sha256: "b".repeat(64) } };
  const different = workbenchConfirmSendPrompt({ workflow: frozen, lastSentSha256: "a".repeat(64) });
  assert.equal(different.repeatUnknown, false);
  assert.doesNotMatch(different.message, /无法比对/);
  const same = workbenchConfirmSendPrompt({ workflow: frozen, lastSentSha256: "b".repeat(64) });
  assert.equal(same.danger, true);
  assert.doesNotMatch(same.message, /无法比对/);
});

test("工作台上传结果归 HomePage：切换工具标签卸载上传组件后仍写回，移除 / 新上传 / 回填 / 离开工作台才作废", () => {
  // 拥有者的 ref 跨工具标签存活；组件自己的 ref 随卸载丢失，旧实现在这里直接丢弃结果
  const seqRef = { current: 0 };
  const ownerMounted = { current: true };
  const first = beginOwnedUpload(seqRef, ownerMounted);
  assert.equal(first(), true, "只切了工具标签（拥有者仍在），上传结果照样写回");
  const second = beginOwnedUpload(seqRef, ownerMounted);
  assert.equal(first(), false, "之后又发起的上传使旧结果作废");
  assert.equal(second(), true);
  seqRef.current += 1; // 点“移除”或回填最近任务
  assert.equal(second(), false);
  const third = beginOwnedUpload(seqRef, ownerMounted);
  ownerMounted.current = false; // 离开工作台
  assert.equal(third(), false);
  assert.equal(beginOwnedUpload({ current: 0 }, null)(), false, "没有存活标志时不写回");

  const home = readPageSource("features/make/MakeSheet.jsx");
  const draftHook = readPageSource("engrave/useEngraveDraft.js");
  assert.match(home, /uploadSeqRef: mode === "image" \? imageUploadSeqRef : gcodeUploadSeqRef,\s*ownerMountedRef/);
  assert.match(home, /if \(!result.ok\) return;[\s\S]*setUploadedImagePath\(result.filePath\)[\s\S]*setUploadedGcodePath\(result.filePath\)/);
  assert.match(draftHook, /imageUploadSeqRef\.current \+= 1;\s*setUploadedImagePath\(recall\.imagePath\)/, "回填最近任务作废迟到的图片上传");
  assert.match(draftHook, /gcodeUploadSeqRef\.current \+= 1;\s*setUploadedGcodePath\(recall\.gcodePath\)/, "回填最近任务作废迟到的 G-code 上传");
});

test("开刻流程防重入：等刀路落盘 / 确认框期间再点只跑一条流程，结束或抛错后可再次触发", async () => {
  const flag = { current: false };
  let runs = 0;
  let release;
  const gate = new Promise((resolve) => { release = resolve; });
  const task = async () => {
    runs += 1;
    await gate;
    return "done";
  };
  const first = runExclusive(flag, task);
  const second = runExclusive(flag, task);
  assert.equal(await second, undefined);
  assert.equal(runs, 1);
  release();
  assert.equal(await first, "done");
  assert.equal(flag.current, false);

  await assert.rejects(runExclusive(flag, async () => { throw new Error("boom"); }), /boom/);
  assert.equal(flag.current, false, "抛错后必须复位，否则按钮永久失效");
  assert.equal(await runExclusive(flag, async () => 7), 7);

  const sendHook = readPageSource("engrave/useEngraveSend.js");
  assert.match(sendHook, /return runExclusive\(confirmSendFlowRef, confirmSendFlow\);/, "工作台开刻按钮须经 runExclusive 防重入");
  assert.doesNotMatch(sendHook, /const startSend = async \(\) => \{\s*if \(!currentWorkflow/, "开刻按钮不得直接进入无防重入的流程");
});

test("开刻二次确认与相同刀路 SHA-256 重发防烧穿提醒、状态大白话文案", () => {
  const wf = {
    confirmation_snapshot: { gcode_sha256: "a".repeat(64) },
    artifacts: { actual_params: { laser_max_power: 500, feed_rate: 1200, passes: 1, power_scale: 1000 } },
    input: {},
  };
  const first = workbenchConfirmSendPrompt({
    workflow: wf,
    material: "椴木",
    thickness: "3",
    targetLabel: "网络 127.0.0.1:23",
    dimensions: { width: 40, height: 12, originNote: "开刻前把激光头移到要刻的位置中心" },
    lastSentSha256: "",
  });
  assert.equal(first.danger, false);
  assert.equal(first.confirmText, "确认开刻");
  assert.match(first.message, /40\.0 × 12\.0 mm/);
  assert.match(first.message, /移到要刻的位置中心/);

  const repeat = workbenchConfirmSendPrompt({
    workflow: wf,
    material: "椴木",
    thickness: "3",
    targetLabel: "网络 127.0.0.1:23",
    dimensions: { width: 40, height: 12 },
    lastSentSha256: "a".repeat(64),
  });
  assert.equal(repeat.danger, true);
  assert.match(repeat.title, /相同刀路/);
  assert.match(repeat.message, /挪动材料/);

  assert.equal(workbenchStatusLabel("pending", undefined, false), "等待计算轨迹");
  assert.equal(workbenchStatusLabel("pending", undefined, true), "就绪 · 等待开刻");
  assert.equal(workbenchStatusLabel("running", "streaming", true), "正在雕刻下发");
  assert.equal(workbenchStatusLabel("running", "awaiting_completion", true), "等待机器执行完成");
  assert.equal(workbenchStatusLabel("completed", "completed", true), "雕刻已完成");
  assert.equal(workbenchStatusLabel("cancelled", undefined, true), "已暂停取消（可续雕）");
});

test("断点续雕二次确认文案、异步 showPrompt 输入弹窗与前端安全门禁守卫", async () => {
  const resume = workbenchResumeSendPrompt({
    workflow: { artifacts: { actual_params: { laser_max_power: 450, feed_rate: 1000, passes: 1, power_scale: 1000 } }, input: {} },
    material: "椴木",
    thickness: "3",
    targetLabel: "串口 COM5 · 115200",
    startLine: 129,
    totalLines: 400,
  });
  assert.equal(resume.title, "确认断点续雕");
  assert.equal(resume.confirmText, "确认从第 129 行续雕");
  assert.match(resume.message, /129 \/ 400 行/);
  assert.match(resume.message, /丢步偏移/);

  const unsub = subscribe(() => {});
  try {
    const p1 = showPrompt("输入串口号", { title: "手动输入串口号", defaultValue: "COM3" });
    const active = getCurrentDialog();
    assert.equal(active.kind, "prompt");
    assert.equal(active.defaultValue, "COM3");
    resolveDialog(active.id, "COM9");
    assert.equal(await p1, "COM9");

    const p2 = showPrompt("输入串口号", { defaultValue: "COM3" });
    resolveDialog(getCurrentDialog().id, null);
    assert.equal(await p2, null);
  } finally {
    resetDialogs();
    unsub();
  }

  const homeSrc = readPageSource("features/make/MakeSheet.jsx");
  const drawSrc = readPageSource("pages/DrawPage.jsx");
  const connModalSrc = readFileSync(new URL("../src/app/DeviceConnectionModal.jsx", import.meta.url), "utf8");
  const labConnSrc = readFileSync(new URL("../src/features/materials/TestBurnSheet.jsx", import.meta.url), "utf8");
  const appDialogSrc = readFileSync(new URL("../src/ui/AppDialog.jsx", import.meta.url), "utf8");
  // Colab 联动栏实现在 voice-builtin/ 下（2026-11-13 从 VoiceBuiltinCard.jsx 原样搬出）
  const voiceBuiltinSrc = readFileSync(new URL("../src/features/voice/builtin/ColabBridgeSection.jsx", import.meta.url), "utf8");
  assert.doesNotMatch(homeSrc, /window\.prompt\b/, "工作台不得使用阻塞式 window.prompt");
  assert.doesNotMatch(drawSrc, /window\.prompt\b/, "创作画板不得使用阻塞式 window.prompt");
  assert.doesNotMatch(connModalSrc, /window\.prompt\b/, "统一设备连接面板不得使用阻塞式 window.prompt");
  assert.match(connModalSrc, /selectEl\.value = serialPort \|\| ""/, "统一连接面板取消手动输入串口后原生 select 必须立即回退避免卡在 __custom__");
  assert.match(connModalSrc, /SERIAL_BAUDRATES\.map\(/, "统一连接面板波特率下拉须复用共享常量 SERIAL_BAUDRATES");
  assert.match(labConnSrc, /onOpenConnection\?\./, "试刻复用全局连接面板");
  assert.doesNotMatch(labConnSrc, /<select\b/, "材料实验室连接条不得再维护分叉串口或残缺波特率下拉");
  assert.match(appDialogSrc, /e\.isComposing/, "AppDialog 输入框必须忽略中文输入法组合键回车");
  // 回车判定已抽到 appDialog.js 的 enterKeyOutcome（行为见 appDialog.test.mjs）：焦点在取消键 → "cancel"，不在任何按钮 → 危险框不确认
  assert.match(appDialogSrc, /enterKeyOutcome\(dialog, action\)/, "AppDialog 回车必须经 enterKeyOutcome 判定");
  assert.match(appDialogSrc, /outcome === "cancel"/, "AppDialog 聚焦取消按钮按回车不得误判为确认");
  const resumeSrc = readPageSource("engrave/engraveSendResume.js");
  const sendHookSrc = [
    readPageSource("engrave/useEngraveSend.js"),
    readPageSource("engrave/engraveSendHelpers.js"),
    resumeSrc,
  ].join("\n");
  assert.match(sendHookSrc, /workbenchResumeSendPrompt\(/, "断点续雕必须先经二次确认");
  const confirmArgsIdx = resumeSrc.indexOf("buildResumeConfirmDialogArgs(");
  const confirmShowIdx = resumeSrc.indexOf("showConfirmRef.current(confirmArgs.message");
  const launchIdIdx = resumeSrc.indexOf("createLaunchId()");
  assert.ok(
    confirmArgsIdx >= 0 && confirmShowIdx > confirmArgsIdx && launchIdIdx > confirmShowIdx,
    "断点续雕流程必须先构造并弹出二次确认，再申请 launch_id 发送",
  );
  assert.match(voiceBuiltinSrc.split('id="voice-colab-cli-install"')[0].slice(-700), /showConfirm\(/, "安装外部 Colab CLI 必须先经二次确认");

  const staleAdopt = checkDerivedWorkbenchAdoption({
    workflow: { workflow_id: "wf-2", regenerated_from: "wf-1" },
    currentWorkflowId: "wf-1",
    previewSignature: "sig-old",
    previewStale: true,
  });
  assert.equal(staleAdopt.ok, false);

  const mismatchAdopt = checkDerivedWorkbenchAdoption({
    workflow: { workflow_id: "wf-2", regenerated_from: "wf-old" },
    currentWorkflowId: "wf-cur",
    previewSignature: "sig-old",
    previewStale: false,
  });
  assert.equal(mismatchAdopt.ok, false);

  const okAdopt = checkDerivedWorkbenchAdoption({
    workflow: { workflow_id: "wf-2", regenerated_from: "wf-1" },
    currentWorkflowId: "wf-1",
    previewSignature: "sig-old",
    previewStale: false,
  });
  assert.equal(okAdopt.ok, true);
  assert.equal(okAdopt.inheritedSignature, "sig-old");

  assert.match(readPageSource("features/device/LaserRecords.jsx"), /disabled=\{!preview.canActOnPreview \|\| framing.framingBusy \|\| send.isJobActive\}/);
  assert.match(readPageSource("engrave/useEngravePreview.js"), /const canActOnPreview =[^;]*&& !previewStale/, "预览过期时必须禁用反馈调参");
  const framingHookSrc = readPageSource("engrave/useEngraveFraming.js");
  assert.match(sendHookSrc, /isApprovalRequiredResponse\(res\)/, "工作台发送与续雕必须拦截严格模式 202 待审批");
  assert.match(framingHookSrc, /isApprovalRequiredResponse\(res\)/, "工作台走边框必须拦截严格模式 202 待审批");
  const aiPreviewSrc = readPageSource("app/AiPreviewCenter.jsx");
  assert.match(aiPreviewSrc, /isApprovalRequiredResponse\(res\)/, "AI 预览启动/走边框必须拦截严格模式 202 待审批");
});

test("工作台重复两点对位仍匹配原任务，反馈调参仍要匹配本次预览", () => {
  const currentWorkflow = { workflow_id: "reg-1", registration: {}, registered_from: "source" };
  const check = (workflow) => checkDerivedWorkbenchAdoption({
    workflow, currentWorkflow, previewSignature: "sig-original", previewStale: false,
  });
  assert.equal(check({ workflow_id: "reg-2", registered_from: "source" }).ok, true);
  assert.equal(check({ workflow_id: "reg-3", registered_from: "other" }).ok, false);
  assert.equal(check({ workflow_id: "tune-1", regenerated_from: "source" }).ok, false);
  assert.equal(check({ workflow_id: "tune-2", regenerated_from: "reg-1" }).ok, true);
});

test("采用调参按 actual_params 回填功率、速度、遍数，签名与下一次生成一致", () => {
  const inputs = { textContent: "测试", presetParams: "44/1500/1" };
  const adopted = workbenchFeedbackInputs({
    regenerated_from: "source",
    artifacts: { actual_params: { laser_max_power: 150, power_scale: 400, feed_rate: 910, passes: 2 } },
  }, inputs);
  const { customParams, customPower, customFeed, customPasses, signature } = adopted;
  assert.deepEqual(manualParamsPayload({ enabled: customParams, powerPercent: customPower,
    feedRate: customFeed, passes: customPasses }), { power_percent: 37.5, feed_rate: 910, passes: 2 });
  assert.equal(isWorkbenchPreviewStale(signature, workbenchInputSignature({ ...inputs, ...adopted })), false);
  assert.equal(isWorkbenchPreviewStale(signature, workbenchInputSignature({ ...inputs, ...adopted, customFeed: "911" })), true);
  assert.equal(workbenchFeedbackInputs({ registered_from: "source" }, inputs), null);
  assert.equal(
    workbenchFeedbackInputs({
      regenerated_from: "source",
      feedback_origin: { target_stage: "border_cut" },
      artifacts: { actual_params: { laser_max_power: 420, power_scale: 1000, feed_rate: 1800, passes: 1 } },
    }, inputs),
    null,
    "外框切割反馈调参不改内文雕刻参数，不应反向打开左侧内文自定义参数",
  );
});

test("旧调参预览的低功率如实回填，后续生成走手动范围校验", () => {
  const workflow = { regenerated_from: "source",
    artifacts: { actual_params: { laser_max_power: 9, feed_rate: 910 } } };
  const adopted = workbenchFeedbackInputs(workflow, {});
  assert.match(actualParamsText(workflow), /功率 0.9%.*反馈调参/);
  assert.equal(adopted.customPower, "0.9");
  assert.equal(adopted.customFeed, "910");
  assert.match(manualParamsPayload({ enabled: true, powerPercent: adopted.customPower,
    feedRate: adopted.customFeed, passes: adopted.customPasses }).error, /功率/);
});

test("工作台连接字段、规范目标与结果未知时的进度保留", async () => {
  const { sendProgressForUnknownResult, workbenchCanonicalTarget, workbenchConnectionFields } = await import(
    "../src/shared/engrave/workbenchParams.js"
  );
  const serial = { connectionMode: "serial", serialPort: "COM3", baudrate: "250000", networkHost: "", telnetPort: 23 };
  const network = { connectionMode: "network", serialPort: "", baudrate: 115200, networkHost: "<device-ip>", telnetPort: "" };
  assert.deepEqual(workbenchConnectionFields(serial), {
    connection_mode: "serial",
    port: "COM3",
    baudrate: 250000,
    network_host: "",
    network_telnet_port: 23,
  });
  assert.equal(workbenchCanonicalTarget(serial), "COM3@250000");
  assert.equal(workbenchCanonicalTarget(network), "<device-ip>:23");

  // 已绑定目标的进度原样保留（急停仍按原通道），没有目标时补上规范目标
  const bound = { sent: 12, total: 40, target: "COM9@115200" };
  assert.equal(sendProgressForUnknownResult(bound, 99, "COM3@250000"), bound);
  assert.deepEqual(sendProgressForUnknownResult({ sent: 5, total: 40, target: "" }, 99, "COM3@250000"), {
    sent: 5,
    total: 40,
    target: "COM3@250000",
  });
  assert.deepEqual(sendProgressForUnknownResult(null, 99, "x"), { sent: 0, total: 99, target: "x" });
});

test("工作台发送确认框与监视舱：超速提示、软限位风险预判、无提示干净态与发送后 warnings 展示", async () => {
  const React = (await import("react")).default;
  const { renderToStaticMarkup } = await import("react-dom/server");
  const { resolveSoftLimitSendWarning, syncHardwareWorkspaceLimits } = await import("../src/shared/device/deviceConnection.js");
  const { sendProgressFromResult } = await import("../src/shared/job/estopResumeState.js");
  const { workbenchPreviewWarnings, workbenchSendWarnings } = await import("../src/shared/engrave/workbenchParams.js");

  const speedWarn = "雕刻速度 4500 mm/min 超过固件最大速度 3000 mm/min，固件会自动降速，工时与出光效果会偏离设定";
  const softOffWarn = "固件未报告行程且软限位未开启，越界不会被拦截";
  const mposWarn = "按当前机械坐标估算，X 轴预计走到 -20.0 ~ 30.0 mm（机械坐标范围 -200 ~ 0 mm），可能撞到行程尽头，请核对起点位置";

  const baseWorkflow = {
    workflow_id: "wf-k1",
    confirmation_snapshot: { gcode_sha256: "b".repeat(64) },
    artifacts: { actual_params: { laser_max_power: 400, feed_rate: 1200, passes: 1, power_scale: 1000 } },
    input: {},
  };

  // 1) 有超速提示时，确认框与断点续雕确认框都包含这一行
  const wfWithSpeedWarn = {
    ...baseWorkflow,
    artifacts: { ...baseWorkflow.artifacts, warnings: [speedWarn] },
  };
  assert.deepEqual(workbenchPreviewWarnings(wfWithSpeedWarn), [speedWarn]);
  const promptSpeed = workbenchConfirmSendPrompt({
    workflow: wfWithSpeedWarn,
    material: "椴木",
    thickness: "3",
    targetLabel: "网络 192.0.2.10:23",
    dimensions: { width: 30, height: 15 },
  });
  assert.match(promptSpeed.message, /超过固件最大速度 3000 mm\/min/);
  assert.equal(promptSpeed.confirmText, "确认开刻", "只提示不拦截，confirmed 流程不变");

  // 2) 软限位未开且行程未知时，前端按握手信息预判并在确认框带出风险行
  const memStore = (() => {
    const data = new Map();
    return {
      getItem: (k) => (data.has(k) ? data.get(k) : null),
      setItem: (k, v) => data.set(k, String(v)),
      removeItem: (k) => data.delete(k),
    };
  })();
  const targetForm = { connection_mode: "network", network_host: "192.0.2.10", network_telnet_port: "23" };
  syncHardwareWorkspaceLimits(null, targetForm, memStore, {
    probed: true,
    softLimitsEnabled: false,
    homingEnabled: false,
  });
  const predictedSafety = resolveSoftLimitSendWarning(targetForm, memStore);
  assert.equal(predictedSafety, softOffWarn);
  const promptSoftOff = workbenchConfirmSendPrompt({
    workflow: baseWorkflow,
    material: "椴木",
    thickness: "3",
    targetLabel: "网络 192.0.2.10:23",
    safetyWarning: predictedSafety,
  });
  assert.match(promptSoftOff.message, /固件未报告行程且软限位未开启，越界不会被拦截/);

  const resumeWithRisk = workbenchResumeSendPrompt({
    workflow: wfWithSpeedWarn,
    material: "椴木",
    thickness: "3",
    targetLabel: "网络 192.0.2.10:23",
    startLine: 18,
    totalLines: 100,
    safetyWarning: predictedSafety,
  });
  assert.match(resumeWithRisk.message, /超过固件最大速度 3000 mm\/min/);
  assert.match(resumeWithRisk.message, /固件未报告行程且软限位未开启，越界不会被拦截/);

  // 3) 都没有时，确认框不显示任何风险提示行
  syncHardwareWorkspaceLimits({ x_travel_mm: 300, y_travel_mm: 200 }, targetForm, memStore, {
    probed: true,
    softLimitsEnabled: true,
    homingEnabled: true,
  });
  assert.equal(resolveSoftLimitSendWarning(targetForm, memStore), "");
  const cleanPrompt = workbenchConfirmSendPrompt({
    workflow: baseWorkflow,
    material: "椴木",
    thickness: "3",
    targetLabel: "网络 192.0.2.10:23",
    safetyWarning: resolveSoftLimitSendWarning(targetForm, memStore),
  });
  assert.doesNotMatch(cleanPrompt.message, /风险提示/);
  assert.deepEqual(cleanPrompt.warnings, []);

  // 4) 发送后的 warnings 经 sendProgressFromResult 提取并在 Records 监视区渲染（无提示时不渲染警告块）
  const progressWithWarnings = sendProgressFromResult({
    running: true,
    lines_sent: 12,
    total_lines: 60,
    target: "192.0.2.10:23",
    phase: "streaming",
    warnings: [softOffWarn, mposWarn],
  });
  assert.deepEqual(workbenchSendWarnings(progressWithWarnings, baseWorkflow), [softOffWarn, mposWarn]);

  const ssrServer = await getViteSsrServer();
  const { LaserSummary, LaserTaskLink } = await ssrServer.ssrLoadModule("/src/features/device/LaserRecords.jsx");
  function Records({ currentWorkflow: workflow, onOpenTask, gcodeText, ...send }) {
    return React.createElement(React.Fragment, null,
      React.createElement(LaserTaskLink, { workflow, send, onOpenTask }),
      React.createElement(LaserSummary, { workflow, assets: { gcodeText }, gcodeExport: {} }),
    );
  }
  const commonProps = { connectionForm: targetForm, activeJobs: [], overlayStatus: "pending" };
    const cleanHtml = renderToStaticMarkup(
      React.createElement(Records, {
        ...commonProps,
        currentWorkflow: baseWorkflow,
        sendProgress: null,
      }),
    );
    assert.doesNotMatch(cleanHtml, /laser-preview-warnings/);
    assert.doesNotMatch(cleanHtml, /laser-send-warnings/);

    const warnHtml = renderToStaticMarkup(
      React.createElement(Records, {
        ...commonProps,
        currentWorkflow: wfWithSpeedWarn,
        overlayStatus: "running",
        sendProgress: progressWithWarnings,
      }),
    );
    assert.match(warnHtml, /laser-preview-warnings/);
    assert.match(warnHtml, /超过固件最大速度 3000 mm\/min/);
    assert.match(warnHtml, /laser-send-warnings/);
    assert.match(warnHtml, /固件未报告行程且软限位未开启，越界不会被拦截/);
    assert.match(warnHtml, /可能撞到行程尽头/);

    // N1 / N2：监视区按任务原通道渲染实时调参，并显示状态报告中的 Ov: 倍率；倍率非 100% 时开刻/续雕确认框给出提示
    const {
      clearControllerOverridesForTest,
      controllerOverrideWarning,
      formatControllerOverrideText,
      parseControllerOverride,
      readControllerOverride,
      recordControllerOverride,
    } = await import("../src/shared/engrave/workbenchParams.js");
    clearControllerOverridesForTest();
    try {
      const ov120 = parseControllerOverride("<Run|MPos:10,20,0|FS:1200,500|Ov:90,100,120>");
      assert.deepEqual(ov120, { feed: 90, rapid: 100, spindle: 120 });
      assert.equal(formatControllerOverrideText(ov120), "进给 90% · 快移 100% · 主轴 120%");
      assert.match(controllerOverrideWarning(ov120), /控制器当前功率倍率为 120%.*速度倍率为 90%/);
      assert.equal(controllerOverrideWarning({ feed: 100, rapid: 100, spindle: 100 }), "");

      // 按目标分桶记录 Ov，且不含 Ov: 的后续状态报告不冲掉已记录倍率、不同目标互不串台
      recordControllerOverride("127.0.0.1:2301", "<Run|MPos:10,20,0|Ov:100,100,120>");
      recordControllerOverride("127.0.0.1:2301", "<Idle|MPos:0,0,0|FS:0,0>");
      assert.deepEqual(
        readControllerOverride({ connection_mode: "network", network_host: "127.0.0.1", network_telnet_port: "2301" }),
        { feed: 100, rapid: 100, spindle: 120 },
      );
      assert.equal(
        readControllerOverride({ connection_mode: "network", network_host: "127.0.0.1", network_telnet_port: "2399" }),
        null,
      );

      // 开刻确认框与断点续雕确认框：倍率 != 100% 时出现提示（只提示不拦截），100% 时不提示
      const promptWithOv = workbenchConfirmSendPrompt({
        workflow: baseWorkflow,
        material: "椴木",
        thickness: "3",
        targetLabel: "127.0.0.1:2301",
        controllerOverride: ov120,
      });
      assert.match(promptWithOv.message, /控制器当前功率倍率为 120%/);
      assert.match(promptWithOv.message, /速度倍率为 90%/);
      const promptDefaultOv = workbenchConfirmSendPrompt({
        workflow: baseWorkflow,
        material: "椴木",
        thickness: "3",
        targetLabel: "127.0.0.1:2301",
        controllerOverride: { feed: 100, rapid: 100, spindle: 100 },
      });
      assert.doesNotMatch(promptDefaultOv.message, /控制器当前.*倍率/);

      const resumeWithOv = workbenchResumeSendPrompt({
        workflow: baseWorkflow,
        material: "椴木",
        thickness: "3",
        targetLabel: "127.0.0.1:2301",
        startLine: 10,
        totalLines: 100,
        controllerOverride: { feed: 80, rapid: 100, spindle: 100 },
      });
      assert.match(resumeWithOv.message, /控制器当前速度倍率为 80%/);

      // sendProgressFromResult 保留 last_status_report 供监视区解析 Ov:
      const progressWithOv = sendProgressFromResult({
        lines_sent: 5,
        total_lines: 20,
        target: "127.0.0.1:2301",
        last_status_report: "<Run|MPos:1,2,0|FS:1200,500|Ov:90,100,120>",
      });
      assert.equal(progressWithOv.last_status_report, "<Run|MPos:1,2,0|FS:1200,500|Ov:90,100,120>");

      // 设备页只保留任务入口。微调由任务面板按当前任务的原通道决定，不从连接表单取目标。
      const link = renderToStaticMarkup(React.createElement(Records, {
        ...commonProps, currentWorkflow: baseWorkflow, sendProgress: progressWithOv, onOpenTask: () => {},
      }));
      assert.match(link, /id="laser-open-task"/);
      assert.doesNotMatch(link, /laser-live-override-bar|实时功率与速度|−10%/);
      const { RunJob } = await ssrServer.ssrLoadModule("/src/features/run/RunJob.jsx");
      const tuneButton = (target) => {
        const html = renderToStaticMarkup(React.createElement(RunJob, {
          compact: true, index: 0, shortId: "wf-a", state: {}, send: {},
          view: { workflowId: "wf-a", jobId: "job-a", canCancel: true, mode: "network", target, percent: 25 },
        }));
        const button = html.match(/<button[^>]*aria-expanded="false"[^>]*>/);
        assert.ok(button && html.includes("微调"));
        return button[0];
      };
      assert.doesNotMatch(tuneButton(progressWithOv.target), /disabled/, "原任务通道有效，允许微调");
      assert.match(tuneButton(""), /disabled/, "无原通道时不能退到连接表单");

      // 画板发送确认框同样在倍率非 100% 时显示提示
      const { SendConfirmDialog } = await ssrServer.ssrLoadModule("/src/features/draw/SendConfirmDialog.jsx");
      const drawDialogHtml = renderToStaticMarkup(
        React.createElement(SendConfirmDialog, {
          summary: { material: "椴木", thickness_mm: 3, can_send: true },
          target: "127.0.0.1:2301",
          safetyWarning: "",
          controllerOverride: { feed: 100, rapid: 100, spindle: 120 },
        }),
      );
      assert.match(drawDialogHtml, /控制器当前功率倍率为 120%/);

      // P0 懒加载回归：未提前下载 G-code 文本时，凭 artifacts.gcode_file 与 gcode_lines 仍可导出并显示总行数
      const { countNonEmptyLines, resolveArtifactGcodeLines } = await ssrServer.ssrLoadModule(
        "/src/shared/workbench/useWorkbenchAssets.js",
      );
      assert.equal(countNonEmptyLines("G21\n\n  \nG1 X10\r\nM5"), 3);
      assert.equal(resolveArtifactGcodeLines({ gcode_lines: 720155 }), 720155);
      assert.equal(resolveArtifactGcodeLines({}), 0);

      const lazyExportHtml = renderToStaticMarkup(
        React.createElement(Records, {
          ...commonProps,
          gcodeText: "",
          currentWorkflow: { ...baseWorkflow, artifacts: { gcode_file: "img-1.gcode", gcode_lines: 720155 } },
          sendProgress: null,
        }),
      );
      assert.match(lazyExportHtml, /id="laser-export"/);
      assert.doesNotMatch(lazyExportHtml, /id="laser-export"[^>]*disabled/, "未拉取完整文本时只要有 gcode_file 仍应允许导出");

      const { ConsoleDrawer } = await ssrServer.ssrLoadModule("/src/shared/workbench/ConsoleDrawer.jsx");
      const lazyDrawerHtml = renderToStaticMarkup(
        React.createElement(ConsoleDrawer, {
          logs: [],
          gcodeText: "",
          gcodeLineCount: 720155,
          gcodeFileKey: "img-1.gcode",
          currentLine: 12,
        }),
      );
      assert.match(lazyDrawerHtml, /\[12\/720155 行\]/, "未拉取 35MB 文本时抽屉标签仍显示后端总行数");
    } finally {
      clearControllerOverridesForTest();
    }
});

test("中间调（r107）：为 1 不提交，越界报错，摘要与回填一致", () => {
  const payload = (midtoneGamma) => imageParamsPayload({ imageMode: "jarvis", extras: { ...DEFAULT_IMAGE_EXTRAS, midtoneGamma } });
  assert.deepEqual(payload(""), { image_mode: "jarvis" });
  assert.deepEqual(payload("1"), { image_mode: "jarvis" });
  assert.deepEqual(payload("1.25"), { image_mode: "jarvis", midtone_gamma: 1.25 });
  assert.deepEqual(payload("0.7"), { image_mode: "jarvis", midtone_gamma: 0.7 });
  assert.deepEqual(payload("0.4"), { image_mode: "jarvis", midtone_gamma: 0.4 });
  assert.deepEqual(payload("2.5"), { image_mode: "jarvis", midtone_gamma: 2.5 });
  for (const bad of ["0.3", "2.6", "abc"]) assert.match(payload(bad).error, /中间调/, bad);
  assert.equal(midtoneLabel(""), "1.00 · 不调整");
  assert.equal(midtoneLabel("1.3"), "1.30 · 更深");
  assert.equal(midtoneLabel("0.8"), "0.80 · 更浅");
  assert.doesNotMatch(imageAdvancedSummary("jarvis", DEFAULT_IMAGE_EXTRAS), /中间调/);
  assert.match(imageAdvancedSummary("jarvis", { ...DEFAULT_IMAGE_EXTRAS, midtoneGamma: "0.8" }), /中间调更浅 0\.80/);
});

test("中间调与推荐查询（r111）：没动过滑块不提交、按机器值显示与签名；动过（含拖回 1）显式提交", () => {
  // 1) 推荐查询携带 target；图片光栅另带 purpose=photo，轮廓与文字不带
  const photoQuery = buildMaterialRecommendationQuery({
    material: "椴木",
    thickness: "3",
    activeTool: "image",
    imageEngravingMode: "raster",
    connectionForm: { connection_mode: "network", network_host: "192.168.1.10", network_telnet_port: 23 },
  });
  assert.equal(photoQuery.get("target"), "192.168.1.10:23");
  assert.equal(photoQuery.get("purpose"), "photo");
  assert.equal(photoQuery.get("engraving_mode"), "raster");

  const outlineQuery = buildMaterialRecommendationQuery({
    material: "椴木",
    thickness: "3",
    activeTool: "image",
    imageEngravingMode: "outline",
    target: "COM3@115200",
  });
  assert.equal(outlineQuery.get("target"), "COM3@115200");
  assert.equal(outlineQuery.get("purpose"), null);

  const textQuery = buildMaterialRecommendationQuery({
    material: "椴木",
    thickness: "3",
    activeTool: "text",
    textStyle: "fill",
    target: "COM3@115200",
  });
  assert.equal(textQuery.get("target"), "COM3@115200");
  assert.equal(textQuery.get("purpose"), null);

  // 2) 没动过滑块 + 有机器 photo 中间调：不提交 midtone_gamma，显示位置与文案按机器值并标“这台机器实测”
  const untouchedMachine = resolveImageMidtone({ midtoneGamma: "", midtoneTouched: false, machineMidtoneGamma: 1.35 });
  assert.equal(untouchedMachine.source, "machine");
  assert.equal(untouchedMachine.displayValue, 1.35);
  assert.equal(untouchedMachine.sliderValue, 1.35);
  assert.equal(untouchedMachine.shouldSubmit, false);
  assert.equal(untouchedMachine.submitValue, null);
  assert.equal(midtoneLabel("", { midtoneTouched: false, machineMidtoneGamma: 1.35 }), "1.35 · 更深 · 这台机器实测");
  assert.match(
    imageAdvancedSummary("jarvis", DEFAULT_IMAGE_EXTRAS, { midtoneTouched: false, machineMidtoneGamma: 1.35 }),
    /中间调更深 1\.35（这台机器实测）/,
  );
  assert.deepEqual(
    imageParamsPayload({ imageMode: "jarvis", extras: DEFAULT_IMAGE_EXTRAS, midtoneTouched: false }),
    { image_mode: "jarvis" },
  );

  // 3) 动过滑块（包括拖回 1）：必须显式提交 midtone_gamma（覆盖机器值）
  const touchedOne = resolveImageMidtone({ midtoneGamma: "1", midtoneTouched: true, machineMidtoneGamma: 1.35 });
  assert.equal(touchedOne.source, "user");
  assert.equal(touchedOne.shouldSubmit, true);
  assert.equal(touchedOne.submitValue, 1);
  assert.equal(midtoneLabel("1", { midtoneTouched: true, machineMidtoneGamma: 1.35 }), "1.00 · 不调整");
  assert.deepEqual(
    imageParamsPayload({
      imageMode: "jarvis",
      extras: { ...DEFAULT_IMAGE_EXTRAS, midtoneGamma: "1" },
      midtoneTouched: true,
    }),
    { image_mode: "jarvis", midtone_gamma: 1 },
  );
  assert.deepEqual(
    imageParamsPayload({
      imageMode: "jarvis",
      extras: { ...DEFAULT_IMAGE_EXTRAS, midtoneGamma: "0.85" },
      midtoneTouched: true,
    }),
    { image_mode: "jarvis", midtone_gamma: 0.85 },
  );

  // 4) 预览签名：没动过且无机器值时旧签名不变；有机器值、机器值变化或用户动过（含拖回 1）都让签名变化
  const baseImg = {
    activeTool: "image",
    uploadedImagePath: "cat.png",
    imageMode: "jarvis",
    imageExtras: { ...DEFAULT_IMAGE_EXTRAS },
    selectedMaterial: "椴木",
    selectedThickness: "3",
  };
  const sigLegacy = workbenchInputSignature(baseImg);
  const sigUntouchedNoMachine = workbenchInputSignature({ ...baseImg, midtoneTouched: false, machineMidtoneGamma: null });
  assert.equal(sigUntouchedNoMachine, sigLegacy, "没动过且无机器值时旧签名保持不变");

  const sigMachine135 = workbenchInputSignature({ ...baseImg, midtoneTouched: false, machineMidtoneGamma: 1.35 });
  const sigMachine120 = workbenchInputSignature({ ...baseImg, midtoneTouched: false, machineMidtoneGamma: 1.2 });
  const sigTouchedOne = workbenchInputSignature({
    ...baseImg,
    imageExtras: { ...DEFAULT_IMAGE_EXTRAS, midtoneGamma: "1" },
    midtoneTouched: true,
    machineMidtoneGamma: 1.35,
  });
  assert.notEqual(sigMachine135, sigLegacy, "命中机器中间调后签名必须与默认不同");
  assert.notEqual(sigMachine135, sigMachine120, "机器中间调变化后旧预览必须过期");
  assert.notEqual(sigTouchedOne, sigMachine135, "用户把滑块拖回 1 后签名必须变化");
  assert.notEqual(sigTouchedOne, sigLegacy, "显式拖回 1 与从未动过区分开");

  // 5) 监视舱参数来源与中间调来源
  const ts = Math.floor(new Date(2026, 11, 13, 9, 0, 0).getTime() / 1000);
  const wfMachine = {
    artifacts: {
      actual_params: { laser_max_power: 450, feed_rate: 1800, passes: 1, power_scale: 1000 },
      param_source: { kind: "machine", machine_name: "Studio-3020", updated_at: ts },
      midtone_gamma: 1.35,
      midtone_gamma_source: "machine",
    },
  };
  assert.equal(actualParamsText(wfMachine), "功率 45% · 1800 mm/min · 1 遍（这台机器实测 · 12/13）");
  assert.deepEqual(workflowParamSourceInfo(wfMachine), {
    kind: "machine",
    label: "这台机器实测 · 12/13",
    machineName: "Studio-3020",
  });
  assert.equal(workflowMidtoneNote(wfMachine), "中间调 1.35（这台机器实测）");
  assert.equal(
    workflowParamSourceInfo({ ...wfMachine, input: { manual_params: { power_percent: 45 } } }),
    null,
    "本次自定义时不覆盖为机器实测标签",
  );
  assert.equal(
    workflowMidtoneNote({ artifacts: { midtone_gamma: 1, midtone_gamma_source: "default" } }),
    "",
  );
  assert.equal(
    workflowMidtoneNote({ artifacts: { midtone_gamma: 1, midtone_gamma_source: "request" } }),
    "中间调 1.00（手动调整）",
  );
});

test("A2-3：工作台预览签名纳入材料库推荐线距 pixelSizeMm（含自定义功率速度场景）", () => {
  const base = {
    activeTool: "image",
    uploadedImagePath: "photo.png",
    selectedMaterial: "椴木",
    selectedThickness: "3",
    presetParams: "45/1800/1",
    pixelSizeMm: 0.1,
  };
  const sig010 = workbenchInputSignature(base);
  const sig015 = workbenchInputSignature({ ...base, pixelSizeMm: 0.15 });
  assert.notEqual(sig010, sig015, "材料库线距变化必须令工作台预览过期");

  const custom010 = workbenchInputSignature({
    ...base,
    customParams: true,
    customPower: "50",
    customFeed: "1500",
    customPasses: "1",
    pixelSizeMm: 0.1,
  });
  const custom015 = workbenchInputSignature({
    ...base,
    customParams: true,
    customPower: "50",
    customFeed: "1500",
    customPasses: "1",
    pixelSizeMm: 0.15,
  });
  assert.notEqual(custom010, custom015, "自定义功率速度时线距仍来自材料库，线距变化也必须标过期");
});

test("C1-6：最近任务仅在手动或反馈调参时开启自定义、补回填充/切割/走刀/雕刻路线，中间调区间对齐 0.4~2.5", async () => {
  const fs = await import("node:fs");
  const path = (await import("node:path")).default;
  const { fileURLToPath } = await import("node:url");
  const { recentTaskRecall, resolveImageMidtone } = await import("../src/shared/engrave/workbenchParams.js");

  // 1) 普通材料库参数任务（无 manual_params / regenerated_from）：即使有 actual_params 也不强开自定义
  const libraryText = {
    workflow_id: "wf-lib-text",
    source_type: "text",
    input: {
      text: "铭牌",
      font_size_mm: 10,
      laser_mode: "engrave",
      text_fill: "fill",
      material: "椴木",
      thickness_mm: 3,
      fill_options: { grouping: "individual", angle_deg: 45, cross_hatch: true, bidirectional: false, overscan_mm: 3.5 },
      cut_options: { kerf_mm: 0.12, overcut_mm: 0.4, lead_in_mm: 1.2, lead_out_mm: 0, lead_angle_deg: 60 },
      path_options: { prefer_corners: false, remove_overlaps: false },
    },
    artifacts: {
      engrave_route: "image",
      actual_params: { laser_max_power: 420, power_scale: 1000, feed_rate: 1800, passes: 1 },
    },
  };
  const recLib = recentTaskRecall(libraryText);
  assert.equal(recLib.custom, undefined, "普通材料库任务回填不得强开自定义参数");
  assert.equal(recLib.engraveRoute, "image", "文字任务回填必须保留原雕刻路线");
  for (const grouping of ["auto", "contour"]) {
    const rec = recentTaskRecall({ ...libraryText, input: { ...libraryText.input, fill_options: { grouping } } });
    assert.equal(rec.fillSettingsPatch.grouping, grouping, "回填请求时选的填法");
  }
  assert.deepEqual(recLib.fillSettingsPatch, {
    grouping: "individual",
    angleDeg: "45",
    crossHatch: true,
    bidirectional: false,
    overscanAuto: false,
    overscanMm: "3.5",
    kerfMm: "0.12",
    tabMode: "off",
    overcutMm: "0.4",
    leadInMm: "1.2",
    leadOutMm: "0",
    leadAngleDeg: "60",
    preferCorners: false,
    removeOverlaps: false,
  });

  // 2) 含 input.manual_params 或 regenerated_from 时才打开自定义参数
  const manualText = {
    ...libraryText,
    workflow_id: "wf-manual-text",
    input: {
      ...libraryText.input,
      manual_params: { power_percent: 65, feed_rate: 1200, passes: 2 },
    },
    artifacts: {
      ...libraryText.artifacts,
      actual_params: { laser_max_power: 650, power_scale: 1000, feed_rate: 1200, passes: 2 },
    },
  };
  assert.deepEqual(recentTaskRecall(manualText).custom, { power: "65", feed: "1200", passes: "2" });

  const regenText = {
    ...libraryText,
    workflow_id: "wf-regen-text",
    regenerated_from: "wf-lib-text",
    artifacts: {
      ...libraryText.artifacts,
      actual_params: { laser_max_power: 520, power_scale: 1000, feed_rate: 1500, passes: 1 },
    },
  };
  assert.deepEqual(recentTaskRecall(regenText).custom, { power: "52", feed: "1500", passes: "1" });

  // F10: 铭牌“外框没切透”反馈任务只调了 border_cut，回填不得误开内文自定义参数
  const borderCutFeedbackText = {
    ...libraryText,
    workflow_id: "wf-border-cut-fb",
    regenerated_from: "wf-lib-text",
    feedback_origin: {
      feedback_id: "fb-1",
      feedback_type: "not_cut_through",
      target_stage: "border_cut",
    },
    artifacts: {
      ...libraryText.artifacts,
      actual_params: { laser_max_power: 420, power_scale: 1000, feed_rate: 1800, passes: 1 },
      border_cut_params: { laser_max_power: 900, power_scale: 1000, feed_rate: 240, passes: 2 },
    },
  };
  assert.equal(
    recentTaskRecall(borderCutFeedbackText).custom,
    undefined,
    "外框没切透反馈任务回填不应开启内文自定义参数",
  );

  // 3) G-code 任务不打开自定义，且 HomePage.handleRecallTask 无 recall.custom 时必须显式关闭 customParams
  const gcodeWf = {
    workflow_id: "wf-gcode",
    source_type: "gcode",
    input: { material: "椴木", thickness_mm: 3, gcode_file: "uploads/demo.gcode" },
    artifacts: { actual_params: { laser_max_power: 500, power_scale: 1000, feed_rate: 1200, passes: 1 } },
  };
  assert.equal(recentTaskRecall(gcodeWf).custom, undefined);

  const frontendRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
  const draftSrc = fs.readFileSync(path.join(frontendRoot, "src/engrave/useEngraveDraft.js"), "utf8");
  const recallStart = draftSrc.indexOf("const recallFromWorkflow =");
  const recallBlock = draftSrc.slice(recallStart, draftSrc.indexOf("safeLog(", recallStart) + 120);
  assert.match(recallBlock, /setCustomParams\(false\)/, "回填非自定义/G-code 任务时必须显式关闭自定义参数");
  assert.match(recallBlock, /fillSettingsPatch/, "回填时必须恢复填充/切割/走刀设置");
  assert.match(recallBlock, /engraveRoute/, "回填文字任务时必须恢复雕刻路线");

  // 4) 中间调区间对齐后端 0.4 ~ 2.5，滑块夹紧在 0.5 ~ 2.0，超出滑块范围仍显示并提交实际值，且不破坏 r111 未动过不提交逻辑
  for (const okVal of ["0.4", "0.45", "2.3", "2.5"]) {
    const resolved = resolveImageMidtone({ midtoneGamma: okVal, midtoneTouched: true, machineMidtoneGamma: 1.2 });
    assert.equal(resolved.error, undefined, `中间调 ${okVal} 应通过前端校验`);
    assert.equal(resolved.displayValue, Number(okVal));
    assert.equal(resolved.shouldSubmit, true);
    assert.equal(resolved.submitValue, Number(okVal));
    assert.ok(resolved.sliderValue >= 0.5 && resolved.sliderValue <= 2, `滑块位置应夹紧在 0.5~2（${okVal}）`);
    assert.deepEqual(
      imageParamsPayload({
        imageMode: "jarvis",
        extras: { ...DEFAULT_IMAGE_EXTRAS, midtoneGamma: okVal },
        midtoneTouched: true,
      }),
      { image_mode: "jarvis", midtone_gamma: Number(okVal) },
    );
  }
  assert.equal(midtoneLabel("0.4", { midtoneTouched: true }), "0.40 · 更浅");
  assert.equal(midtoneLabel("2.45", { midtoneTouched: true }), "2.45 · 更深");
  for (const badVal of ["0.39", "2.51"]) {
    assert.match(
      imageParamsPayload({
        imageMode: "jarvis",
        extras: { ...DEFAULT_IMAGE_EXTRAS, midtoneGamma: badVal },
        midtoneTouched: true,
      }).error,
      /0\.4 ~ 2\.5/,
    );
  }
  // r111 保护：未动过时仍不提交，且使用机器值（含 0.4 / 2.4）
  const untouched = resolveImageMidtone({ midtoneGamma: "", midtoneTouched: false, machineMidtoneGamma: 2.4 });
  assert.equal(untouched.source, "machine");
  assert.equal(untouched.displayValue, 2.4);
  assert.equal(untouched.sliderValue, 2);
  assert.equal(untouched.shouldSubmit, false);
  assert.equal(untouched.submitValue, null);
});

test("F2：工作台预览签名纳入生效的机器实测来源且处理 409 提示", async () => {
  const { isWorkbenchPreviewStale, workbenchInputSignature } = await import("../src/shared/engrave/workbenchParams.js");
  const sigA = workbenchInputSignature({
    activeTool: "text",
    textContent: "MOSS",
    selectedMaterial: "椴木",
    selectedThickness: "3",
    targetKey: "network:10.0.1.10:23",
  });
  const sigB = workbenchInputSignature({
    activeTool: "text",
    textContent: "MOSS",
    selectedMaterial: "椴木",
    selectedThickness: "3",
    targetKey: "network:10.0.1.20:23",
  });
  assert.notEqual(sigA, sigB, "切换 targetKey 必须让工作台预览签名变化");
  assert.equal(isWorkbenchPreviewStale(sigA, sigB), true);
  const { readPageSource } = await import("./pageSource.mjs");
  const draftSrc = readPageSource("engrave/useEngraveDraft.js");
  const sendSrc = readPageSource("engrave/useEngraveSend.js");
  assert.match(draftSrc, /targetKey:\s*machineParamSignature\(paramSource\)/, "工作台签名按生效的机器实测来源，而不是裸连接目标");
  assert.match(sendSrc, /preview_machine_mismatch/, "useEngraveSend 应处理 409 preview_machine_mismatch 提示");
});
