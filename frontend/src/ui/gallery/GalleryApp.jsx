import React, { useRef, useState } from "react";
import {
  Box,
  Camera,
  Cpu,
  Flame,
  Image as ImageIcon,
  Layers,
  PenTool,
  Play,
  Settings,
  Sliders,
  Sparkles,
  Trash2,
  Type,
  Volume2,
  Wifi,
} from "lucide-react";
import { inFlightContexts } from "../../app/inFlightTargets.js";
import { announceEstopPressed, beginEstopRun, requestEmergencyStop } from "../../estopBus.js";
import { showConfirm } from "../../appDialog.js";
import { MakeDemoHost } from "../../features/make/MakeDemoHost.jsx";
import { TwinSheet } from "../../features/twin/TwinSheet.jsx";
import { TWIN_GALLERY_PRESETS } from "../../features/twin/twinDemoSources.js";
import {
  FineCalibrationPage,
  MaterialDetailPage,
  MaterialsPage,
  TestBurnSheet,
  useCurrentMachine,
  useMaterialLibrary,
  useTestBurn,
} from "../../features/materials/index.js";
import {
  Button,
  CardBlock,
  Check,
  Chip,
  Disclosure,
  Dot,
  Empty,
  EstopButton,
  Field,
  Group,
  IconButton,
  LinkButton,
  LogBox,
  Picker,
  Pill,
  PreviewBox,
  ProgressBar,
  Range,
  Row,
  Segmented,
  Sheet,
  Spinner,
  Stepper,
  Steps,
  Swatch,
  Switch,
  Tile,
  ToastStack,
  Warn,
  useTheme,
} from "../index.js";

const MATERIAL_OPTIONS = [
  { value: "wood-3", label: "椴木", subtitle: "3 mm · 推荐 42% / 1800", color: "#E9D2A8" },
  { value: "wood-5", label: "椴木", subtitle: "5 mm · 推荐 60% / 1500", color: "#D2B17A" },
  { value: "acrylic-3", label: "亚克力", subtitle: "3 mm · 推荐 60% / 1200", color: "#D5E6EF" },
  { value: "leather-15", label: "皮革", subtitle: "1.5 mm · 推荐 35% / 2000", color: "#B98354" },
  { value: "alu", label: "阳极氧化铝", subtitle: "表面打标 · 80% / 900", color: "#383C43" },
];

const DEMO_CONNECTED_STATUS = Object.freeze({
  connected: true,
  targetKey: "network:192.0.2.10:23",
  machine: Object.freeze({ id: "m-demo", display_name: "工坊 10W" }),
});
const DEMO_DISCONNECTED_STATUS = Object.freeze({ connected: false, targetKey: "" });
const DEMO_DRY_RUN_STATUS = Object.freeze({ active: true, enabled: true });

function readGalleryInitialView() {
  if (typeof window === "undefined") {
    return { view: "controls", mat: "椴木", connected: false, dryRun: false, testOpen: false };
  }
  const params = new URLSearchParams(window.location.search);
  const rawView = params.get("view") || "controls";
  const view = ["materials", "material-detail", "fine-cal"].includes(rawView) ? rawView : "controls";
  return {
    view,
    mat: params.get("mat") || "椴木",
    connected: params.get("connected") === "1",
    dryRun: params.get("dryRun") === "1",
    testOpen: params.get("testOpen") === "1",
  };
}

