import { formatWorkCard } from "../features/home/homeState.js";
import { formatThicknessSummary } from "../features/materials/materialHelpers.js";
import { materialLook } from "../materials/materialLook.js";
import { matchesSearchQuery, normalizeSearchTokens } from "../shared/lib/searchHighlight.js";
import { isExternalTextEntry } from "../ui/useModalFocusTrap.js";

export const MAX_GROUP_RESULTS = 4;
export const EMPTY_GROUP_RESULTS = 3;

const WOOD_RE = /椴|松|杨|桦|胡桃|樱桃|柚|檀|红木|花梨|木|竹|软木|wood|plywood|mdf|bamboo|cork|walnut|cherry|pine|basswood/i;
const LEATHER_RE = /皮|leather|suede/i;
const ACRYLIC_RE = /亚克力|有机玻璃|塑料|acrylic|plexi|pmma/i;
const METAL_RE = /氧化|铝|钢|铁|金属|铜|钛|anodi[sz]ed|alumini?um|steel|metal|brass|titanium/i;
const PAPER_RE = /纸|卡片|卡纸|瓦楞|cardboard|paper|kraft/i;

/** 根据材料名称与真实别名补全常见口语同义词（如“木头”→ 椴木/胡桃木/竹板）。 */
export function materialSearchKeywords(name, materialObj = null) {
  const text = String(name ?? "").trim();
  const parts = [];
  if (Array.isArray(materialObj?.aliases)) {
    for (const alias of materialObj.aliases) {
      if (alias) parts.push(String(alias));
    }
  }
  if (WOOD_RE.test(text)) parts.push("木头 木材 木板 木质 wood");
  if (LEATHER_RE.test(text)) parts.push("皮革 皮质 植鞣皮 leather");
  if (ACRYLIC_RE.test(text)) parts.push("塑料 有机玻璃 亚克力 acrylic plastic");
  if (METAL_RE.test(text)) parts.push("金属 氧化铝 铝板 不锈钢 metal aluminum steel");
  if (PAPER_RE.test(text)) parts.push("纸板 卡纸 牛皮纸 瓦楞纸 paper cardboard");
  return parts.join(" ");
}

function workSearchKeywords(card) {
  const parts = [];
  if (card.material) parts.push(materialSearchKeywords(card.material));
  if (card.isAi) parts.push("小智 ai 语音");
  if (card.status === "completed") parts.push("刻完 完成");
  if (card.status === "cancelled" || card.status === "failed") parts.push("没刻完 未完成 取消");
  if (card.sourceType === "image") parts.push("照片 图片");
  else if (card.sourceType === "text") parts.push("文字 写字");
  else if (card.sourceType === "draw") parts.push("画板 矢量");
  else if (card.sourceType === "gcode") parts.push("g码 gcode 文件");
  return parts.join(" ");
}

/**
 * 构造真实可打开的「页面和设置」搜索项（严格对应 routes.js 与各页面真实入口，绝不含任何让机器动的动作）。
 */
