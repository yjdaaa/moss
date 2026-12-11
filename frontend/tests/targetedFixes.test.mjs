import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { createServer } from "vite";
import { formatFramingStatus } from "../src/drawConnection.js";
import { readPageSource } from "./pageSource.mjs";

const testsDir = path.dirname(fileURLToPath(import.meta.url));
const srcRoot = path.resolve(testsDir, "../src");

test("画板同步失败或恢复时更新独立告警，保留撤销清空等操作提示", () => {
  const source = readPageSource("pages/DrawPage.jsx");
  const sync = source.slice(source.indexOf("const syncDrawStateToBackend"), source.indexOf("const applyRemoteSceneToBoard"));
  assert.match(sync, /if \(res\.ok\)\s*\{\s*setDrawSyncWarning\(""\)/);
  assert.match(sync, /setDrawSyncWarning\([^\n]+同步到本机服务失败/);
  assert.match(sync, /setDrawSyncWarning\([^\n]+暂未同步到本机服务/);
  assert.doesNotMatch(sync, /setStatus\(/);
  assert.match(source, /role="status">\{status\}/);
  assert.match(source, /role="alert">\{drawSyncWarning\}/);
  assert.match(source, /setStatus\([^\n]+撤销清空/);
});

test("DrawPage 统一复用 client.js postJson 契约，走边框成功不再误报未知错误", () => {
  const drawSource = readPageSource("pages/DrawPage.jsx");
  assert.doesNotMatch(drawSource, /async\s+function\s+postJson\s*\(/, "不得再维护重复解包版 postJson");
  assert.match(drawSource, /import\s*\{[^}]*\bpostJson\b[^}]*\}\s*from\s*["']\.\.\/api\/client\.js["']/);

  assert.equal(
    formatFramingStatus({ status: 200, ok: true, data: { success: true, result: { framed: true } } }, 80, 50),
    "走边框完成 (80.0 x 50.0 mm，未出光)",
  );
  assert.equal(
    formatFramingStatus({ status: 200, ok: true, data: { success: true } }, 45.25, 30),
    "走边框完成 (45.3 x 30.0 mm，未出光)",
  );
  assert.equal(
    formatFramingStatus({ status: 400, ok: false, data: { success: false, result: "控制器忙" } }, 80, 50),
    "走边框未完成：控制器忙",
  );
});

test("VoiceAgentCard 5 秒轮询保脏、VoicePage 链路提示、HomePage 预览不漏 Blob、MaterialModal 多厚度保存与整材删除", async () => {
  const voicePageSource = readFileSync(path.join(srcRoot, "pages/VoicePage.jsx"), "utf8");
  assert.doesNotMatch(voicePageSource, /第三方工具（与链路无关）/);
  assert.match(voicePageSource, /第三方扩展与本机代理（内置服务链路调用）/);
  assert.match(voicePageSource, /第三方 MCP 工具与本机 Agent 仅在“MOSS 内置服务”链路下对语音开放/);

  const approvalSource = readFileSync(path.join(srcRoot, "components/ApprovalCenter.jsx"), "utf8");
  assert.match(approvalSource, /approval-agent-preview/);
  const dockSource = readFileSync(path.join(srcRoot, "components/JobProgressDock.jsx"), "utf8");
  assert.match(dockSource, /\/api\/jobs\/acknowledge-stop/);
  assert.match(dockSource, /已确认停稳/);

  const server = await createServer({
    configFile: false,
    appType: "custom",
    logLevel: "silent",
    optimizeDeps: { noDiscovery: true },
    server: { middlewareMode: true, hmr: false, watch: null },
  });
  try {
    const { shouldSyncAgentFormOnPoll } = await server.ssrLoadModule("/src/components/VoiceAgentCard.jsx");
    const { loadWorkbenchPreviewUrl } = await server.ssrLoadModule("/src/pages/HomePage.jsx");
    const {
      parseThicknessList,
      formatFeedRateHint,
      buildMaterialSavePayload,
      buildMaterialDeletePayload,
    } = await server.ssrLoadModule("/src/components/MaterialModal.jsx");

    const saved = { enabled: false, workspace: "", codex_executable: "", claude_executable: "" };
    assert.equal(
      shouldSyncAgentFormOnPoll({ loaded: false, saving: false, saved, config: saved }),
      true,
      "首次加载允许填入初始配置",
    );
    assert.equal(
      shouldSyncAgentFormOnPoll({ loaded: true, saving: false, saved, config: { ...saved } }),
      true,
      "未修改时轮询可同步配置",
    );
    assert.equal(
      shouldSyncAgentFormOnPoll({
        loaded: true,
        saving: false,
        saved,
        config: { ...saved, enabled: true, workspace: "C:\\work" },
      }),
      false,
      "存在未保存输入时 5 秒轮询不得覆盖表单",
    );
    assert.equal(
      shouldSyncAgentFormOnPoll({ loaded: true, saving: true, saved, config: { ...saved } }),
      false,
      "保存请求进行中时轮询不得覆盖表单",
    );

    // 乱序时序：轮询 A（pollEpoch=1）在保存 B（使 currentEpoch 升至 3）开始前发出，
    // 保存 B 完成后即使 saving=false 且 config===saved（表单已不脏），旧轮询 A 返回也必须被拒绝回滚
    const savedB = { ...saved, enabled: true, workspace: "C:\\project-b" };
    assert.equal(
      shouldSyncAgentFormOnPoll({
        pollEpoch: 1,
        currentEpoch: 3,
        loaded: true,
        saving: false,
        saved: savedB,
        config: { ...savedB },
      }),
      false,
      "保存前发起的过期轮询响应绝不能覆盖刚保存成功的新配置",
    );
    assert.equal(
      shouldSyncAgentFormOnPoll({
        pollEpoch: 3,
        currentEpoch: 3,
        loaded: true,
        saving: false,
        saved: savedB,
        config: { ...savedB },
      }),
      true,
      "保存完成后新发起的同世代轮询正常同步",
    );

    let blobFetches = 0;
    const localUrl = await loadWorkbenchPreviewUrl("out/preview 1.png", {
      remote: false,
      fetchBlobUrl: async () => {
        blobFetches += 1;
        return "blob:http://127.0.0.1/unused";
      },
      resolveUrl: (p) => `http://127.0.0.1:9666${p}`,
    });
    assert.equal(blobFetches, 0, "桌面/本机模式不创建未释放的 blob URL");
    assert.equal(localUrl, "http://127.0.0.1:9666/preview?path=out%2Fpreview%201.png");

    const remoteUrl = await loadWorkbenchPreviewUrl("out/preview 1.png", {
      remote: true,
      fetchBlobUrl: async (file) => {
        blobFetches += 1;
        assert.equal(file, "out/preview 1.png");
        return "blob:http://127.0.0.1/auth-preview";
      },
      resolveUrl: (p) => p,
    });
    assert.equal(blobFetches, 1);
    assert.equal(remoteUrl, "blob:http://127.0.0.1/auth-preview");

    const thickList = parseThicknessList("3, 5，8");
    assert.deepEqual(thickList, [3, 5, 8]);

    const outlineSave = buildMaterialSavePayload({
      material: "椴木",
      thickList,
      power: 60,
      speed: 25,
      laserMode: "engrave",
      engravingMode: "outline",
    });
    assert.equal(outlineSave.thickness_mm, 3);
    assert.equal(outlineSave.laser_max_power, 600);
    assert.equal(outlineSave.feed_rate, 1500);
    assert.deepEqual(Object.keys(outlineSave.thicknesses), ["3", "5", "8"]);
    assert.deepEqual(outlineSave.thicknesses["5"], {
      engrave: {
        outline: {
          laser_min_power: 0,
          laser_max_power: 600,
          feed_rate: 1500,
          travel_rate: 3000,
          threshold: -1,
          passes: 1,
          pixel_size_mm: 0.1,
        },
      },
    });

    const cutSave = buildMaterialSavePayload({
      material: "亚克力",
      thickList: [3, 5],
      power: 85,
      speed: 10,
      laserMode: "cut",
      engravingMode: "cut",
    });
    assert.deepEqual(cutSave.thicknesses["3"], {
      cut: {
        laser_min_power: 0,
        laser_max_power: 850,
        feed_rate: 600,
        travel_rate: 3000,
        threshold: -1,
        passes: 1,
        pixel_size_mm: 0.1,
      },
    });

    assert.deepEqual(buildMaterialDeletePayload("椴木"), {
      action: "delete",
      material: "椴木",
      thickness_mm: 0,
      confirmed: true,
    });

    // 编辑已有材料增删厚度时：保留原各厚度独立精细参数，并标记 prune_missing_thicknesses
    const preserved = buildMaterialSavePayload({
      material: "胡桃木",
      thickList: [2, 6],
      power: 50,
      speed: 20,
      laserMode: "cut",
      engravingMode: "cut",
      existingThicknesses: {
        "2": {
          cut: {
            laser_min_power: 15,
            laser_max_power: 720,
            feed_rate: 410,
            travel_rate: 2800,
            threshold: 128,
            passes: 3,
            pixel_size_mm: 0.08,
            notes: "精切三遍",
          },
        },
        "4": {
          cut: {
            laser_min_power: 0,
            laser_max_power: 850,
            feed_rate: 300,
            travel_rate: 3000,
            threshold: 128,
            passes: 2,
            pixel_size_mm: 0.1,
          },
        },
      },
      targetThickness: "2",
      paramsChanged: false,
      pruneMissingThicknesses: true,
    });
    assert.equal(preserved.prune_missing_thicknesses, true);
    assert.deepEqual(Object.keys(preserved.thicknesses), ["2", "6"]);
    assert.equal(preserved.thicknesses["2"].cut.laser_max_power, 720, "未改功率速度时保留 2mm 原有精细功率");
    assert.equal(preserved.thicknesses["2"].cut.passes, 3, "保留原有遍数");
    assert.equal(preserved.thicknesses["2"].cut.threshold, 128, "保留原有阈值");
    assert.equal(preserved.thicknesses["2"].cut.notes, "精切三遍", "保留原有备注");
    assert.equal(preserved.thicknesses["6"].cut.laser_max_power, 500, "新增 6mm 厚度使用弹窗参数");
    assert.equal(preserved.thicknesses["6"].cut.threshold, -1, "新增切割厚度默认 threshold 为 -1");

    // 调整单个厚度功率速度时：仅更新 targetThickness，其余既有厚度独立精细参数完整保留
    const singleThickEdited = buildMaterialSavePayload({
      material: "胡桃木",
      thickList: [2, 4],
      power: 60,
      speed: 15,
      laserMode: "cut",
      engravingMode: "cut",
      existingThicknesses: {
        "2": { cut: { laser_min_power: 15, laser_max_power: 720, feed_rate: 410, travel_rate: 2800, threshold: 128, passes: 3, pixel_size_mm: 0.08, notes: "精切三遍" } },
        "4": { cut: { laser_min_power: 0, laser_max_power: 850, feed_rate: 300, travel_rate: 3000, threshold: -1, passes: 2, pixel_size_mm: 0.1, notes: "厚板慢切" } },
      },
      targetThickness: "2",
      paramsChanged: true,
      pruneMissingThicknesses: true,
    });
    assert.equal(singleThickEdited.thicknesses["2"].cut.laser_max_power, 600, "目标厚度应用新功率");
    assert.equal(singleThickEdited.thicknesses["2"].cut.feed_rate, 900, "目标厚度应用新速度");
    assert.equal(singleThickEdited.thicknesses["2"].cut.passes, 3, "目标厚度保留遍数");
    assert.equal(singleThickEdited.thicknesses["4"].cut.laser_max_power, 850, "非目标厚度保留原功率");
    assert.equal(singleThickEdited.thicknesses["4"].cut.feed_rate, 300, "非目标厚度保留原速度");
    assert.equal(singleThickEdited.thicknesses["4"].cut.passes, 2, "非目标厚度保留原遍数");
    assert.equal(singleThickEdited.thicknesses["4"].cut.notes, "厚板慢切", "非目标厚度保留原备注");

    const partialModeAndCanonicalKey = buildMaterialSavePayload({
      material: "胡桃木",
      thickList: [2, 4, 6],
      power: 60,
      speed: 15,
      laserMode: "cut",
      passesOverride: 3,
      existingThicknesses: {
        "2": { cut: { laser_min_power: 0, laser_max_power: 700, feed_rate: 480, travel_rate: 3000, threshold: -1, passes: 2, pixel_size_mm: 0.1 } },
        "4.0": { engrave: { raster: { laser_min_power: 0, laser_max_power: 350, feed_rate: 1800, travel_rate: 3000, threshold: -1, passes: 1, pixel_size_mm: 0.1 } } },
      },
      targetThickness: "2",
      paramsChanged: true,
      pruneMissingThicknesses: true,
    });
    assert.deepEqual(partialModeAndCanonicalKey.thicknesses["4.0"], {}, "仅存了光栅的非目标厚度 4.0 不得被捏造 cut 参数，且保留原键名防重复");
    assert.equal(partialModeAndCanonicalKey.thicknesses["4"], undefined, "不得额外生成数值重复的 '4' 键");
    assert.equal(partialModeAndCanonicalKey.thicknesses["6"].cut.laser_max_power, 600, "新增厚度 6 正常写入新参数");

    // 弹窗直接输入 mm/min (feedRate) 时，非 60 整倍数（如 1000 mm/min）往返零漂移
    const exactFeedSave = buildMaterialSavePayload({
      material: "椴木",
      thickList: [3],
      power: 45,
      feedRate: 1000,
      laserMode: "engrave",
      engravingMode: "raster",
    });
    assert.equal(exactFeedSave.feed_rate, 1000, "直接传入 mm/min 不经过 mm/s 取整漂移");
    assert.equal(exactFeedSave.thicknesses["3"].engrave.raster.feed_rate, 1000);
    assert.equal(formatFeedRateHint(1800), "约 30 mm/s");
    assert.equal(formatFeedRateHint(1000), "约 16.7 mm/s");
    assert.equal(formatFeedRateHint(""), "约 — mm/s");
  } finally {
    await server.close();
  }
});

test("工作台预览：不伪造 SHA-256、不跳过 HTTP 状态检查，统一走 fetchPreviewText", () => {
  const home = readPageSource("pages/HomePage.jsx");
  assert.doesNotMatch(home, /d8f2b1a9/, "不得用假摘要兜底");
  assert.doesNotMatch(home, /preview\?path=\$\{encodeURIComponent\([^)]*gcode/i, "G-code 预览统一走 fetchPreviewText");
  assert.match(home, /fetchPreviewText\(/, "按需加载 G-code 必须统一走 fetchPreviewText");
  assert.match(home, /摘要不可用/);
  const twin = readFileSync(path.join(srcRoot, "pages/TwinPage.jsx"), "utf8");
  assert.match(twin, /fetchTwinBundle\(wf\.workflow_id/, "任务加载应优先走规范二进制刀路包 /api/twin/bundle");
  assert.match(twin, /fetchPreviewText\(gcodeFile\)/, "二进制包不可用时平滑回退 fetchPreviewText");
  assert.match(twin, /seq !== workflowLoadSeqRef\.current/, "旧任务刀路响应不得覆盖新选中的任务");
  assert.match(
    twin,
    /commitLoaded\(\{\s*workflow:\s*wf,\s*gcodeText:\s*"",\s*prebuiltToolpath:\s*decoded\s*\}\)/,
    "二进制刀路加载须与 workflow 原子提交",
  );
  assert.match(
    twin,
    /commitLoaded\(\{\s*workflow:\s*wf,\s*gcodeText:\s*text,\s*prebuiltToolpath:\s*parsed\s*\}\)/,
    "文本回退路径须与 workflow 原子提交，避免旧刀路被重复解析",
  );
});

test("四个页面共用 usePageEmergencyStop 两段式急停；走边框与标定矩阵发送先确认，急停路径不加确认", () => {
  for (const file of ["pages/HomePage.jsx", "pages/DrawPage.jsx", "pages/TwinPage.jsx", "pages/MaterialLabPage.jsx"]) {
    const source = readPageSource(file);
    assert.match(source, /usePageEmergencyStop\(/, `${file} 必须复用共享页面急停`);
    assert.doesNotMatch(source, /onEmergencyStop\(/, `${file} 不得自行再注册一份急停监听`);
  }
  const matLab = readPageSource("pages/MaterialLabPage.jsx");
  const sendMatrix = matLab.slice(matLab.indexOf("const handleSendMatrix = async () =>"), matLab.indexOf("const startMatrixPolling"));
  assert.ok(sendMatrix.indexOf("showConfirm(") > 0 && sendMatrix.indexOf("showConfirm(") < sendMatrix.indexOf('postJson("/api/material-lab/send"'), "标定矩阵发送必须先确认再出光");
  const hook = readFileSync(path.join(srcRoot, "usePageEstop.js"), "utf8");
  assert.doesNotMatch(hook, /showConfirm/, "急停路径不得增加确认框");
  const draw = readPageSource("pages/DrawPage.jsx");
  const framing = draw.slice(draw.indexOf("async function runFraming()"), draw.indexOf("usePageEmergencyStop("));
  assert.ok(framing.indexOf("showConfirm(") > 0 && framing.indexOf("showConfirm(") < framing.indexOf('postJson("/api/device/framing"'), "走边框必须先确认再下发");
  assert.match(framing, /if \(!confirmed\)/);
  assert.match(framing, /buildDrawFramingPayload\(/, "画板走边框必须经 buildDrawFramingPayload 附带 relative_to_head");
  assert.doesNotMatch(draw, /function\s+cacheBust\s*\(/, "PreviewImage 渲染期不得拼 Date.now() 导致敲字时反复重拉大图");
  assert.match(draw, /const \[offlineSdChoice, setOfflineSd\] = React\.useState\(false\)/, "画板确认弹窗默认走在线流式发送，不得默认强勾 SD 脱机");
  const home = readPageSource("pages/HomePage.jsx");
  const wbFraming = home.slice(home.indexOf("const handleFraming = async () =>"), home.indexOf("const handleExportGcode = async () =>"));
  assert.ok(wbFraming.indexOf("showConfirm(") > 0 && wbFraming.indexOf("showConfirm(") < wbFraming.indexOf('postJson("/api/device/framing"'), "工作台走边框必须先确认再下发");
  assert.match(wbFraming, /if \(!confirmed\)/);
  assert.doesNotMatch(draw, /^const DEFAULT_FORM = \{[\s\S]*?localStorage\.getItem/m, "模块顶层不得直接读 localStorage");
});

test("全局浮层、语音子卡、摄像头与 3D 视口边界回归（防轮询分裂、防旧设备误发、防输入吞字符与减弱动画残留）", () => {
  const aiPreview = readFileSync(path.join(srcRoot, "components/AiPreviewCenter.jsx"), "utf8");
  assert.match(aiPreview, /const liveConn = connectionView\(savedConnectionForm\(\)\)/, "AI 预览窗提交前必须实时复核最新设备连接目标");
  assert.match(aiPreview, /目标设备已变更为/, "设备目标变更时须拦截并要求重新确认");

  const dock = readFileSync(path.join(srcRoot, "components/JobProgressDock.jsx"), "utf8");
  assert.match(dock, /const myGen = \+\+pollGen/, "进度浮层必须用世代号拦截切窗口时的并发轮询分裂");
  assert.match(dock, /myGen !== pollGen/);

  const approval = readFileSync(path.join(srcRoot, "components/ApprovalCenter.jsx"), "utf8");
  assert.match(approval, /if \(!shown \|\| failure \|\| busy \|\| remaining > 0\) return;\s*removeShown\(shown\.approval_id\)/, "倒计时过期移除须经 removeShown 同步顶栏待审批计数");

  // 2026-11-26 Jev 一节抽成 JevSettingsSection（偏好设置与语音中心官方链路共用）
  const settings = readFileSync(path.join(srcRoot, "components/JevSettingsSection.jsx"), "utf8");
  assert.match(
    settings,
    /const savedOk = await saveJevSettings\(\{ silentSuccess: true \}\);\s*if \(!savedOk\) return;/,
    "未保存新 Jev 密钥时必须先走保存且保存失败时立即中止，不得静默测旧密钥",
  );

  const homeCard = readFileSync(path.join(srcRoot, "components/VoiceHomeCard.jsx"), "utf8");
  assert.match(homeCard, /media_text:\s*raw/, "家居媒体白名单须保留原始换行草稿，避免回车被实时吃掉");

  const pluginsCard = readFileSync(path.join(srcRoot, "components/VoicePluginsCard.jsx"), "utf8");
  assert.match(pluginsCard, /parseOptionalNumber\(config\.weather_latitude/, "天气经纬度编辑期保留文本，保存时再转数字，不吃小数点与负号");

  const speakerCard = readFileSync(path.join(srcRoot, "components/VoiceSpeakerCard.jsx"), "utf8");
  assert.match(speakerCard, /disabled=\{busy\|\|!activeTarget/, "声纹采集按钮须校验有效在线会话，防设备重连后假亮静默");

  const cameraPage = readFileSync(path.join(srcRoot, "pages/CameraPage.jsx"), "utf8");
  assert.match(cameraPage, /prefers-reduced-motion:\s*reduce/, "系统开启减弱动画时须单层替换画面，避免旧帧残留 DOM");

  const twinStage = readFileSync(path.join(srcRoot, "components/TwinStage3D.jsx"), "utf8");
  assert.match(twinStage, /isDirectHardwareCoord/, "实机遥测 MPos/WPos 坐标不得二次叠加虚拟木牌偏置与缩放");

  const home = readPageSource("pages/HomePage.jsx");
  const editMatBlock = home.slice(home.indexOf('id="wb-material"'), home.indexOf("调整库内参数") + 50);
  assert.match(editMatBlock, /\/api\/material-lab\/export/, "工作台调整库内参数须拉取完整各厚度参数传入 existing_thicknesses");
  assert.match(editMatBlock, /existing_thicknesses:\s*existingThicknesses/);

  const matModal = readFileSync(path.join(srcRoot, "components/MaterialModal.jsx"), "utf8");
  assert.match(matModal, /if \(isEditing && !resolvedExistingThicknesses\)/, "MaterialModal 编辑缺省 existing_thicknesses 时须兜底拉取防覆盖");

  const matLab = readPageSource("pages/MaterialLabPage.jsx");
  const connModal = readFileSync(path.join(srcRoot, "components/DeviceConnectionModal.jsx"), "utf8");
  assert.match(connModal, /<option value="__custom__">✎ 手动输入串口…<\/option>/, "全站统一设备连接弹窗串口下拉须支持手动输入串口号");
  assert.match(connModal, /!String\(serialPort \|\| ""\)\.trim\(\)/, "统一连接弹窗刷新串口列表不得覆盖用户已存的非空串口号");
  assert.match(matLab, /id="lab-open-connection"/, "材料实验室连接条须接入统一设备连接弹窗");
  assert.doesNotMatch(matLab, /\/api\/ui\/serial-ports/, "材料实验室挂载不得自行拉取串口列表覆写全局已存串口");

  // 顶部混搭栏与录真话测实现在 voice-builtin/ 下（2026-11-13 从 VoiceBuiltinCard.jsx 原样搬出）
  const builtinCard = readFileSync(path.join(srcRoot, "components/voice-builtin/BuiltinModelGroups.jsx"), "utf8");
  assert.match(builtinCard, /if \(micOpeningRef\.current\)/, "录真话测在系统授权弹窗期间须防双击重入");
  assert.match(builtinCard, /ctx\.state === "suspended"[\s\S]{0,80}ctx\.resume\(\)/, "新建 AudioContext 处于挂起态时须调用 resume()");
  assert.match(builtinCard, /stopMicSession\(true\)/, "切换模型来源与卸载时须中止在途录音与麦克风授权");
  assert.match(builtinCard, /disabled=\{Boolean\(busy \|\| mixBusy \|\| pipeline\?\.running \|\| recordingChain \|\| openingMic\)\}/, "试跑与录音期间须禁用整栏模型切换下拉框");
});

test("前端安全与状态止血回归护栏（发送未知结果、拖拽不吞急停、局域网鉴权预览、弹窗层级与关闭重置）", () => {
  // C-1: HomePage / MaterialLabPage / AiPreviewCenter 遇到 res.status === 0 必须按结果未知继续轮询
  const homeSrc = readFileSync(path.join(srcRoot, "pages/HomePage.jsx"), "utf8");
  assert.equal((homeSrc.match(/res\.status === 0/g) || []).length >= 2, true, "工作台发送与续雕均须处理 status === 0");
  assert.match(homeSrc, /sendInFlightRef\.current/, "工作台确认开刻后自动握手期间须防重入双发");

  // 2026-11-21：结果未知的转移抽到 materialLabState.matrixSendOutcome（行为见 materialLabState.test.mjs），页面按 poll 轮询
  const matLabSrc = readFileSync(path.join(srcRoot, "pages/MaterialLabPage.jsx"), "utf8");
  const matLabStateSrc = readFileSync(path.join(srcRoot, "materialLabState.js"), "utf8");
  assert.match(matLabStateSrc, /res\?\.status === 0[\s\S]{0,600}poll: true/, "材料矩阵发送断连须继续轮询原任务");
  assert.match(matLabSrc, /matrixSendOutcome\(res, built\)[\s\S]{0,300}if \(outcome\.poll\) startMatrixPolling\(matrixId\)/, "材料矩阵页须按发送结果的 poll 继续轮询原任务");

  const aiPreviewSrc = readFileSync(path.join(srcRoot, "components/AiPreviewCenter.jsx"), "utf8");
  assert.match(aiPreviewSrc, /res\.status === 0[\s\S]{0,600}connectionLost:\s*true/, "AI 预览窗开刻断连须转入跟踪态");

  // C-2: WorkbenchCanvas 拖拽吞 click 必须带 setTimeout 撤除、监听 pointercancel 并在卸载时清理
  const canvasSrc = readFileSync(path.join(srcRoot, "components/WorkbenchCanvas.jsx"), "utf8");
  assert.match(canvasSrc, /window\.setTimeout\(\(\)\s*=>\s*\{\s*document\.removeEventListener\("click",\s*swallowClick/);
  assert.match(canvasSrc, /pointercancel/);

  // C-3: PreviewImage 与 WorkbenchMonitorCard 均按 isRemoteMode() || Boolean(readAuthToken()) 走鉴权 blob
  const previewImgSrc = readFileSync(path.join(srcRoot, "components/draw/PreviewImage.jsx"), "utf8");
  assert.match(previewImgSrc, /isRemoteMode\(\)\s*\|\|\s*Boolean\(readAuthToken\(\)\)/);
  const monitorSrc = readFileSync(path.join(srcRoot, "components/workbench/WorkbenchMonitorCard.jsx"), "utf8");
  assert.match(monitorSrc, /if\s*\(isRemoteMode\(\)\s*\|\|\s*Boolean\(readAuthToken\(\)\)\)\s*return;/);

  // C-4: ApprovalCenter 必须压在 AiPreviewCenter 之上
  const approvalSrc = readFileSync(path.join(srcRoot, "components/ApprovalCenter.jsx"), "utf8");
  assert.match(approvalSrc, /approval-center-modal/);

  // C-5: MaterialModal 过滤 surface 键且按 resolvedExistingThicknesses 判裁剪
  const matModalSrc = readFileSync(path.join(srcRoot, "components/MaterialModal.jsx"), "utf8");
  assert.match(matModalSrc, /pruneMissingThicknesses:\s*isEditing && Boolean\(resolvedExistingThicknesses\)/);

  // C-7: SettingsModal 与 CloseConfirmModal 采用外层 visible 卸载重置内层状态
  const settingsSrc = readFileSync(path.join(srcRoot, "components/SettingsModal.jsx"), "utf8");
  assert.match(settingsSrc, /if\s*\(!props\.visible\)\s*return null;\s*return <SettingsModalBody/);
  const closeSrc = readFileSync(path.join(srcRoot, "components/CloseConfirmModal.jsx"), "utf8");
  assert.match(closeSrc, /if\s*\(!visible\)\s*return null;\s*return <CloseConfirmModalBody/);

  // C-13: LiveDebugTraces 清空确认使用合法 warning + danger
  const tracesSrc = readFileSync(path.join(srcRoot, "components/voice-builtin/LiveDebugTraces.jsx"), "utf8");
  assert.match(tracesSrc, /tone:\s*"warning",\s*danger:\s*true/);

  // Round-1 复核补齐：串口未知结果急停目标格式、DrawMaterialCard 表面材料、TwinPage 轮询防死锁、5 个语音卡单调序守卫
  // 2026-11-21：格式拼装抽到纯函数（workbenchParams.workbenchCanonicalTarget / materialLabState.matrixSendOutcome，均有行为单测）
  const workbenchParamsSrc = readFileSync(path.join(srcRoot, "workbenchParams.js"), "utf8");
  assert.equal((homeSrc.match(/const canonicalTarget = workbenchCanonicalTarget\(deviceConnection\)/g) || []).length, 4, "工作台开刻与续雕的断连、异常四处都须补规范目标");
  assert.match(workbenchParamsSrc, /\$\{serialPort\}@\$\{Number\(baudrate\) \|\| 115200\}/);
  assert.match(matLabStateSrc, /\$\{payload\.port\}@\$\{Number\(payload\.baudrate\) \|\| 115200\}/);
  assert.match(aiPreviewSrc, /const canonicalTarget =[\s\S]{0,160}\$\{liveConn\.payload\.port\}@\$\{Number\(liveConn\.payload\.baudrate\) \|\| 115200\}/);

  const drawMatSrc = readFileSync(path.join(srcRoot, "components/draw/DrawMaterialCard.jsx"), "utf8");
  assert.match(drawMatSrc, /if \(isSurfaceOnly\) return null;/, "仅表面通用条目的材料直接隐藏厚度选择框");

  const twinSrc = readFileSync(path.join(srcRoot, "pages/TwinPage.jsx"), "utf8");
  assert.equal((twinSrc.match(/telemetryInFlightRef\.current = false;/g) || []).length >= 3, true);
  assert.match(twinSrc, /if \(telemetryInFlightRef\.current\)\s*\{\s*if \(!cancelled && !document\.hidden\)/);
  assert.match(
    twinSrc,
    /const committed = await loadWorkflowToolpath\(firstWithGcode\);\s*if \(committed && \(firstWithGcode\.status === "sending" \|\| firstWithGcode\.send_result\?\.running\)\) \{\s*setDriveMode\("job"\);\s*\}/,
    "TwinPage 仅在最近任务刀路通过序号守卫并成功提交时才切入 job 模式",
  );
  const assetsSrc = readFileSync(path.join(srcRoot, "components/workbench/useWorkbenchAssets.js"), "utf8");
  assert.match(
    assetsSrc,
    /if \(!mountedRef\.current \|\| workflowAssetSeqRef\.current !== assetSeq\) \{\s*if \(typeof nextUrl === "string" && nextUrl\.startsWith\("blob:"\)\) URL\.revokeObjectURL\(nextUrl\);\s*return;\s*\}/,
    "useWorkbenchAssets 在过期序号或卸载后必须回收 blobUrl 并立即返回",
  );

  for (const rel of [
    "pages/VoicePage.jsx",
    "components/VoiceFirmwareCard.jsx",
    "components/VoiceWakeWordCard.jsx",
    "components/VoiceAgentCard.jsx",
    "components/VoiceHomeApprovalCard.jsx",
  ]) {
    const s = readFileSync(path.join(srcRoot, rel), "utf8");
    assert.match(s, /SeqRef\.current/, `${rel} 须有单调序号守卫防乱序覆盖`);
    assert.match(s, /InFlightRef\.current|inFlightRef\.current/, `${rel} 须有单飞守卫防慢轮询堆积`);
  }
});

test("P3：uploadRawFile 优先走 /api/upload/raw 二进制直传并仅在 404 时回退 /api/upload，工作台按需开启 defer_gcode", async () => {
  const { uploadRawFile } = await import("../src/api/client.js");
  const prevFetch = globalThis.fetch;
  const prevWindow = globalThis.window;
  try {
    globalThis.window = {
      location: { origin: "http://127.0.0.1:8766" },
      dispatchEvent() {},
    };
    const calls = [];
    globalThis.fetch = async (url, init) => {
      calls.push({ url: String(url), init });
      return new Response(
        JSON.stringify({ success: true, result: { file_path: "1_abc_photo.png", size: 4 } }),
        { status: 200, headers: { "Content-Type": "application/json" } },
      );
    };
    const blob = new Blob([new Uint8Array([0x89, 0x50, 0x4e, 0x47])]);
    const okRes = await uploadRawFile(blob, "测试图.png");
    assert.equal(okRes.ok, true);
    assert.equal(calls.length, 1);
    assert.match(calls[0].url, /\/api\/upload\/raw$/);
    const sentHeaders = new Headers(calls[0].init.headers);
    assert.equal(sentHeaders.get("content-type"), "application/octet-stream");
    assert.equal(sentHeaders.get("x-upload-filename"), encodeURIComponent("测试图.png"));

    // 404 时平滑回退 /api/upload Base64
    const fallbackCalls = [];
    globalThis.fetch = async (url, init) => {
      fallbackCalls.push({ url: String(url), init });
      if (String(url).endsWith("/api/upload/raw")) {
        return new Response(JSON.stringify({ success: false, result: "未找到路径" }), {
          status: 404,
          headers: { "Content-Type": "application/json" },
        });
      }
      return new Response(
        JSON.stringify({ success: true, result: { file_path: "fallback.png", size: 4 } }),
        { status: 200, headers: { "Content-Type": "application/json" } },
      );
    };
    const fbRes = await uploadRawFile(blob, "legacy.png");
    assert.equal(fbRes.ok, true);
    assert.equal(fallbackCalls.length, 2);
    assert.match(fallbackCalls[0].url, /\/api\/upload\/raw$/);
    assert.match(fallbackCalls[1].url, /\/api\/upload$/);
    const parsedFb = JSON.parse(fallbackCalls[1].init.body);
    assert.equal(parsedFb.filename, "legacy.png");
    assert.equal(typeof parsedFb.content_base64, "string");

    // purpose=draw 时附带 ?purpose=draw 且 404 时绝不回退到用户 /api/upload
    const drawCalls = [];
    globalThis.fetch = async (url, init) => {
      drawCalls.push({ url: String(url), init });
      return new Response(JSON.stringify({ success: false, result: "未找到路径" }), {
        status: 404,
        headers: { "Content-Type": "application/json" },
      });
    };
    const drawRes = await uploadRawFile(blob, "draw-canvas.png", { purpose: "draw" });
    assert.equal(drawRes.status, 404);
    assert.equal(drawCalls.length, 1);
    assert.match(drawCalls[0].url, /\/api\/upload\/raw\?purpose=draw$/);
  } finally {
    globalThis.fetch = prevFetch;
    globalThis.window = prevWindow;
  }

  const assetsSrc = readFileSync(path.join(srcRoot, "components/workbench/useWorkbenchAssets.js"), "utf8");
  assert.match(assetsSrc, /else if \(artifacts\.gcode_materializing\)/, "后台物化中分支不得误报摘要不可用");
  const homeSrc = readFileSync(path.join(srcRoot, "pages/HomePage.jsx"), "utf8");
  assert.match(homeSrc, /defer_gcode:\s*true/, "工作台交互光栅预览可显式 opt-in 后台物化");
  assert.match(
    homeSrc,
    /URL\.revokeObjectURL\(url\);\s*\}\s*\};\s*\}, \[uploadedImageThumb\]\)/,
    "HomePage 应统一回收本地 blob: 缩略图，避免切换工具标签时被提前吊销",
  );
  assert.match(
    homeSrc,
    /if \(previewStaleRef\.current \|\| currentWorkflowRef\.current\?\.workflow_id !== expectedWorkflowId\)/,
    "handleConfirmSend 等待后台物化期间必须用 ref 核对防过期覆盖与旧刀路发送",
  );
  const imgToolSrc = readFileSync(path.join(srcRoot, "components/workbench/WorkbenchImageTool.jsx"), "utf8");
  assert.doesNotMatch(imgToolSrc, /revokeObjectURL/, "WorkbenchImageTool 卸载时不得吊销由 HomePage 持有的缩略图 blob URL");
  const gcToolSrc = readFileSync(path.join(srcRoot, "components/workbench/WorkbenchGcodeTool.jsx"), "utf8");
  for (const [name, src] of [["WorkbenchImageTool", imgToolSrc], ["WorkbenchGcodeTool", gcToolSrc]]) {
    // 异步上传返回后仍要校验“拥有者存活 + 序号未被作废”，只是序号与存活标志改由状态拥有者 HomePage 持有
    assert.match(src, /const stillCurrent = beginOwnedUpload\(uploadSeqRef, liveRef\);/, `${name} 须按拥有者序号开始上传`);
    assert.equal((src.match(/if \(!stillCurrent\(\)\) return;/g) || []).length, 2, `${name} 成功与异常分支都须校验序号与存活`);
    assert.match(src, /const uploadSeqRef = ownerUploadSeqRef \|\| localSeqRef;/, `${name} 优先用拥有者传下来的上传序号`);
    assert.match(src, /const liveRef = ownerMountedRef \|\| localMountedRef;/, `${name} 优先用拥有者的存活标志`);
    assert.doesNotMatch(src, /mountedRef\.current \|\| seq/, `${name} 不得再按自身挂载状态丢弃切标签期间完成的上传`);
  }
  const drawSrc = readFileSync(path.join(srcRoot, "pages/DrawPage.jsx"), "utf8");
  assert.match(drawSrc, /uploadRawFile\(srcBlob,\s*filename,\s*\{\s*purpose:\s*"draw"\s*\}\)/, "画板大导图直传须携带 purpose: draw 避免顶替语音最近上传");
});