/** 材料 / 试刻 / 精细校准样张工作区：把 useTestBurn 挂在外壳层，弹层关掉再打开能接上正在刻的那块。 */
function MaterialsGalleryWorkspace({
  view,
  setView,
  selectedMat,
  setSelectedMat,
  testSheetState,
  setTestSheetState,
  connectionStatus,
  dryRunStatus,
  onOutcome,
}) {
  const machine = useCurrentMachine(connectionStatus);
  const library = useMaterialLibrary({
    onExternalUpdate: () => {
      void machine.refreshMachines();
    },
  });
  const shellTestBurn = useTestBurn({
    machine,
    connectionStatus,
    dryRunStatus,
    materials: library.materials,
    material: testSheetState.material || selectedMat || "椴木",
    thickness: testSheetState.thickness || "3",
    readOnly: library.readOnly,
    defaultTestType: "card",
    restoreActive: true,
    onReloadLibrary: library.reload,
  });

  const openTestBurn = ({ material = "椴木", thickness = "3", purpose = "raster" } = {}) => {
    setTestSheetState({ open: true, material, thickness: String(thickness || "3"), purpose });
  };

  return (
    <>
      {view === "materials" ? (
        <MaterialsPage
          connectionStatus={connectionStatus}
          library={library}
          machine={machine}
          onSelectMaterial={(name) => {
            setSelectedMat(name);
            setView("material-detail");
          }}
          onStartTestBurn={openTestBurn}
        />
      ) : null}

      {view === "material-detail" ? (
        <MaterialDetailPage
          name={selectedMat}
          connectionStatus={connectionStatus}
          library={library}
          machine={machine}
          onBack={() => setView("materials")}
          onStartTestBurn={openTestBurn}
          onUseMaterial={({ material, thickness }) => {
            onOutcome?.(`已选用 ${material} ${thickness} mm 前往刻东西`);
          }}
        />
      ) : null}

      {view === "fine-cal" ? (
        <FineCalibrationPage
          connectionStatus={connectionStatus}
          dryRunStatus={dryRunStatus}
          initialMaterial={selectedMat}
          library={library}
          machine={machine}
          testBurn={shellTestBurn}
          onBack={() => setView("materials")}
          onStartTestBurn={openTestBurn}
          onOpenJog={() => onOutcome?.("打开移动激光头弹层")}
          onOpenConnection={() => onOutcome?.("打开连接雕刻机弹层")}
        />
      ) : null}

      <TestBurnSheet
        open={testSheetState.open}
        onClose={(reason) => {
          setTestSheetState((prev) => ({ ...prev, open: false }));
          onOutcome?.(`试刻弹层关闭：${reason}`);
        }}
        material={testSheetState.material}
        thickness={testSheetState.thickness}
        purpose={testSheetState.purpose}
        connectionStatus={connectionStatus}
        dryRunStatus={dryRunStatus}
        library={library}
        machine={machine}
        testBurn={shellTestBurn}
        onOpenJog={() => onOutcome?.("打开移动激光头弹层")}
        onOpenConnection={() => onOutcome?.("打开连接雕刻机弹层")}
        onUseMaterial={({ material, thickness }) => {
          onOutcome?.(`已选用 ${material} ${thickness} mm 前往刻东西`);
        }}
      />
    </>
  );
}