export function buildPageSearchEntries({
  voiceEnabled = false,
  cameraEnabled = false,
  canEdit = true,
  showExport = true,
  remoteMode = false,
} = {}) {
  const entries = [
    {
      id: "connect-laser",
      title: "连接雕刻机",
      subtitle: "换 Wi-Fi 或 USB",
      icon: "wifi",
      action: "connection",
      path: null,
      keywords: "连接 连不上 断开 串口 wifi usb 网络 ip 地址 端口 找不到 机器 雕刻机 断连",
    },
    {
      id: "laser-jog",
      title: "移动激光头",
      subtitle: "只打开面板，机器不会动",
      icon: "move",
      action: "navigate",
      path: "/device/laser/jog",
      keywords: "移头 对准 起点 归零 坐标 激光头 点动 移动 jog",
    },
    {
      id: "settings-ai",
      title: "AI 账号",
      subtitle: "设置 · 服务商与密钥",
      icon: "sparkles",
      action: "navigate",
      path: "/settings/ai",
      keywords: "密钥 key api apikey token 百炼 模型 大模型 服务商 账号 openai deepseek 千问 ai",
    },
    {
      id: "settings-general",
      title: "外观：深色 / 浅色",
      subtitle: "设置 · 常用与通知",
      icon: "moon",
      action: "navigate",
      path: "/settings",
      keywords: "外观 主题 深色 浅色 夜间 黑色 白天 暗黑 通知 关窗口 托盘 常用 设置",
    },
    {
      id: "material-lab",
      title: "材料库与试刻",
      subtitle: "综合测试卡、拍照读卡与参数",
      icon: "layers",
      action: "navigate",
      path: "/material-lab",
      keywords: "材料 试刻 测试卡 综合测试卡 读卡 拍照读卡 参数",
    },
    {
      id: "laser-fix",
      title: "让它刻得更准",
      subtitle: "发毛、黑点、偏小",
      icon: "target",
      action: "navigate",
      path: "/device/laser/fix",
      keywords: "校准 不准 发毛 黑点 偏小 焦距 锯齿 错位 精调 时间不准",
    },
    {
      id: "laser-live",
      title: "机器实时状态",
      subtitle: "坐标、限位、安全开关",
      icon: "activity",
      action: "navigate",
      path: "/device/laser/live",
      keywords: "实时 状态 报警 限位 坐标 回零 软限位 开关 alarm",
    },
    {
      id: "laser-log",
      title: "发送记录和 G 码",
      subtitle: "设备 · 雕刻机",
      icon: "scroll",
      action: "navigate",
      path: "/device/laser/log",
      keywords: "日志 记录 终端 控制台 gcode g码 反馈 历史",
    },
    {
      id: "device-twin",
      title: "立体看看",
      subtitle: "看机器和刀路",
      icon: "box",
      action: "navigate",
      path: "/device/twin",
      keywords: "3d 三维 孪生 预览 刀路 立体 twin",
    },
    {
      id: "draw-board",
      title: "画板",
      subtitle: "自己画，或导入 SVG / DXF",
      icon: "pen",
      action: "navigate",
      path: "/draw",
      keywords: "画图 绘图 涂鸦 矢量 svg dxf 排版 ai画图 画板",
    },
    {
      id: "all-works",
      title: "全部作品",
      subtitle: "查看和搜索已刻作品",
      icon: "layers",
      action: "navigate",
      path: "/?p=works",
      keywords: "历史 作品 记录 刻过 全部",
    },
    {
      id: "settings-phone",
      title: remoteMode ? "连接电脑 MOSS" : "用手机控制",
      subtitle: "设置 · 局域网配对",
      icon: "smartphone",
      action: "navigate",
      path: "/settings/phone",
      keywords: "手机 配对 扫码 局域网 远程 连接电脑 pin 码",
    },
  ];

  if (showExport) {
    entries.push({
      id: "settings-out",
      title: "导出到哪里",
      subtitle: "设置 · 保存位置",
      icon: "folder",
      action: "navigate",
      path: "/settings/out",
      keywords: "导出 保存 文件夹 路径 目录 下载",
    });
  }

  if (canEdit) {
    entries.push({
      id: "settings-update",
      title: "软件更新",
      subtitle: "设置 · 检查新版本",
      icon: "refresh",
      action: "navigate",
      path: "/settings/update",
      keywords: "更新 版本 升级 新版 检查更新",
    });
  }

  entries.push({
    id: "settings-advanced",
    title: "高级设置",
    subtitle: "端口、体检、空跑和测试",
    icon: "wrench",
    action: "navigate",
    path: "/settings/advanced",
    keywords: "高级 端口 体检 通信速度 测速 空跑 过程记录 诊断",
  });

  if (voiceEnabled) {
    entries.push(
      {
        id: "device-voice",
        title: "小智",
        subtitle: "设备 · 语音助手与硬件",
        icon: "audio",
        action: "navigate",
        path: "/device/voice",
        keywords: "小智 语音 助手 声音 音色 对话 唤醒词 硬件",
      },
      {
        id: "device-voice-model",
        title: "小智用什么模型",
        subtitle: "设备 · 小智",
        icon: "cpu",
        action: "navigate",
        path: "/device/voice/model",
        keywords: "语音模型 识别 合成 克隆 asr llm tts 声音 模型 小智",
      },
    );
  }

  if (cameraEnabled) {
    entries.push({
      id: "device-camera",
      title: "摄像头",
      subtitle: "设备 · 实时画面与拍照",
      icon: "camera",
      action: "navigate",
      path: "/device/camera",
      keywords: "摄像头 相机 画面 拍照 监控 usb mjpeg 垫图",
    });
  }

  return entries;
}