export function GalleryApp() {
  const initCfg = readGalleryInitialView();
  const { pref, theme, setPref } = useTheme();
  const [estopCount, setEstopCount] = useState(0);
  const [lastOutcome, setLastOutcome] = useState("尚未操作");
  const [galleryView, setGalleryView] = useState(initCfg.view);
  const [galleryMatName, setGalleryMatName] = useState(initCfg.mat);
  const [galleryTestSheet, setGalleryTestSheet] = useState({
    open: initCfg.testOpen,
    material: initCfg.mat,
    thickness: "3",
    purpose: "raster",
  });
  const [galleryConnected, setGalleryConnected] = useState(initCfg.connected);
  const [galleryDryRun, setGalleryDryRun] = useState(initCfg.dryRun);

  const galleryConnectionStatus = galleryConnected ? DEMO_CONNECTED_STATUS : DEMO_DISCONNECTED_STATUS;
  const galleryDryRunStatus = galleryDryRun ? DEMO_DRY_RUN_STATUS : null;

  // 基础控件交互状态
  const [swAuto, setSwAuto] = useState(true);
  const [swOff, setSwOff] = useState(false);
  const [segStyle, setSegStyle] = useState("outline");
  const [segRoute, setSegRoute] = useState("vector");
  const [fontSizeMm, setFontSizeMm] = useState(12);
  const [powerPct, setPowerPct] = useState(42);
  const [textVal, setTextVal] = useState("MOSS");
  const [hostVal, setHostVal] = useState("192.168.1.50");
  const [portVal, setPortVal] = useState("23");
  const [secretVal, setSecretVal] = useState("demo-api-key");
  const [searchVal, setSearchVal] = useState("椴木");
  const [noteVal, setNoteVal] = useState("激光头先移到木牌中心，再确认开刻。");
  const [chkA, setChkA] = useState(true);
  const [chkB, setChkB] = useState(false);
  const [iconActive, setIconActive] = useState(true);
  const [chipActive, setChipActive] = useState(true);

  // 弹层演示状态
  const [sheetOpen, setSheetOpen] = useState(false);
  const [sheetCanClose, setSheetCanClose] = useState(true);
  const [sheetAbandonEstop, setSheetAbandonEstop] = useState(false);
  const [sheetDraft, setSheetDraft] = useState("张三的名牌");
  const [nestedPickOpen, setNestedPickOpen] = useState(false);
  const nestedPickRef = useRef(null);

  // 创作弹层演示状态（接假后端夹具，不碰真实设备）
  const [makeActivated, setMakeActivated] = useState(false);
  const [makeOpen, setMakeOpen] = useState(false);
  const [makeTool, setMakeTool] = useState("text");
  const [makeConnected, setMakeConnected] = useState(true);
  const [makePreviewFail, setMakePreviewFail] = useState(false);
  const [makeSlowPreview, setMakeSlowPreview] = useState(false);
  const [makeRepeatSha, setMakeRepeatSha] = useState(false);

  const openMakeDemo = (toolName) => {
    setMakeActivated(true);
    setMakeTool(toolName);
    setMakeOpen(true);
  };

  // 立体看看弹层演示状态（点击打开后才按需下载三维代码）
  const [twinOpen, setTwinOpen] = useState(false);
  const [twinPresetKey, setTwinPresetKey] = useState("moss");
  const [twinInitialView, setTwinInitialView] = useState("machine");
  const activeTwinPreset = TWIN_GALLERY_PRESETS[twinPresetKey] || TWIN_GALLERY_PRESETS.moss;

  const [pickOpen, setPickOpen] = useState(false);
  const [bottomPickOpen, setBottomPickOpen] = useState(false);
  const [selectedMat, setSelectedMat] = useState("wood-3");
  const pickTriggerRef = useRef(null);
  const bottomPickTriggerRef = useRef(null);

  const [toasts, setToasts] = useState([]);
  const toastSeq = useRef(0);

  const selectedMatObj = MATERIAL_OPTIONS.find((m) => m.value === selectedMat) || MATERIAL_OPTIONS[0];
  const pickerItems = MATERIAL_OPTIONS.map((m) => ({
    value: m.value,
    label: m.label,
    subtitle: m.subtitle,
    swatch: <Swatch color={m.color} />,
  }));

  const handleEstop = () => {
    announceEstopPressed();
    if (galleryView !== "controls" || galleryTestSheet.open) {
      requestEmergencyStop();
    }
    setEstopCount((n) => n + 1);
    if (inFlightContexts().length > 0) {
      beginEstopRun();
      requestEmergencyStop();
      setLastOutcome("已向在途雕刻目标发出急停 0x18");
    } else {
      setLastOutcome("已触发急停广播");
    }
  };

  const openConfirmDemo = async () => {
    const ok = await showConfirm("激光马上会亮，请先看一眼。", {
      title: "开始雕刻？",
      tone: "warning",
      items: [
        ["材料", `${selectedMatObj.label} ${selectedMatObj.subtitle.split(" · ")[0]}`],
        ["大小", "40 × 15 mm"],
        ["预计时间", "约 5 分 18 秒"],
        { label: "功率和速度", value: `${powerPct}% · 1800`, mono: true },
        ["激光头位置", "木牌中心"],
      ],
      warning: "请确认已戴好护目镜，材料放稳，手和易燃物远离台面。",
      requireCheck: "这份刚刻过。我已经换了料，或挪了位置",
      confirmText: "确认开刻",
      cancelText: "取消",
    });
    setLastOutcome(ok ? "确认框：已确认开刻" : "确认框：已取消");
  };

  const pushToast = (tone, title, detail, extra = {}) => {
    const key = String(++toastSeq.current);
    setToasts((prev) => [...prev.slice(-3), { key, tone, title, detail, ...extra }]);
  };

  const dismissToast = (key) => {
    setToasts((prev) => prev.filter((item) => item.key !== key));
  };

  return (
    <div className="m-ui m-gal-app" data-testid="ui-gallery" data-theme-resolved={theme}>
      <header className="m-top m-gal-top" data-estop-anchor="true">
        <div className="m-gal-top-left">
          <span className="m-gal-brand">MOSS 控件样张</span>
          {galleryView !== "controls" ? (
            <LinkButton onClick={() => setGalleryView("controls")} data-testid="gallery-back-controls">
              回控件样张
            </LinkButton>
          ) : null}
          <Pill tone="ok" dot data-testid="gallery-status-pill">
            {galleryView === "controls" || galleryConnected ? "已连接" : "未连接"} · {theme === "dark" ? "深色" : "浅色"}
          </Pill>
        </div>
        <div className="m-gal-top-right">
          <Segmented
            size="sm"
            label="外观主题"
            value={pref}
            onChange={setPref}
            options={[
              { value: "auto", label: "自动" },
              { value: "light", label: "浅色" },
              { value: "dark", label: "深色" },
            ]}
          />
          <EstopButton id="nav-estop" onClick={handleEstop} />
        </div>
      </header>

      {galleryView !== "controls" || galleryTestSheet.open ? (
        <main className="m-gal-scroll">
          <MaterialsGalleryWorkspace
            view={galleryView}
            setView={setGalleryView}
            selectedMat={galleryMatName}
            setSelectedMat={setGalleryMatName}
            testSheetState={galleryTestSheet}
            setTestSheetState={setGalleryTestSheet}
            connectionStatus={galleryConnectionStatus}
            dryRunStatus={galleryDryRunStatus}
            onOutcome={setLastOutcome}
          />
        </main>
      ) : (
      <main className="m-gal-scroll">
        <div className="m-gal-inner">
          <h1 className="m-gal-h1">新样式地基</h1>
          <p className="m-gal-sub" data-testid="gallery-outcome">
            急停按下次数：<span className="m-num" data-testid="gallery-estop-count">{estopCount}</span> · 最近动作：{lastOutcome}
          </p>

          {/* 0. 材料、试刻与精细校准新页面入口 */}
          <Group label="材料、试刻与让它刻得更准（独立页面与弹层）" note="进入后通过前端接口读取材料库，联调与截图时由假后端或本机开发代理提供数据。">
            <CardBlock>
              <div className="m-gal-wrap">
                <Button
                  variant="pri"
                  data-testid="open-materials-page-btn"
                  onClick={() => setGalleryView("materials")}
                >
                  材料列表
                </Button>
                <Button
                  variant="sec"
                  data-testid="open-material-detail-btn"
                  onClick={() => {
                    setGalleryMatName("椴木");
                    setGalleryView("material-detail");
                  }}
                >
                  材料详情（椴木）
                </Button>
                <Button
                  variant="sec"
                  data-testid="open-test-burn-sheet-btn"
                  onClick={() => {
                    setGalleryView("material-detail");
                    setGalleryTestSheet({ open: true, material: "椴木", thickness: "3", purpose: "raster" });
                  }}
                >
                  试刻弹层（四步）
                </Button>
                <Button
                  variant="sec"
                  data-testid="open-fine-cal-page-btn"
                  onClick={() => setGalleryView("fine-cal")}
                >
                  让它刻得更准
                </Button>
              </div>
            </CardBlock>
            <Row
              title="模拟已连接已登记雕刻机"
              subtitle="开启后材料详情与改参数会展示机器实测来源与「存给谁用」必选框"
              trailing={
                <Switch
                  label="模拟已连接机器"
                  checked={galleryConnected}
                  onChange={setGalleryConnected}
                />
              }
            />
            <Row
              title="模拟空跑模式开启"
              subtitle="开启后试刻确认框会显示空跑状态（激光不出光）"
              trailing={
                <Switch
                  label="模拟空跑模式"
                  checked={galleryDryRun}
                  onChange={setGalleryDryRun}
                />
              }
            />
          </Group>

          {/* 1. 弹层交互演示 */}
          <Group label="弹层与浮层（面板、确认框、挑选浮层、提示条）" note="任何弹层打开时，右上角急停必须中心和四角都能直接点到，焦点可循环并在关闭后归还。">
            <CardBlock>
              <div className="m-gal-wrap">
                <Button variant="pri" data-testid="open-sheet-btn" onClick={() => setSheetOpen(true)}>
                  打开面板
                </Button>
                <Button
                  variant="sec"
                  icon={<Box aria-hidden="true" />}
                  data-testid="open-twin-sheet-btn"
                  onClick={() => setTwinOpen(true)}
                >
                  立体看看
                </Button>
                <Button variant="sec" data-testid="open-dialog-btn" onClick={openConfirmDemo}>
                  打开确认框
                </Button>
                <Button
                  ref={pickTriggerRef}
                  variant="sec"
                  data-testid="open-picker-btn"
                  onClick={() => setPickOpen(true)}
                >
                  挑选材料（{selectedMatObj.label}）
                </Button>
                <Button
                  variant="sec"
                  data-testid="push-toast-btn"
                  onClick={() =>
                    pushToast("ok", "刻好了", "等冷却一会儿再取下来", {
                      actionLabel: "去看看",
                      durationMs: 6000,
                    })
                  }
                >
                  弹出成功提示
                </Button>
                <Button
                  variant="ghost"
                  onClick={() => pushToast("bad", "连接已断开", "请检查串口或 Wi-Fi 是否在线")}
                >
                  弹出错误提示
                </Button>
              </div>
            </CardBlock>
            <Row
              title="面板忙时不可关"
              subtitle="开启后按 Esc 和点遮罩都不能关闭面板"
              trailing={<Switch label="面板忙时不可关" checked={!sheetCanClose} onChange={(v) => setSheetCanClose(!v)} />}
            />
            <Row
              title="按急停收起面板"
              subtitle="开启后触发急停广播会自动收起面板（等待确认型弹层）"
              trailing={
                <Switch
                  label="按急停收起面板"
                  checked={sheetAbandonEstop}
                  onChange={setSheetAbandonEstop}
                  data-testid="toggle-abandon-estop"
                />
              }
            />
            <Row
              title="立体看看演示数据"
              subtitle="未打开弹层前不下载三维代码；按急停不关弹层但会停播"
              trailing={
                <Segmented
                  size="sm"
                  label="立体看看演示数据"
                  value={twinPresetKey}
                  onChange={setTwinPresetKey}
                  data-testid="gallery-twin-preset"
                  options={Object.entries(TWIN_GALLERY_PRESETS).map(([key, item]) => ({
                    value: key,
                    label: item.label,
                  }))}
                />
              }
            />
            <Row
              title="立体看看初始视角"
              trailing={
                <Segmented
                  size="sm"
                  label="立体看看初始视角"
                  value={twinInitialView}
                  onChange={setTwinInitialView}
                  data-testid="gallery-twin-view"
                  options={[
                    { value: "machine", label: "看机器" },
                    { value: "art", label: "看图案" },
                  ]}
                />
              }
            />
          </Group>

          {/* 1b. 创作弹层演示（写几个字 / 刻张照片 / 打开文件，接假后端夹具） */}
          <Group
            label="创作弹层（写几个字 / 刻张照片 / 打开文件 · 假后端夹具）"
            note="内置隔离假后端，不连真实设备；开刻后弹层收起，外壳层仍保留在途急停目标。"
          >
            <CardBlock>
              <div className="m-gal-wrap">
                <Button
                  variant="pri"
                  icon={<Type aria-hidden="true" />}
                  data-testid="open-make-text-btn"
                  onClick={() => openMakeDemo("text")}
                >
                  写几个字
                </Button>
                <Button
                  variant="sec"
                  icon={<ImageIcon aria-hidden="true" />}
                  data-testid="open-make-photo-btn"
                  onClick={() => openMakeDemo("image")}
                >
                  刻张照片
                </Button>
                <Button
                  variant="sec"
                  icon={<Layers aria-hidden="true" />}
                  data-testid="open-make-file-btn"
                  onClick={() => openMakeDemo("file")}
                >
                  打开文件
                </Button>
              </div>
            </CardBlock>
            <Row
              title="假后端已连接雕刻机"
              subtitle="关掉后可体验未连机器也能看效果、主按钮提示先连机器"
              trailing={
                <Switch
                  label="假后端已连接雕刻机"
                  checked={makeConnected}
                  onChange={setMakeConnected}
                  data-testid="toggle-make-connected"
                />
              }
            />
            <Row
              title="模拟预览更新失败"
              trailing={
                <Switch
                  label="模拟预览更新失败"
                  checked={makePreviewFail}
                  onChange={setMakePreviewFail}
                  data-testid="toggle-make-fail"
                />
              }
            />
            <Row
              title="模拟慢速预览（2.5 秒）"
              trailing={
                <Switch
                  label="模拟慢速预览"
                  checked={makeSlowPreview}
                  onChange={setMakeSlowPreview}
                  data-testid="toggle-make-slow"
                />
              }
            />
            <Row
              title="模拟重复刻同一份"
              subtitle="开刻确认框强制勾选“我已经换了料，或挪了位置”"
              trailing={
                <Switch
                  label="模拟重复刻同一份"
                  checked={makeRepeatSha}
                  onChange={setMakeRepeatSha}
                  data-testid="toggle-make-repeat"
                />
              }
            />
          </Group>

          {/* 2. 按钮 */}
          <Group label="按钮与图标按钮">
            <CardBlock className="m-gal-col">
              <div className="m-gal-wrap">
                <Button variant="pri" icon={<Play />}>开始雕刻</Button>
                <Button variant="sec">走边框</Button>
                <Button variant="danger" icon={<Trash2 />}>删除材料</Button>
                <Button variant="ghost">稍后再说</Button>
              </div>
              <div className="m-gal-wrap">
                <Button variant="pri" size="sm">小主按钮</Button>
                <Button variant="sec" size="sm">小次按钮</Button>
                <Button variant="pri" size="big">大号主按钮</Button>
                <Button variant="pri" busy>发送中</Button>
                <Button variant="sec" disabled>禁用状态</Button>
              </div>
              <div className="m-gal-wrap">
                <IconButton shape="round" label="设置"><Settings /></IconButton>
                <IconButton shape="square" active={iconActive} label="AI 画图" onClick={() => setIconActive((v) => !v)}>
                  <Sparkles />
                </IconButton>
                <IconButton shape="square" disabled label="不可用"><Flame /></IconButton>
                <LinkButton back onClick={() => setLastOutcome("点击返回")}>返回首页</LinkButton>
                <LinkButton onClick={() => setLastOutcome("点击链接")}>查看全部</LinkButton>
              </div>
            </CardBlock>
          </Group>

          {/* 3. 分组列表行 + 图标方块 + 材质色块 */}
          <Group label="列表行、七色图标方块与材质色块" note="外层是按钮时里面不放第二个按钮；分隔线左缩进随前置元素自动对齐。">
            <Row
              tile={<Tile tone="blue" icon={<Type />} />}
              title="写几个字"
              subtitle="木牌、铭牌、小标签"
              value="12 mm"
              chevron
              onClick={() => setLastOutcome("点击写几个字")}
            />
            <Row
              tile={<Tile tone="orange" icon={<ImageIcon />} />}
              title="刻张照片"
              subtitle="自动转点阵，省去手动调阈值"
              chevron
              onClick={() => setLastOutcome("点击刻张照片")}
            />
            <Row
              tile={<Tile tone="indigo" icon={<PenTool />} />}
              title="自由画板"
              subtitle="手绘、形状、导入 SVG"
              selected
            />
            <Row
              swatch={<Swatch color={selectedMatObj.color} />}
              title="材料"
              subtitle="按材料自动带入功率与速度"
              value={`${selectedMatObj.label} ${selectedMatObj.subtitle.split(" · ")[0]}`}
              chevron
              onClick={() => setPickOpen(true)}
            />
            <Row
              tile={<Tile tone="green" icon={<Wifi />} />}
              title="按材料自动调参数"
              subtitle="换材料时自动匹配推荐功率"
              trailing={<Switch label="按材料自动调参数" checked={swAuto} onChange={setSwAuto} />}
            />
            <Row
              tile={<Tile tone="teal" icon={<Sliders />} />}
              title="字号"
              trailing={
                <Stepper
                  label="字号"
                  value={fontSizeMm}
                  onChange={setFontSizeMm}
                  min={4}
                  max={30}
                  step={1}
                  unit="mm"
                  data-testid="gallery-stepper"
                />
              }
            />
            <Row
              tile={<Tile tone="gray" icon={<Camera />} />}
              title="高级校准（已禁用）"
              disabled
              disabledReason="需要先连接雕刻机并完成握手"
              chevron
              onClick={() => {}}
            />
            <Row
              tile={<Tile tone="red" icon={<Trash2 />} />}
              title="清空草稿"
              danger
              onClick={() => setLastOutcome("点击清空草稿")}
            />
          </Group>

          {/* 4. 开关、分段、步进、滑杆、勾选 */}
          <Group label="调节与选择控件">
            <CardBlock className="m-gal-col">
              <Segmented
                label="文字刻法"
                value={segStyle}
                onChange={setSegStyle}
                data-testid="gallery-segmented"
                options={[
                  { value: "outline", label: "只刻边线" },
                  { value: "fill", label: "涂满实心" },
                  { value: "locked", label: "切割（禁用）", disabled: true },
                  { value: "both", label: "先雕后切" },
                ]}
              />
              <div className="m-gal-wrap">
                <Segmented
                  size="sm"
                  label="线条画法"
                  value={segRoute}
                  onChange={setSegRoute}
                  options={[
                    { value: "vector", label: "矢量" },
                    { value: "raster", label: "转图片" },
                  ]}
                />
                <Switch label="关闭态开关" checked={swOff} onChange={setSwOff} />
                <Switch label="忙碌态开关" checked busy />
                <Switch label="禁用态开关" checked={false} disabled />
              </div>
              <div className="m-gal-wrap">
                <Stepper label="到下限" value={4} min={4} max={30} unit="mm" />
                <Stepper label="到上限" value={30} min={4} max={30} unit="mm" />
              </div>
              <Range
                label="功率"
                value={powerPct}
                onChange={setPowerPct}
                min={1}
                max={100}
                valueText={`${powerPct}%`}
              />
              <Range label="禁用滑杆" value={60} onChange={() => {}} min={0} max={100} valueText="60%" disabled />
              <div className="m-gal-col">
                <Check checked={chkA} onChange={setChkA} label="已确认护目镜就位" description="开机出光前必须现场复核" />
                <Check checked={chkB} onChange={setChkB} label="我已经换了料，或挪了位置" error={!chkB} />
                <Check checked={false} disabled label="只读客户端不可勾选" />
              </div>
            </CardBlock>
          </Group>

          {/* 5. 表单输入框全态 */}
          <Group label="表单输入框（单行、数字、密码、搜索、多行、大字、错误/只读/忙碌）">
            <CardBlock className="m-gal-col">
              <Field
                type="display"
                value={textVal}
                onChange={setTextVal}
                placeholder="输入想刻的字..."
                aria-label="要刻的文字"
              />
              <Field
                type="search"
                value={searchVal}
                onChange={setSearchVal}
                placeholder="搜索材料或作品"
                aria-label="搜索"
              />
              <div className="m-gal-grid2">
                <Field
                  label="设备地址"
                  value={hostVal}
                  onChange={setHostVal}
                  placeholder="192.168.x.x"
                  hint="同一局域网下的 FluidNC 地址"
                />
                <Field
                  label="端口"
                  type="number"
                  value={portVal}
                  onChange={setPortVal}
                  unit="TCP"
                />
              </div>
              <div className="m-gal-grid2">
                <Field
                  label="AI 接口密钥"
                  type="password"
                  value={secretVal}
                  onChange={setSecretVal}
                  placeholder="填写密钥"
                />
                <Field
                  label="错误状态示例"
                  value="99999"
                  onChange={() => {}}
                  error="端口号需在 1 到 65535 之间"
                />
              </div>
              <div className="m-gal-grid2">
                <Field label="只读地址" value="http://127.0.0.1:9666" readOnly />
                <Field label="忙碌检测中" value="正在验证密钥" busy />
              </div>
              <Field label="备注（多行）" type="textarea" rows={2} value={noteVal} onChange={setNoteVal} />
            </CardBlock>
          </Group>

          {/* 6. 状态、徽章、进度、提醒、折叠、预览、空态 */}
          <Group label="状态胶囊、标签、图标方块、进度条与提示条">
            <CardBlock className="m-gal-col">
              <div className="m-gal-wrap">
                <Dot tone="neutral" />
                <Dot tone="ok" />
                <Dot tone="warn" />
                <Dot tone="bad" />
                <Pill tone="neutral" dot>未连接</Pill>
                <Pill tone="ok" dot>已连接</Pill>
                <Pill tone="warn" dot>空跑中</Pill>
                <Pill tone="bad" dot>报警</Pill>
              </div>
              <div className="m-gal-wrap">
                <Chip swatch={<Swatch size="sm" color="#E9D2A8" />} onClick={() => setPickOpen(true)}>
                  椴木 3 mm
                </Chip>
                <Chip icon={<Layers />} active={chipActive} onClick={() => setChipActive((v) => !v)}>
                  先雕后切
                </Chip>
                <Chip tone="ok">已就绪</Chip>
                <Chip tone="warn">需复核</Chip>
                <Chip tone="bad">超行程</Chip>
              </div>
              <div className="m-gal-wrap">
                <Tile tone="blue" size="lg" icon={<Type />} />
                <Tile tone="orange" size="lg" icon={<ImageIcon />} />
                <Tile tone="indigo" size="lg" icon={<PenTool />} />
                <Tile tone="green" size="lg" icon={<Wifi />} />
                <Tile tone="teal" size="lg" icon={<Cpu />} />
                <Tile tone="red" size="lg" icon={<Flame />} />
                <Tile tone="gray" size="lg" icon={<Volume2 />} />
                <Swatch size="sm" color="#E9D2A8" />
                <Swatch size="md" color="#D5E6EF" />
                <Swatch size="lg" color="#B98354" />
              </div>
              <div className="m-gal-col">
                <ProgressBar value={64} label="确定进度" />
                <ProgressBar indeterminate label="不确定进度" />
                <ProgressBar value={43} status="paused" label="暂停进度" />
                <ProgressBar value={28} status="error" label="失败进度" />
              </div>
              <Warn tone="warn">激光马上会亮，请戴好护目镜并确认材料放稳。</Warn>
              <Warn tone="error" title="雕刻机报警了">检测到限位触发，请先检查台面再解锁。</Warn>
              <Warn tone="info">空跑模式不会出光，只会沿刀路走一遍。</Warn>
              <Steps total={4} current={1} />
            </CardBlock>
            <Disclosure title="更多高级参数（折叠区）" summary="默认收起">
              <div className="m-gal-col">
                <LogBox>{"G21\nG90\nM4 S0\nG0 X0 Y0\nG1 X40 Y0 S420 F1800"}</LogBox>
                <Spinner inline size="sm" label="正在检查连接状态..." />
              </div>
            </Disclosure>
          </Group>

          {/* 7. 预览框四态与底部的挑选浮层锚点（测近底自动上翻） */}
          <Group label="预览框四态与底部锚点">
            <CardBlock className="m-gal-grid2">
              <PreviewBox status="ready">
                <div className="m-gal-pv-sample">
                  <b>{textVal || "MOSS"}</b>
                  <span className="m-num">{selectedMatObj.label} · 40 × 15 mm</span>
                </div>
              </PreviewBox>
              <PreviewBox status="loading" loadingLabel="正在生成刀路预览" />
              <PreviewBox
                status="empty"
                emptyIcon={<PenTool />}
                emptyTitle="还没有图案"
                emptyDetail="输入文字或导入一张图片"
              />
              <PreviewBox
                status="error"
                errorText="生成失败"
                actions={<Button variant="sec" size="sm">重试</Button>}
              />
            </CardBlock>
            <CardBlock>
              <Empty
                icon={<Sparkles />}
                title="空态组件"
                detail="还没有最近记录，先试着刻一个名牌吧"
                actions={<Button variant="pri" size="sm" onClick={() => setSheetOpen(true)}>立即开始</Button>}
              />
            </CardBlock>
            <Row
              ref={bottomPickTriggerRef}
              title="底部挑选锚点（近底自动上翻）"
              value={selectedMatObj.label}
              chevron
              data-testid="open-bottom-picker-btn"
              onClick={() => setBottomPickOpen(true)}
            />
          </Group>
        </div>
      </main>
      )}

      {/* 演示面板 Sheet */}
      <Sheet
        open={sheetOpen}
        onClose={(reason) => {
          setSheetOpen(false);
          setLastOutcome(`面板关闭：${reason}`);
        }}
        title="写几个字"
        size="lg"
        canClose={sheetCanClose}
        abandonOnEstop={sheetAbandonEstop}
        data-testid="gallery-sheet"
        footer={
          <>
            <Button variant="sec" disabled={!sheetCanClose} onClick={() => setSheetOpen(false)}>
              取消
            </Button>
            <Button variant="pri" onClick={openConfirmDemo}>
              开始雕刻
            </Button>
          </>
        }
      >
        <div className="m-gal-sheet-grid">
          <PreviewBox status="ready" variant="big">
            <div className="m-gal-pv-sample">
              <b>{sheetDraft || "MOSS"}</b>
              <span>{selectedMatObj.label} · {fontSizeMm} mm</span>
            </div>
          </PreviewBox>
          <div>
            <Group label="文字内容">
              <CardBlock>
                <Field
                  type="text"
                  label="作品名称"
                  value={sheetDraft}
                  onChange={setSheetDraft}
                  data-testid="sheet-input"
                />
              </CardBlock>
              <Row
                ref={nestedPickRef}
                swatch={<Swatch color={selectedMatObj.color} />}
                title="材料"
                value={selectedMatObj.label}
                chevron
                data-testid="sheet-open-picker-btn"
                onClick={() => setNestedPickOpen(true)}
              />
              <Row
                title="字号"
                trailing={
                  <Stepper
                    label="面板字号"
                    value={fontSizeMm}
                    onChange={setFontSizeMm}
                    min={4}
                    max={30}
                    unit="mm"
                    data-testid="sheet-stepper"
                  />
                }
              />
            </Group>
          </div>
        </div>
      </Sheet>

      {/* 面板内嵌套挑选浮层 */}
      <Picker
        open={nestedPickOpen}
        onClose={() => setNestedPickOpen(false)}
        anchorRef={nestedPickRef}
        title="选择材料"
        options={pickerItems}
        value={selectedMat}
        onSelect={setSelectedMat}
        data-testid="nested-picker"
      />

      {/* 页面级挑选浮层 */}
      <Picker
        open={pickOpen}
        onClose={() => setPickOpen(false)}
        anchorRef={pickTriggerRef}
        title="选择材料"
        options={pickerItems}
        value={selectedMat}
        onSelect={(val) => {
          setSelectedMat(val);
          setLastOutcome(`已选材料：${val}`);
        }}
        data-testid="gallery-picker"
      />

      {/* 底部锚点挑选浮层 */}
      <Picker
        open={bottomPickOpen}
        onClose={() => setBottomPickOpen(false)}
        anchorRef={bottomPickTriggerRef}
        title="底部材料选择"
        options={pickerItems}
        value={selectedMat}
        onSelect={setSelectedMat}
        data-testid="bottom-picker"
      />

      {makeActivated ? (
        <MakeDemoHost
          open={makeOpen}
          tool={makeTool}
          onClose={(reason) => {
            setMakeOpen(false);
            setLastOutcome(`创作弹层关闭：${reason}`);
          }}
          connected={makeConnected}
          previewDelayMs={makeSlowPreview ? 2500 : 60}
          previewFail={makePreviewFail}
          forceRepeatSha={makeRepeatSha}
          onOutcome={setLastOutcome}
        />
      ) : null}

      <TwinSheet
        open={twinOpen}
        onClose={(reason) => {
          setTwinOpen(false);
          setLastOutcome(`立体看看关闭：${reason}`);
        }}
        source={activeTwinPreset.source}
        initialView={twinInitialView}
      />

      <ToastStack
        items={toasts}
        onAction={(item) => {
          setLastOutcome(`点击提示操作：${item.actionLabel}`);
          dismissToast(item.key);
        }}
        onDismiss={dismissToast}
      />
    </div>
  );
}