function scoreItem(item, fullQuery, tokens) {
  const title = String(item.title || "").toLowerCase();
  const sub = String(item.subtitle || "").toLowerCase();
  const kw = String(item.keywords || "").toLowerCase();
  let score = 0;
  if (title === fullQuery) score += 120;
  else if (title.startsWith(fullQuery)) score += 80;
  else if (title.includes(fullQuery)) score += 50;
  if (tokens.every((t) => title.includes(t))) score += 40;
  if (sub.includes(fullQuery)) score += 20;
  else if (tokens.every((t) => sub.includes(t))) score += 12;
  if (kw.includes(fullQuery)) score += 10;
  return score;
}

function rankGroup(items, query, cap) {
  const trimmed = String(query ?? "").trim().toLowerCase();
  const tokens = normalizeSearchTokens(trimmed);
  if (tokens.length === 0) {
    return items.slice(0, cap);
  }
  const scored = [];
  for (let i = 0; i < items.length; i += 1) {
    const item = items[i];
    if (!matchesSearchQuery([item.title, item.subtitle, item.keywords], trimmed)) continue;
    scored.push({ item, score: scoreItem(item, trimmed, tokens), order: i });
  }
  scored.sort((a, b) => (b.score !== a.score ? b.score - a.score : a.order - b.order));
  return scored.slice(0, cap).map((s) => s.item);
}

/**
 * 构建全局搜索三组结果（作品 / 材料 / 页面和设置），每组严格限最多 4 条（空词默认每组 3 条）。
 */
export function buildGlobalSearchResults({
  query = "",
  works = [],
  materials = {},
  pageEntries = [],
  nowMs = Date.now(),
} = {}) {
  const hasQuery = Boolean(String(query ?? "").trim());
  const cap = hasQuery ? MAX_GROUP_RESULTS : EMPTY_GROUP_RESULTS;

  const workItems = (Array.isArray(works) ? works : []).map((raw) => {
    const card = raw?.workflow ? raw : formatWorkCard(raw, nowMs);
    const statusText = card.badge || (card.status === "completed" ? "刻完的" : "");
    return {
      key: `work:${card.id}`,
      group: "works",
      title: card.name,
      subtitle: [card.material, statusText].filter(Boolean).join(" · "),
      goLabel: "打开作品",
      keywords: workSearchKeywords(card),
      card,
    };
  });

  const materialItems = Object.entries(materials && typeof materials === "object" ? materials : {}).map(
    ([name, matObj]) => {
      const look = materialLook(name);
      return {
        key: `mat:${name}`,
        group: "materials",
        name,
        title: name,
        subtitle: formatThicknessSummary(matObj),
        swatch: look.swatch,
        goLabel: "看材料",
        keywords: materialSearchKeywords(name, matObj),
      };
    },
  );

  const pageItems = (Array.isArray(pageEntries) ? pageEntries : []).map((entry) => ({
    key: `page:${entry.id}`,
    group: "pages",
    id: entry.id,
    title: entry.title,
    subtitle: entry.subtitle,
    icon: entry.icon,
    action: entry.action,
    path: entry.path,
    goLabel: "打开",
    keywords: entry.keywords || "",
  }));

  const specs = [
    { id: "works", label: "作品", items: rankGroup(workItems, query, cap) },
    { id: "materials", label: "材料", items: rankGroup(materialItems, query, cap) },
    { id: "pages", label: "页面和设置", items: rankGroup(pageItems, query, cap) },
  ];

  const groups = [];
  const flatItems = [];
  for (const spec of specs) {
    if (spec.items.length === 0) continue;
    const indexed = spec.items.map((item) => {
      const flatIndex = flatItems.length;
      const wrapped = { ...item, flatIndex };
      flatItems.push(wrapped);
      return wrapped;
    });
    groups.push({ id: spec.id, label: spec.label, items: indexed });
  }

  return { groups, flatItems };
}

/** 检测 Ctrl+K / ⌘+K 快捷键。 */
export function isGlobalSearchShortcut(event) {
  if (!event || event.altKey || event.shiftKey) return false;
  if (!(event.ctrlKey || event.metaKey)) return false;
  return String(event.key || "").toLowerCase() === "k";
}

/** 快捷键打开守门：在输入框、输入法组词中、或已有其他弹窗/审批窗时绝不盖住它们。 */
export function canOpenGlobalSearchShortcut({
  activeElement = null,
  isComposing = false,
  keyCode = 0,
  hasBlockingOverlay = false,
} = {}) {
  if (isComposing || keyCode === 229) return false;
  if (hasBlockingOverlay) return false;
  if (isExternalTextEntry(activeElement)) return false;
  return true;
}
