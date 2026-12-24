// 原地模型与密钥配置器（Neon 曜石质感）：
// 为语音中心、创作画板与偏好设置提供统一的原地选厂商、一行换密钥、能力真筛选、原地改能力与槽位专属配置能力。
import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { OPEN_MENU_ATTR } from "../useMenuEscape.js";
import {
  AlertTriangle,
  ArrowLeft,
  Check,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  ChevronUp,
  Cloud,
  Cpu,
  Globe,
  Info,
  KeyRound,
  Layers,
  MessageSquare,
  Mic,
  Plug,
  Plus,
  RefreshCw,
  RotateCcw,
  Search,
  ShieldAlert,
  SlidersHorizontal,
  Sparkles,
  Volume2,
  Wifi,
  Wrench,
  X,
  Zap,
} from "lucide-react";
import { showConfirm } from "../../appDialog.js";
import {
  AI_CAPABILITY_KEYS,
  AI_CAPABILITY_LABELS,
  AI_PROVIDER_PROTOCOLS,
  AI_SLOT_DEFS,
  LOCAL_GATEWAY_PRESETS,
  aiProtocolInfo,
  aiProviderErrorMessage,
  allowedImageDialectsForProtocol,
  allowedProtocolsForSlot,
  buildSlotBindingPlan,
  compactModelCapTags,
  createAiProvider,
  dashscopeTokenPlanKeyError,
  detectKeyVendorMismatch,
  effectiveModelCapabilities,
  filterLatestPerFamily,
  formatContextWindow,
  groupModelsByMaker,
  inferModelMaker,
  isDashscopeTokenPlanKey,
  isDedicatedAudioProtocolModel,
  isFallbackCloudEgress,
  isJevModelId,
  isProviderAllowedForSlot,
  isReasoningModelSelected,
  isRegistryConflict,
  localGatewayPresetInfo,
  modelFullCapSummary,
  modelShortDisplayName,
  partitionSlotModels,
  protocolIsKeyless,
  protocolSupportsHttpTest,
  protocolUsesStaticModelPresets,
  providerModelRefreshSummary,
  providerUsedSlots,
  refreshAiProviderModels,
  resolveProviderVendorId,
  selectProviderById,
  setAiSlotBinding,
  slotAllowsFallback,
  slotDisplayName,
  slotModelMatch,
  slotRequiredCapability,
  slotSupportsModelProbe,
  testAiProvider,
  testAiSlotModel,
  updateAiProvider,
  upsertAiProviderModel,
  validateCustomHttpsProviderUrl,
} from "../../aiProviders.js";
import {
  FALLBACK_AI_CATALOG,
  analyzePastedProviderUrl,
  pickVendorDefaultBaseUrl,
  suggestVendorsByKeyPrefix,
  vendorsForSlot,
} from "../../aiCatalog.js";
import {
  openKeyManagerDrawer,
  refreshAiRegistry,
  useAiRegistry,
} from "../../aiRegistryStore.js";
import {
  isDashscopeMultimodalTtsModel,
  isTypeSafeHttpsUrl,
} from "../../voiceState.js";
import { ElevenLabsVoiceField } from "./ElevenLabsVoiceField.jsx";
import { ModelMakerGroups } from "./ModelMakerGroups.jsx";

const VENDOR_VISUAL_META = Object.freeze({
  dashscope: { hue: 24, Icon: Cloud },
  openrouter: { hue: 252, Icon: Globe },
  openai: { hue: 162, Icon: Sparkles },
  gemini: { hue: 224, Icon: Sparkles },
  deepseek: { hue: 218, Icon: Zap },
  moonshot: { hue: 204, Icon: MessageSquare },
  zhipu: { hue: 214, Icon: Layers },
  minimax: { hue: 282, Icon: Sparkles },
  volcengine: { hue: 196, Icon: Cloud },
  xai: { hue: 240, Icon: Zap },
  groq: { hue: 18, Icon: Zap },
  siliconflow: { hue: 272, Icon: Layers },
  typesafe: { hue: 260, Icon: ShieldAlert },
  doubao: { hue: 186, Icon: Mic },
  edge_tts: { hue: 200, Icon: Volume2 },
  deepgram: { hue: 158, Icon: Mic },
  fish_audio: { hue: 212, Icon: Volume2 },
  elevenlabs: { hue: 232, Icon: Volume2 },
  assemblyai: { hue: 142, Icon: Mic },
  gpt_sovits: { hue: 168, Icon: Volume2 },
  ollama: { hue: 152, Icon: Cpu },
  magpie: { hue: 46, Icon: Plug },
  one_api: { hue: 190, Icon: Layers },
  custom_loopback: { hue: 248, Icon: Cpu },
  custom_openai_compat: { hue: 250, Icon: Plug },
});

const VENDOR_SEARCH_ALIASES = Object.freeze({
  dashscope: "aliyun bailian qwen tongyi 阿里云 百炼 通义 千问",
  openrouter: "or router 海外 聚合",
  openai: "gpt chatgpt whisper",
  gemini: "google 谷歌",
  deepseek: "ds 深度求索",
  moonshot: "kimi 月之暗面",
  zhipu: "glm bigmodel 智谱",
  minimax: "海螺",
  volcengine: "ark doubao 火山 方舟 字节",
  xai: "grok",
  groq: "lpu",
  siliconflow: "硅基流动",
  typesafe: "jev 决策 官方直连",
  doubao: "volc openspeech 火山 豆包 语音",
  edge_tts: "microsoft 微软 免费 朗读",
  deepgram: "asr tts nova aura 海外 识别 英文 朗读",
  fish_audio: "fishaudio tts 海外 朗读 合成",
  elevenlabs: "eleven labs 11labs tts 海外 朗读 合成",
  assemblyai: "assembly ai asr stt 海外 识别",
  gpt_sovits: "indextts 克隆 自建",
  ollama: "local 本机 本地",
  magpie: "local 本机 聚合 网关",
  one_api: "new api local 本机 网关",
  custom_loopback: "lmstudio vllm local 本机 回环 网关",
  custom_openai_compat: "custom relay proxy 自定义 中转 兼容",
});

function capabilityActionLabel(cap) {
  switch (cap) {
    case "chat":
      return "对话";
    case "tool_use":
      return "工具调用";
    case "vision":
      return "识图";
    case "image_gen":
      return "生图";
    case "image_edit":
      return "改图";
    case "reasoning":
      return "深度思考";
    case "tts":
      return "语音合成";
    case "asr":
      return "语音识别";
    case "jev":
      return "决策筛选";
    default:
      return AI_CAPABILITY_LABELS[cap] || cap;
  }
}

function slotCapListLabel(slotId, requiredCapLabel) {
  if (slotId === "voice_jev") return "能做前置筛选的模型";
  if (slotId === "laser_feedback") return "能做决策筛选的模型";
  return `能做${requiredCapLabel}的模型`;
}

function slotServiceNoun(slotId) {
  switch (slotId) {
    case "voice_asr":
      return "语音识别";
    case "voice_tts":
      return "语音合成";
    case "voice_llm":
      return "语音对话";
    case "voice_vision":
      return "语音识图";
    case "voice_jev":
      return "语音前置筛选";
    case "laser_feedback":
      return "激光反馈分析";
    case "draw_image":
      return "画板生图";
    case "draw_text":
      return "画板文本";
    default:
      return slotDisplayName(slotId);
  }
}

const EMPTY_DRAFT = Object.freeze({
  dirty: false,
  providerId: "",
  providerName: "",
  modelId: "",
  label: "",
});

function hasActiveBindingWarning(snap, targetSlotId, targetForEdit) {
  const b = snap?.slots?.[targetSlotId];
  if (!b || b.mode !== "registry_ref" || !b.provider_id) return false;
  const prov = selectProviderById(snap?.providers, b.provider_id);
  if (!prov || !prov.enabled) return true;
  const needsKey = prov.key_requirement === "required"
    && !prov.has_key
    && !protocolIsKeyless(prov.protocol);
  if (needsKey) return true;
  const targetModelId = targetForEdit ? (b.extras?.edit_model_id || "") : (b.model_id || "");
  if (!targetModelId) return false;
  const full = partitionSlotModels(targetSlotId, prov, { forEdit: targetForEdit });
  const modelObj = [...full.matched, ...full.unknown, ...full.hidden].find((m) => m.id === targetModelId);
  if (!modelObj) return true;
  return slotModelMatch(targetSlotId, modelObj, { forEdit: targetForEdit }) !== "match";
}

function isElementVisible(el) {
  if (!el || !el.isConnected) return false;
  if (el.closest?.('[hidden], [aria-hidden="true"], [inert]')) return false;
  if (typeof window !== "undefined" && typeof window.getComputedStyle === "function") {
    let cur = el;
    while (cur && cur.nodeType === 1) {
      const style = window.getComputedStyle(cur);
      if (style.display === "none" || style.visibility === "hidden") return false;
      cur = cur.parentElement;
    }
  }
  if (typeof el.getClientRects === "function" && el.getClientRects().length === 0) {
    return false;
  }
  return true;
}

function effectiveSurfaceZIndex(node) {
  if (typeof window === "undefined" || typeof window.getComputedStyle !== "function") return 0;
  let cur = node;
  while (cur && cur.nodeType === 1) {
    const z = Number.parseInt(window.getComputedStyle(cur).zIndex, 10);
    if (Number.isFinite(z)) return z;
    cur = cur.parentElement;
  }
  return 0;
}

function isOnTopmostSurface(rootEl) {
  if (!rootEl || typeof document === "undefined") return false;
  if (document.querySelector('[data-testid="app-dialog"], [data-testid="key-manager-drawer-root"]')) {
    return false;
  }
  // 页面内浮层菜单开着时 Esc 先归菜单，不清底下的待确认草稿
  const openMenus = Array.from(document.querySelectorAll(`[${OPEN_MENU_ATTR}]`));
  if (openMenus.some((node) => isElementVisible(node) && !node.contains(rootEl))) return false;
  const surfaces = Array.from(
    document.querySelectorAll('.mat-modal-backdrop, .modal-backdrop, .send-overlay.show, [role="dialog"]'),
  ).filter((node) => isElementVisible(node));
  if (surfaces.length === 0) return true;
  let topSurface = null;
  let topZ = -Infinity;
  for (const node of surfaces) {
    const z = effectiveSurfaceZIndex(node);
    if (topSurface === null || z > topZ || (z === topZ && !node.contains(topSurface))) {
      topZ = z;
      topSurface = node;
    }
  }
  return !topSurface || topSurface.contains(rootEl);
}

export function VendorMark({ vendorId, size = "sm" }) {
  const meta = VENDOR_VISUAL_META[vendorId] || VENDOR_VISUAL_META.custom_openai_compat;
  const Icon = meta.Icon;
  const iconSize = size === "lg" ? 17 : 14;
  return (
    <span
      className={`ai-inline-vmark${size === "lg" ? " is-lg" : ""}`}
      style={{ "--vmark-h": String(meta.hue) }}
      aria-hidden="true"
    >
      <Icon size={iconSize} strokeWidth={1.9} />
    </span>
  );
}

/** 计算某个 `(providerId, model)` 改能力后会让哪些正在使用它的槽位出现能力不符（仅提醒，绝不自动解绑）。 */
export function findBrokenSlotsForModel(snapshot, providerId, model) {
  if (!snapshot?.slots || !providerId || !model?.id) return [];
  const broken = [];
  for (const def of AI_SLOT_DEFS) {
    const binding = snapshot.slots[def.id];
    if (!binding || binding.mode !== "registry_ref") continue;
    if (binding.provider_id === providerId && binding.model_id === model.id) {
      if (slotModelMatch(def.id, model, { forEdit: false }) !== "match") {
        broken.push(def.label);
      }
    }
    if (
      def.id === "draw_image"
      && binding.provider_id === providerId
      && binding.extras?.edit_model_id === model.id
      && slotModelMatch("draw_image", model, { forEdit: true }) !== "match"
    ) {
      broken.push("画板改图");
    }
    if (
      binding.fallback?.provider_id === providerId
      && binding.fallback?.model_id === model.id
      && slotModelMatch(def.id, model, { forEdit: false }) !== "match"
    ) {
      broken.push(`${def.label}（备用）`);
    }
  }
  return [...new Set(broken)];
}

function validateRawApiKey(rawKey, { vendorId, catalog, affectedSlots = [], optional = false }) {
  const trimmed = String(rawKey || "").trim();
  if (!trimmed) {
    return optional
      ? { ok: true, empty: true, level: "", message: "" }
      : { ok: false, empty: true, level: "", message: "" };
  }
  if (/[\s\u0000-\u001f\u007f]/.test(trimmed)) {
    return {
      ok: false,
      empty: false,
      level: "warn",
      message: "密钥中包含空格、换行或控制字符，请检查是否多复制了内容。",
    };
  }
  const vendorMismatch = detectKeyVendorMismatch(trimmed, vendorId, catalog);
  if (vendorMismatch) {
    return {
      ok: false,
      empty: false,
      level: "warn",
      message: `这是 ${vendorMismatch.suggestedVendorName} 的密钥前缀，与当前所选厂商不匹配，已拦截。`,
    };
  }
  const tokenPlanErr = dashscopeTokenPlanKeyError(trimmed, affectedSlots);
  if (tokenPlanErr) {
    return {
      ok: false,
      empty: false,
      level: "warn",
      message: tokenPlanErr,
    };
  }
  if (trimmed.length > 8192) {
    return { ok: false, empty: false, level: "warn", message: "密钥长度超出上限，请核对后重试。" };
  }
  return { ok: true, empty: false, level: "ok", message: "格式校验通过，保存后才会加密写入本机。" };
}

function resolveKeyInputPlaceholder(vendor, protoInfo, regionId = "") {
  if (protoInfo?.id === "doubao_ws" || vendor?.id === "doubao") {
    return "粘贴 API Key 或旧版 APPID:Token";
  }
  if (protoInfo?.id === "edge_tts" || vendor?.id === "edge_tts") {
    return "免密钥，无需填写";
  }
  if (protoInfo?.id === "gpt_sovits" || vendor?.id === "gpt_sovits") {
    return "免密可留空；服务端开启鉴权时再填 Token";
  }
  if (vendor?.id === "dashscope" && regionId === "token_plan") {
    return "粘贴百炼套餐密钥（sk-sp-...）";
  }
  if (Array.isArray(vendor?.key_prefix_hints) && vendor.key_prefix_hints.length > 0) {
    const primary = vendor.key_prefix_hints.find((h) => h && h !== "sk-sp-") || vendor.key_prefix_hints[0];
    if (primary) return `粘贴密钥（通常以 ${primary} 开头）`;
  }
  if (vendor?.is_local) return "本机免密可留空；如需令牌再填";
  return protoInfo?.keyPlaceholder ? `粘贴密钥（${protoInfo.keyPlaceholder}）` : "粘贴 API Key";
}

function findCatalogVendor(catalog, vendorId) {
  if (!vendorId || !Array.isArray(catalog?.vendors)) return null;
  return catalog.vendors.find((v) => v && v.id === vendorId) || null;
}

/** 原地一行密钥条（供 InlineSlotConfigurator 与 KeyManagerDrawer 共用，绝不跳抽屉）。 */
export function InlineKeyReplaceRow({
  provider,
  usedSlots = [],
  currentSlotId = "",
  catalog,
  disabled = false,
  busy = false,
  flashDone = false,
  onReplaceKey,
  onEnableProvider,
  onClearKey,
}) {
  const [editing, setEditing] = useState(false);
  const [nextKey, setNextKey] = useState("");
  const inputRef = useRef(null);

  useEffect(() => {
    setEditing(false);
    setNextKey("");
  }, [provider?.id]);

  useEffect(() => {
    if (editing) {
      inputRef.current?.focus();
    }
  }, [editing]);

  if (!provider) return null;

  const protoInfo = aiProtocolInfo(provider.protocol);
  const vendorId = resolveProviderVendorId(provider, catalog);
  const isKeyless = protocolIsKeyless(provider.protocol);
  const isOptionalNoKey = !provider.has_key && provider.key_requirement === "optional";
  const otherSlots = usedSlots.filter((u) => u.slotId !== currentSlotId);
  const allAffectedSlotIds = [
    ...(currentSlotId ? [currentSlotId] : []),
    ...usedSlots.map((u) => u.slotId),
  ];

  if (!provider.enabled) {
    return (
      <div className="ai-inline-keybar is-warn" data-keybar-provider={provider.id}>
        <div className="ai-inline-keybar-row">
          <AlertTriangle size={14} className="ai-inline-ico-warn" aria-hidden="true" />
          <span className="ai-inline-keybar-grow">{provider.name} 已停用</span>
          {!disabled ? (
            <button
              type="button"
              className="btn btn-primary btn-sm"
              disabled={busy}
              onClick={() => onEnableProvider?.(provider)}
            >
              重新启用
            </button>
          ) : null}
        </div>
      </div>
    );
  }

  if (isKeyless) {
    return (
      <div className="ai-inline-keybar is-quiet" data-keybar-provider={provider.id}>
        <div className="ai-inline-keybar-row">
          <Wifi size={14} className="ai-inline-ico-ok" aria-hidden="true" />
          <span className="ai-inline-keybar-grow">微软 Edge 在线朗读免密钥，无需填写。</span>
        </div>
      </div>
    );
  }

  const keyValidation = validateRawApiKey(nextKey, {
    vendorId,
    catalog,
    affectedSlots: allAffectedSlotIds,
    optional: false,
  });

  const submitReplace = async () => {
    if (disabled || busy || !keyValidation.ok || keyValidation.empty) return;
    const raw = nextKey.trim();
    const ok = await onReplaceKey?.(provider, raw);
    if (ok) {
      setNextKey("");
      setEditing(false);
    }
  };

  const cancelReplace = () => {
    setNextKey("");
    setEditing(false);
  };

  if (editing && !disabled) {
    const shareText = usedSlots.length > 0
      ? `替换后「${[...new Set(usedSlots.map((u) => u.label))].join(" / ")}」会一起生效`
      : "";
    return (
      <div className="ai-inline-keybar is-open" data-keybar-provider={provider.id}>
        <div className="ai-inline-keybar-row">
          <input
            ref={inputRef}
            type="password"
            className="text-input ai-inline-key-input"
            autoComplete="new-password"
            spellCheck={false}
            aria-label={`${provider.name} 的新密钥`}
            placeholder="粘贴新密钥，回车保存…"
            value={nextKey}
            disabled={busy}
            onChange={(e) => setNextKey(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                void submitReplace();
              } else if (e.key === "Escape") {
                e.preventDefault();
                cancelReplace();
              }
            }}
          />
          <button
            type="button"
            className="btn btn-primary btn-sm"
            disabled={busy || !keyValidation.ok || keyValidation.empty}
            onClick={() => void submitReplace()}
          >
            {busy ? <span className="ai-inline-spin" aria-hidden="true" /> : null}
            保存新密钥
          </button>
          <button
            type="button"
            className="btn btn-ghost btn-sm"
            disabled={busy}
            onClick={cancelReplace}
          >
            取消
          </button>
        </div>
        <div
          className={`ai-inline-key-hint${keyValidation.level === "warn" ? " is-warn" : keyValidation.level === "ok" ? " is-ok" : ""}`}
          role="status"
        >
          {keyValidation.level === "warn" ? <AlertTriangle size={13} aria-hidden="true" /> : null}
          <span>
            {keyValidation.message
              || (provider.has_key
                ? `当前密钥：${provider.key_hint || "已存密钥"}`
                : "输入后回车保存，仅加密存在本机。")}
            {shareText && keyValidation.level !== "warn" ? ` · ${shareText}` : ""}
          </span>
        </div>
      </div>
    );
  }

  const maskLabel = provider.has_key
    ? (provider.key_hint || "已存密钥")
    : (isOptionalNoKey ? "免密钥运行" : "未填密钥");

  const shareDisplay = flashDone
    ? "已替换，马上生效"
    : !currentSlotId
      ? (provider.base_url || "")
      : otherSlots.length > 0
        ? `和「${[...new Set(otherSlots.map((u) => u.label))].join(" / ")}」共用`
        : usedSlots.length > 0
          ? "仅这里在用"
          : (isOptionalNoKey ? (provider.base_url || "本机免密") : "暂未绑定功能");

  return (
    <div
      className={`ai-inline-keybar${flashDone ? " is-done" : ""}${!provider.has_key && !isOptionalNoKey ? " is-warn" : ""}`}
      data-keybar-provider={provider.id}
    >
      <div className="ai-inline-keybar-row">
        <button
          type="button"
          className="ai-inline-keymask"
          disabled={disabled || busy}
          title={disabled ? undefined : "点一下原地替换密钥"}
          onClick={() => {
            if (!disabled) setEditing(true);
          }}
        >
          <KeyRound size={14} className={provider.has_key ? "ai-inline-ico-ok" : "ai-inline-ico-muted"} aria-hidden="true" />
          <span className="mono">{maskLabel}</span>
        </button>
        <span className={`ai-inline-keybar-share${flashDone ? " is-ok" : ""}`} title={shareDisplay}>
          {shareDisplay}
        </span>
        {!disabled && protoInfo?.allowsOptionalKey && provider.has_key && onClearKey ? (
          <button
            type="button"
            className="ai-inline-link-subtle"
            disabled={busy}
            onClick={() => void onClearKey(provider)}
          >
            清空密钥
          </button>
        ) : null}
        {!disabled ? (
          <button
            type="button"
            className="btn btn-ghost btn-sm"
            disabled={busy}
            onClick={() => setEditing(true)}
          >
            {provider.has_key ? "替换密钥" : (isOptionalNoKey ? "补充密钥" : "填写密钥")}
          </button>
        ) : null}
      </div>
    </div>
  );
}

/** 8 项模型能力芯片原地编辑器（点击即调用 upsertAiProviderModel 并全站同步）。 */
export function ModelCapabilityEditor({
  model,
  requiredCap = "",
  affectedBrokenSlots = [],
  disabled = false,
  busy = false,
  onToggleCap,
  onResetOverrides,
}) {
  const effCaps = new Set(effectiveModelCapabilities(model));
  const hasOverride = Array.isArray(model?.capability_overrides);
  return (
    <div className="ai-inline-cap-editor">
      <div className="ai-inline-cap-grid" role="group" aria-label={`调整 ${model.id} 的能力标签`}>
        {AI_CAPABILITY_KEYS.map((cap) => {
          const active = effCaps.has(cap);
          const isNeeded = Boolean(requiredCap && cap === requiredCap);
          return (
            <button
              key={cap}
              type="button"
              className={`ai-inline-cap-toggle${active ? " is-on" : ""}${isNeeded ? " is-needed" : ""}`}
              aria-pressed={active}
              disabled={disabled || busy}
              onClick={() => onToggleCap?.(cap)}
            >
              <span className="ai-inline-cap-box" aria-hidden="true">
                <Check size={10} strokeWidth={3.2} />
              </span>
              <span>{AI_CAPABILITY_LABELS[cap]}</span>
            </button>
          );
        })}
        {hasOverride && !disabled ? (
          <button
            type="button"
            className="ai-inline-link-subtle"
            disabled={busy}
            onClick={() => onResetOverrides?.()}
          >
            <RotateCcw size={12} aria-hidden="true" />
            恢复自动识别
          </button>
        ) : null}
      </div>
      {affectedBrokenSlots.length > 0 ? (
        <p className="ai-inline-note is-warn" role="status">
          「{affectedBrokenSlots.join(" / ")}」正在使用该模型，但已缺少所需能力；已保留绑定，建议改选其他模型。
        </p>
      ) : (
        <p className="ai-inline-note">勾选后立即同步到全部页面。</p>
      )}
    </div>
  );
}

function buildCapabilityBadges(model, requiredCap) {
  const eff = effectiveModelCapabilities(model);
  if (eff.length === 0) {
    if (isJevModelId(model.id)) {
      return [{ key: "jev", label: "Jev 决策", hit: requiredCap === "jev" }];
    }
    return [{ key: "unlabeled", label: "未标注", hit: false }];
  }
  const sorted = [...eff].sort((a, b) => Number(b === requiredCap) - Number(a === requiredCap));
  return sorted.slice(0, 4).map((c) => ({
    key: c,
    label: AI_CAPABILITY_LABELS[c] || c,
    hit: c === requiredCap,
  }));
}

/** 选厂商分组搜索 + 首次接入一行表单（供 InlineSlotConfigurator 与 KeyManagerDrawer 共享）。 */
export function VendorConnectFlow({
  slotId = "",
  catalog,
  snapshot,
  providers = [],
  filterLocalGatewayOnly,
  disabled = false,
  busy = false,
  onSelectExisting,
  onCreatedProvider,
  onCancel,
  onOpenKeyManager,
  showFooterLink = false,
}) {
  const [query, setQuery] = useState("");
  const [selectedVendorId, setSelectedVendorId] = useState("");
  const [draftName, setDraftName] = useState("");
  const [draftNameAuto, setDraftNameAuto] = useState(true);
  const [draftRegionId, setDraftRegionId] = useState("");
  const [draftBaseUrl, setDraftBaseUrl] = useState("");
  const [draftKey, setDraftKey] = useState("");
  const [draftGatewayPreset, setDraftGatewayPreset] = useState("ollama");
  const [submitting, setSubmitting] = useState(false);
  const [submitError, setSubmitError] = useState("");
  const searchInputRef = useRef(null);
  const keyInputRef = useRef(null);

  const effectiveCatalog = catalog || FALLBACK_AI_CATALOG;
  const revision = Number.isSafeInteger(snapshot?.registry_revision) ? snapshot.registry_revision : 0;
  const isChatSlot = !slotId || slotId === "voice_llm" || slotId === "draw_text";

  useEffect(() => {
    if (!selectedVendorId) {
      searchInputRef.current?.focus();
    } else {
      keyInputRef.current?.focus();
    }
  }, [selectedVendorId]);

  const slotAllowedProtocols = useMemo(
    () => (slotId ? new Set(allowedProtocolsForSlot(slotId, effectiveCatalog)) : null),
    [slotId, effectiveCatalog],
  );

  const allCatalogManagedVendors = useMemo(() => {
    const raw = Array.isArray(effectiveCatalog.vendors) ? effectiveCatalog.vendors : [];
    return raw.filter((v) => v && v.legacy_protocol != null);
  }, [effectiveCatalog]);

  const slotEligibleVendors = useMemo(() => {
    const base = slotId
      ? vendorsForSlot(effectiveCatalog, slotId).filter((v) => v && v.legacy_protocol != null)
      : allCatalogManagedVendors;
    if (filterLocalGatewayOnly === true) {
      return base.filter((v) => v.legacy_protocol === "local_gateway");
    }
    if (filterLocalGatewayOnly === false) {
      return base.filter((v) => v.legacy_protocol !== "local_gateway");
    }
    return base;
  }, [slotId, effectiveCatalog, allCatalogManagedVendors, filterLocalGatewayOnly]);

  const excludedCloudVendors = useMemo(() => {
    if (!slotId || filterLocalGatewayOnly === true) return [];
    const allowedIds = new Set(slotEligibleVendors.map((v) => v.id));
    return allCatalogManagedVendors.filter(
      (v) => !allowedIds.has(v.id) && !v.is_local && v.id !== "custom_openai_compat",
    );
  }, [slotId, filterLocalGatewayOnly, slotEligibleVendors, allCatalogManagedVendors]);

  const trimmedQuery = query.trim();
  const keyGuessVendors = useMemo(() => {
    if (!trimmedQuery) return [];
    return suggestVendorsByKeyPrefix(effectiveCatalog, trimmedQuery).filter((v) => v?.legacy_protocol != null);
  }, [effectiveCatalog, trimmedQuery]);
  const urlAnalysis = useMemo(() => {
    if (!trimmedQuery || !/^(https?|wss?):\/\//i.test(trimmedQuery)) return null;
    return analyzePastedProviderUrl(effectiveCatalog, trimmedQuery);
  }, [effectiveCatalog, trimmedQuery]);

  const isKeyPasteQuery = keyGuessVendors.length === 1;
  const keyPasteVendor = isKeyPasteQuery ? keyGuessVendors[0] : null;
  const keyPasteUnsupportedForSlot = Boolean(
    keyPasteVendor && slotId && !slotEligibleVendors.some((v) => v.id === keyPasteVendor.id),
  );
  const keyPasteTokenPlanErr = slotId ? dashscopeTokenPlanKeyError(trimmedQuery, slotId) : "";

  const matchesSearch = useCallback((vendor, extraText = "") => {
    if (!trimmedQuery) return true;
    if (urlAnalysis?.ok && urlAnalysis.vendor_id) {
      return vendor.id === urlAnalysis.vendor_id;
    }
    if (isKeyPasteQuery && keyPasteVendor) {
      return vendor.id === keyPasteVendor.id;
    }
    const q = trimmedQuery.toLowerCase();
    const alias = VENDOR_SEARCH_ALIASES[vendor.id] || "";
    const hay = `${vendor.id} ${vendor.name} ${alias} ${extraText}`.toLowerCase();
    return hay.includes(q);
  }, [trimmedQuery, urlAnalysis, isKeyPasteQuery, keyPasteVendor]);

  // 1) 已填过密钥可直接复用的已存服务商（仅在槽位内展示）
  const existingReadyProviders = useMemo(() => {
    if (!slotId) return [];
    return providers.filter((p) => {
      if (!p || !isProviderAllowedForSlot(slotId, p, effectiveCatalog)) return false;
      if (filterLocalGatewayOnly === true && p.protocol !== "local_gateway") return false;
      if (filterLocalGatewayOnly === false && p.protocol === "local_gateway") return false;
      if (!p.has_key && p.key_requirement !== "optional") return false;
      const vid = resolveProviderVendorId(p, effectiveCatalog);
      const vObj = findCatalogVendor(effectiveCatalog, vid) || { id: vid, name: p.name };
      return matchesSearch(vObj, p.name);
    });
  }, [slotId, providers, effectiveCatalog, filterLocalGatewayOnly, matchesSearch]);

  const existingVendorIds = useMemo(
    () => new Set(existingReadyProviders.map((p) => resolveProviderVendorId(p, effectiveCatalog))),
    [existingReadyProviders, effectiveCatalog],
  );

  // 2) 本机或免密钥厂商
  const localOrKeylessVendors = useMemo(
    () => slotEligibleVendors.filter(
      (v) => (v.is_local || v.key_shape === "none")
        && v.id !== "custom_openai_compat"
        && matchesSearch(v),
    ),
    [slotEligibleVendors, matchesSearch],
  );

  // 3) 其他支持本功能的云端厂商
  const otherCloudVendors = useMemo(
    () => slotEligibleVendors.filter(
      (v) => !v.is_local
        && v.key_shape !== "none"
        && v.id !== "custom_openai_compat"
        && (!slotId || !existingVendorIds.has(v.id) || isKeyPasteQuery)
        && matchesSearch(v),
    ),
    [slotEligibleVendors, slotId, existingVendorIds, isKeyPasteQuery, matchesSearch],
  );

  // 4) 自定义 HTTPS 兼容地址（仅当槽位允许 openai_compat 且非纯本机模式时显示）
  const allowCustomHttps = Boolean(
    filterLocalGatewayOnly !== true
      && (!slotAllowedProtocols || slotAllowedProtocols.has("openai_compat")),
  );

  const openVendorForm = (vendorId, { prefillKey = "", prefillUrl = "", prefillRegion = "" } = {}) => {
    const v = findCatalogVendor(effectiveCatalog, vendorId);
    const regions = Array.isArray(v?.regions) ? v.regions : [];
    const usableRegions = isChatSlot ? regions : regions.filter((r) => r.id !== "token_plan");
    const preferredRegion = prefillRegion
      || (vendorId === "dashscope" && isChatSlot && isDashscopeTokenPlanKey(prefillKey) ? "token_plan" : "")
      || usableRegions[0]?.id
      || regions[0]?.id
      || "";
    const defaultUrl = prefillUrl || (v ? pickVendorDefaultBaseUrl(v, preferredRegion) : "");
    setSelectedVendorId(vendorId);
    setDraftName(vendorId === "custom_openai_compat" ? "" : (v?.name || ""));
    setDraftNameAuto(true);
    setDraftRegionId(preferredRegion);
    setDraftBaseUrl(defaultUrl);
    setDraftKey(prefillKey);
    setDraftGatewayPreset(v?.gateway_preset || "custom_loopback");
    setSubmitError("");
  };

  const handleQuickVendorClick = async (vendor) => {
    if (disabled || busy || submitting) return;
    // 免密钥 Edge 朗读：若已存在则直接选中，否则一步创建并载入预设（0 外发）
    if (vendor.id === "edge_tts" && !slotId) {
      openVendorForm(vendor.id);
      return;
    }
    if (vendor.id === "edge_tts" && slotId) {
      const existing = providers.find((p) => p.protocol === "edge_tts");
      if (existing) {
        onSelectExisting?.(existing);
        return;
      }
      setSubmitting(true);
      setSubmitError("");
      try {
        const res = await createAiProvider({
          name: vendor.name || "微软 Edge 在线朗读",
          protocol: "edge_tts",
          vendor_id: "edge_tts",
          region_id: "default",
          gateway_preset: null,
          enabled: true,
          base_url: pickVendorDefaultBaseUrl(vendor, "default") || aiProtocolInfo("edge_tts").defaultBaseUrl,
          key_requirement: "optional",
          api_key: null,
          expected_registry_revision: revision,
        });
        if (!res.ok || !res.data?.success) {
          if (isRegistryConflict(res)) {
            await refreshAiRegistry({ silent: true });
            setSubmitError("配置已在其他位置更新，已自动刷新最新状态，请再点一次保存。");
            return;
          }
          setSubmitError(aiProviderErrorMessage(res));
          return;
        }
        const created = res.data?.result?.data || null;
        if (created?.id) {
          const refRes = await refreshAiProviderModels(created.id);
          await onCreatedProvider?.(created, res, refRes, "已接入微软 Edge 在线朗读（免密钥，读取内置预设）");
        }
      } finally {
        setSubmitting(false);
      }
      return;
    }

    const carriedKey = isKeyPasteQuery && keyPasteVendor?.id === vendor.id ? trimmedQuery : "";
    const carriedUrl = urlAnalysis?.ok && urlAnalysis.vendor_id === vendor.id ? urlAnalysis.base_url : "";
    const carriedRegion = urlAnalysis?.ok && urlAnalysis.vendor_id === vendor.id ? (urlAnalysis.region_id || "") : "";
    openVendorForm(vendor.id, {
      prefillKey: carriedKey,
      prefillUrl: carriedUrl,
      prefillRegion: carriedRegion,
    });
  };

  // ── 首次接入表单视图 ──
  if (selectedVendorId) {
    const vendor = findCatalogVendor(effectiveCatalog, selectedVendorId);
    const isCustomHttps = selectedVendorId === "custom_openai_compat";
    const protocol = vendor?.legacy_protocol || "openai_compat";
    const protoInfo = aiProtocolInfo(protocol) || AI_PROVIDER_PROTOCOLS[0];
    const isKeyless = protocolIsKeyless(protocol);
    const isLocal = Boolean(vendor?.is_local || protocol === "local_gateway" || protocol === "gpt_sovits");
    const allowsOptionalKey = Boolean(isKeyless || protoInfo.allowsOptionalKey);
    const regions = Array.isArray(vendor?.regions) ? vendor.regions : [];
    const visibleRegions = isChatSlot ? regions : regions.filter((r) => r.id !== "token_plan");

    const customUrlCheck = isCustomHttps
      ? validateCustomHttpsProviderUrl(draftBaseUrl, effectiveCatalog)
      : null;
    const localUrlCheck = isLocal && !isCustomHttps
      ? analyzePastedProviderUrl(effectiveCatalog, draftBaseUrl)
      : null;

    const urlValid = isCustomHttps
      ? Boolean(customUrlCheck?.ok)
      : isLocal
        ? Boolean(localUrlCheck?.ok)
        : Boolean(draftBaseUrl.trim());
    const urlError = isCustomHttps
      ? (customUrlCheck?.empty ? "" : customUrlCheck?.error || "")
      : isLocal
        ? (localUrlCheck?.empty ? "" : (!localUrlCheck?.ok ? localUrlCheck?.error || "" : ""))
        : "";

    const keyCheck = isKeyless
      ? { ok: true, empty: true, level: "", message: "" }
      : validateRawApiKey(draftKey, {
        vendorId: selectedVendorId,
        catalog: effectiveCatalog,
        affectedSlots: slotId ? [slotId] : [],
        optional: allowsOptionalKey && (protocol !== "local_gateway" || draftGatewayPreset !== "one_api"),
      });

    const resolvedName = draftName.trim() || (() => {
      if (isCustomHttps && customUrlCheck?.ok) {
        try {
          return new URL(customUrlCheck.baseUrl).hostname;
        } catch {
          return "自定义中转";
        }
      }
      return vendor?.name || protoInfo.shortLabel || "新服务商";
    })();

    const canSubmit = !disabled && !busy && !submitting && urlValid && keyCheck.ok;
    const isStaticPresets = protocolUsesStaticModelPresets(protocol);

    const handleSaveAndFetch = async () => {
      if (!canSubmit) return;
      const finalBaseUrl = isCustomHttps
        ? customUrlCheck.baseUrl
        : isLocal && localUrlCheck?.ok
          ? localUrlCheck.base_url
          : draftBaseUrl.trim();

      if (protocol === "typesafe" && !isTypeSafeHttpsUrl(finalBaseUrl)) {
        const expectedTypesafeUrl = pickVendorDefaultBaseUrl(vendor, "default") || aiProtocolInfo("typesafe")?.defaultBaseUrl || "";
        setSubmitError(`TypeSafe 官方直连地址须为 ${expectedTypesafeUrl}`);
        return;
      }

      const trimmedKey = isKeyless ? "" : draftKey.trim();
      const keyReq = isKeyless
        ? "optional"
        : allowsOptionalKey
          ? (trimmedKey ? (draftGatewayPreset === "one_api" ? "required" : "optional") : "optional")
          : "required";
      if (keyReq === "required" && !trimmedKey) {
        setSubmitError("请先填写 API Key");
        return;
      }

      setSubmitting(true);
      setSubmitError("");
      try {
        const res = await createAiProvider({
          name: resolvedName,
          protocol,
          gateway_preset: protocol === "local_gateway" ? (draftGatewayPreset || "custom_loopback") : null,
          enabled: true,
          base_url: finalBaseUrl,
          key_requirement: keyReq,
          api_key: trimmedKey || null,
          vendor_id: selectedVendorId,
          ...(draftRegionId ? { region_id: draftRegionId } : {}),
          expected_registry_revision: revision,
        });
        if (!res.ok || !res.data?.success) {
          if (isRegistryConflict(res)) {
            await refreshAiRegistry({ silent: true });
            setSubmitError("配置已在其他位置更新，已自动刷新最新状态，请再点一次保存。");
            return;
          }
          setSubmitError(aiProviderErrorMessage(res));
          return;
        }
        // 保存成功立即清空内存中的明文密钥
        setDraftKey("");
        const created = res.data?.result?.data || null;
        let refreshRes = null;
        let note = `已接入「${resolvedName}」`;
        if (created?.id) {
          refreshRes = await refreshAiProviderModels(created.id);
          if (refreshRes?.ok && refreshRes?.data?.success) {
            note = `已接入「${resolvedName}」，${providerModelRefreshSummary(protocol, refreshRes.data.result)}`;
          } else {
            note = `已接入「${resolvedName}」，但拉取模型列表失败（${aiProviderErrorMessage(refreshRes)}），可稍后点刷新或手填模型 ID`;
          }
        }
        setSelectedVendorId("");
        setQuery("");
        await onCreatedProvider?.(created, res, refreshRes, note);
      } finally {
        setSubmitting(false);
      }
    };

    return (
      <div className="ai-inline-connect-form" data-connect-vendor={selectedVendorId}>
        <div className="ai-inline-connect-head">
          <VendorMark vendorId={selectedVendorId} size="lg" />
          <div className="ai-inline-connect-title">
            <strong>接入 {isCustomHttps ? "自定义 HTTPS 兼容地址" : (vendor?.name || selectedVendorId)}</strong>
            <span>填一次密钥，语音中心、画板和加工反馈都能直接选</span>
          </div>
          <button
            type="button"
            className="btn btn-ghost btn-sm"
            disabled={submitting}
            onClick={() => {
              setDraftKey("");
              setSelectedVendorId("");
              setSubmitError("");
            }}
          >
            <ArrowLeft size={13} aria-hidden="true" />
            返回
          </button>
        </div>

        <div className="ai-inline-connect-fields">
          {visibleRegions.length > 1 ? (
            <label className="ai-inline-field">
              <span>接入区域</span>
              <select
                className="select-input"
                value={draftRegionId}
                disabled={disabled || submitting}
                onChange={(e) => {
                  const nextRegion = e.target.value;
                  setDraftRegionId(nextRegion);
                  const nextUrl = pickVendorDefaultBaseUrl(vendor, nextRegion);
                  if (nextUrl) setDraftBaseUrl(nextUrl);
                }}
              >
                {visibleRegions.map((r) => (
                  <option key={r.id} value={r.id}>{r.label}</option>
                ))}
              </select>
            </label>
          ) : null}

          {isCustomHttps || isLocal ? (
            <label className="ai-inline-field">
              <span>{isCustomHttps ? "接口地址（公网 HTTPS）" : "本机服务地址"}</span>
              <input
                type="text"
                className="text-input mono"
                value={draftBaseUrl}
                disabled={disabled || submitting}
                placeholder={isCustomHttps ? "https://api.example.com/v1" : protoInfo.defaultBaseUrl}
                onChange={(e) => {
                  const val = e.target.value;
                  setDraftBaseUrl(val);
                  if (isCustomHttps && draftNameAuto) {
                    try {
                      const host = new URL(val.trim()).hostname;
                      if (host) setDraftName(host);
                    } catch {
                      // 输入未完整时不改名
                    }
                  }
                }}
              />
            </label>
          ) : null}

          {urlError ? (
            <p className="ai-inline-note is-warn" role="alert">{urlError}</p>
          ) : null}

          {isCustomHttps && customUrlCheck?.dashscopeSuggestion ? (
            <div className="ai-inline-warn-banner" role="note">
              <span>{customUrlCheck.dashscopeSuggestion.message}</span>
              <button
                type="button"
                className="btn btn-ghost btn-sm"
                disabled={submitting}
                onClick={() => openVendorForm("dashscope", {
                  prefillKey: draftKey,
                  prefillUrl: customUrlCheck.dashscopeSuggestion.suggestedBaseUrl,
                })}
              >
                切换为阿里云百炼
              </button>
            </div>
          ) : null}

          {protocol === "local_gateway" ? (
            <label className="ai-inline-field">
              <span>网关类型</span>
              <select
                className="select-input"
                value={draftGatewayPreset}
                disabled={disabled || submitting}
                onChange={(e) => {
                  const nextPreset = e.target.value;
                  setDraftGatewayPreset(nextPreset);
                  const info = localGatewayPresetInfo(nextPreset);
                  if (info?.defaultBaseUrl) setDraftBaseUrl(info.defaultBaseUrl);
                }}
              >
                {LOCAL_GATEWAY_PRESETS.map((g) => (
                  <option key={g.id} value={g.id}>{g.label}</option>
                ))}
              </select>
            </label>
          ) : null}

          <label className="ai-inline-field">
            <span>显示名称</span>
            <input
              type="text"
              className="text-input"
              value={draftName}
              disabled={disabled || submitting}
              placeholder={vendor?.name || "给这个服务商起个名字"}
              onChange={(e) => {
                setDraftName(e.target.value);
                setDraftNameAuto(false);
              }}
            />
          </label>

          {!isKeyless ? (
            <div className="ai-inline-field">
              <span>{allowsOptionalKey ? "API Key / 令牌（本机免密可留空）" : "API Key"}</span>
              <div className="ai-inline-key-submit-row">
                <input
                  ref={keyInputRef}
                  type="password"
                  className="text-input ai-inline-key-input"
                  autoComplete="new-password"
                  spellCheck={false}
                  value={draftKey}
                  disabled={disabled || submitting}
                  placeholder={resolveKeyInputPlaceholder(vendor, protoInfo, draftRegionId)}
                  onChange={(e) => setDraftKey(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" && canSubmit) {
                      e.preventDefault();
                      void handleSaveAndFetch();
                    }
                  }}
                />
                <button
                  type="button"
                  className="btn btn-primary btn-sm"
                  disabled={!canSubmit}
                  onClick={() => void handleSaveAndFetch()}
                >
                  {submitting ? <span className="ai-inline-spin" aria-hidden="true" /> : null}
                  {submitting
                    ? (isStaticPresets ? "正在载入…" : "保存并拉取中…")
                    : (isStaticPresets ? "保存并载入预设" : "保存并拉取列表")}
                </button>
              </div>
            </div>
          ) : (
            <div className="ai-inline-actions">
              <button
                type="button"
                className="btn btn-primary btn-sm"
                disabled={!canSubmit}
                onClick={() => void handleSaveAndFetch()}
              >
                {submitting ? <span className="ai-inline-spin" aria-hidden="true" /> : null}
                保存并载入预设
              </button>
            </div>
          )}

          {keyCheck.message ? (
            <p className={`ai-inline-note${keyCheck.level === "warn" ? " is-warn" : keyCheck.level === "ok" ? " is-ok" : ""}`} role="status">
              {keyCheck.message}
            </p>
          ) : (
            <p className="ai-inline-note">
              {isStaticPresets
                ? "保存后读取内置预设模型，不自动发网络请求。"
                : "仅加密保存在本机；保存后发 1 次免费只读请求获取模型列表。"}
            </p>
          )}
          {submitError ? <p className="ai-inline-note is-warn" role="alert">{submitError}</p> : null}
        </div>
      </div>
    );
  }

  // ── 选厂商分组列表视图 ──
  const needCap = slotId ? slotRequiredCapability(slotId) : "";
  const needCapName = capabilityActionLabel(needCap);

  return (
    <div className="ai-inline-vendor-picker">
      <div className="ai-inline-search-wrap">
        <Search size={14} className="ai-inline-search-ico" aria-hidden="true" />
        <input
          ref={searchInputRef}
          type="text"
          className="text-input ai-inline-search-input"
          autoComplete="off"
          spellCheck={false}
          aria-label="搜索厂商或粘贴密钥识别"
          placeholder="搜索厂商，或直接粘贴 API Key 自动识别（离线不发网）"
          value={query}
          disabled={disabled}
          onChange={(e) => setQuery(e.target.value)}
        />
        {query ? (
          <button
            type="button"
            className="ai-inline-icon-btn"
            aria-label="清空搜索"
            onClick={() => setQuery("")}
          >
            <X size={13} aria-hidden="true" />
          </button>
        ) : null}
      </div>

      {keyPasteTokenPlanErr ? (
        <p className="ai-inline-note is-warn" role="alert">{keyPasteTokenPlanErr}</p>
      ) : null}
      {keyPasteUnsupportedForSlot && keyPasteVendor ? (
        <p className="ai-inline-note is-warn" role="alert">
          已离线识别为 {keyPasteVendor.name} 的密钥，但该厂商不支持「{slotDisplayName(slotId)}」。
        </p>
      ) : null}
      {urlAnalysis && !urlAnalysis.ok && !urlAnalysis.empty ? (
        <p className="ai-inline-note is-warn" role="alert">{urlAnalysis.error}</p>
      ) : null}
      {urlAnalysis?.ok ? (
        <p className="ai-inline-note is-ok" role="status">{urlAnalysis.summary}</p>
      ) : null}

      {existingReadyProviders.length > 0 ? (
        <div className="ai-inline-vgroup">
          <div className="ai-inline-vgroup-title">已填过密钥 · 直接选用</div>
          <div className="ai-inline-vgrid">
            {existingReadyProviders.map((prov) => {
              const vid = resolveProviderVendorId(prov, effectiveCatalog);
              const used = providerUsedSlots(snapshot, prov.id);
              const shared = used.filter((u) => u.slotId !== slotId).map((u) => u.label);
              const subText = prov.has_key
                ? (shared.length ? `已存密钥 · 和「${[...new Set(shared)].join(" / ")}」共用` : "已存密钥，免重新输入")
                : "已接入，免密钥";
              return (
                <button
                  key={prov.id}
                  type="button"
                  className="ai-inline-vcard is-saved"
                  disabled={disabled || busy}
                  onClick={() => onSelectExisting?.(prov)}
                >
                  <VendorMark vendorId={vid} size="lg" />
                  <span className="ai-inline-vcard-tx">
                    <strong>{prov.name}</strong>
                    <small>{subText}</small>
                  </span>
                </button>
              );
            })}
          </div>
        </div>
      ) : null}

      {localOrKeylessVendors.length > 0 ? (
        <div className="ai-inline-vgroup">
          <div className="ai-inline-vgroup-title">本机或免密钥</div>
          <div className="ai-inline-vgrid">
            {localOrKeylessVendors.map((v) => {
              const defaultUrl = pickVendorDefaultBaseUrl(v);
              const sub = v.key_shape === "none"
                ? "免费在线，免密钥"
                : (defaultUrl ? `本机 ${defaultUrl.replace(/^https?:\/\//, "")}` : "本机运行");
              return (
                <button
                  key={v.id}
                  type="button"
                  className="ai-inline-vcard"
                  disabled={disabled || busy || submitting}
                  onClick={() => void handleQuickVendorClick(v)}
                >
                  <VendorMark vendorId={v.id} size="lg" />
                  <span className="ai-inline-vcard-tx">
                    <strong>{v.name}</strong>
                    <small>{sub}</small>
                  </span>
                </button>
              );
            })}
          </div>
        </div>
      ) : null}

      {otherCloudVendors.length > 0 ? (
        <div className="ai-inline-vgroup">
          <div className="ai-inline-vgroup-title">
            {slotId ? `其他支持「${needCapName}」的厂商` : "常用云端厂商"}
          </div>
          <div className="ai-inline-vgrid">
            {otherCloudVendors.map((v) => (
              <button
                key={v.id}
                type="button"
                className="ai-inline-vcard"
                disabled={disabled || busy || submitting || Boolean(keyPasteTokenPlanErr && v.id === "dashscope")}
                onClick={() => void handleQuickVendorClick(v)}
              >
                <VendorMark vendorId={v.id} size="lg" />
                <span className="ai-inline-vcard-tx">
                  <strong>{v.name}</strong>
                  <small>{isKeyPasteQuery && keyPasteVendor?.id === v.id ? "已识别密钥，点此填入" : "填入密钥后可用"}</small>
                </span>
              </button>
            ))}
          </div>
        </div>
      ) : null}

      {allowCustomHttps ? (
        <div className="ai-inline-vgroup">
          <div className="ai-inline-vgroup-title">自定义接口</div>
          <div className="ai-inline-vgrid">
            <button
              type="button"
              className="ai-inline-vcard"
              disabled={disabled || busy}
              onClick={() => openVendorForm("custom_openai_compat", {
                prefillUrl: urlAnalysis?.ok && urlAnalysis.protocol === "openai_compat" ? urlAnalysis.base_url : "",
              })}
            >
              <VendorMark vendorId="custom_openai_compat" size="lg" />
              <span className="ai-inline-vcard-tx">
                <strong>自定义 HTTPS 兼容地址</strong>
                <small>公网 OpenAI 兼容中转（仅限 https://）</small>
              </span>
            </button>
          </div>
        </div>
      ) : null}

      {excludedCloudVendors.length > 0 ? (
        <p className="ai-inline-note">
          不支持当前功能，未列出：{excludedCloudVendors.map((v) => v.name).join("、")}
        </p>
      ) : null}

      {submitError ? <p className="ai-inline-note is-warn" role="alert">{submitError}</p> : null}

      {showFooterLink || onCancel ? (
        <div className="ai-inline-vendor-footer">
          {onCancel ? (
            <button type="button" className="btn btn-ghost btn-sm" onClick={onCancel}>
              收起
            </button>
          ) : <span />}
          {showFooterLink ? (
            <button
              type="button"
              className="ai-inline-link-accent"
              onClick={() => (onOpenKeyManager ? onOpenKeyManager() : openKeyManagerDrawer())}
            >
              管理全部密钥与服务商
              <ChevronRight size={14} aria-hidden="true" />
            </button>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}

/** 测试结果的身份键：模型、改图模式、密钥与地址任一变化都要丢掉上一次结果。 */
function slotTestTargetKey(target) {
  if (!target) return "";
  const provider = target.provider;
  const forEdit = target.forEdit ? "1" : "0";
  const reason = target.untestableReason || "";
  if (!provider?.id) return `missing::${target.modelId || ""}::${forEdit}::${reason}`;
  return [
    provider.id,
    target.modelId || "",
    forEdit,
    provider.has_key ? "1" : "0",
    provider.key_hint || "",
    provider.base_url || "",
    provider.enabled ? "1" : "0",
    reason,
  ].join("::");
}

/** 只接受浏览器可直接播放的音频 data URL，拒绝 http(s) 与脚本地址。 */
const PREVIEW_AUDIO_DATA_URL = /^data:audio\/[a-z0-9.+-]+;base64,/;

function slotProbeTitle(slotId, protocol) {
  if (slotId === "voice_tts") {
    if (protocol === "deepgram") return "手动合成「Hello」测试当前英文音色，只测这一个，不保存";
    return protocol === "edge_tts"
      ? "手动合成「你好」测试当前朗读音色（免费），只测这一个，不保存"
      : "手动发 1 次最小合成（「你好」）测试当前模型与音色，只测这一个，不保存";
  }
  if (slotId === "voice_asr") return "手动发 1 秒测试音频验证当前语音识别模型，只测这一个，不保存";
  if (slotId === "voice_vision") return "手动发 1 张 32×32 小图验证当前视觉模型，只测这一个，不保存";
  if (slotId === "voice_llm") return "手动发 1 次最小流式对话与工具测试，只测这一个，不保存";
  return "手动发 1 次最小推理验证当前模型（可能产生极少量费用），只测这一个，不保存";
}

/** 从当前音色表单抽出合法 extras。非法语速、控制字符和超长参考原话直接丢掉，不拦测试。 */
function buildVoiceTtsProbeExtras(provider, modelId, drafts) {
  const extras = {};
  if (!provider) return extras;
  const voice = String(drafts?.voice || "").trim();
  if (voice) extras.voice = voice;
  const speedFixed = provider.protocol === "dashscope" && isDashscopeMultimodalTtsModel(modelId);
  if (!speedFixed) {
    const rawSpeed = String(drafts?.speed || "").trim();
    if (rawSpeed) {
      const parsed = Number(rawSpeed);
      if (Number.isFinite(parsed) && parsed >= 0.5 && parsed <= 2.0) extras.speed = parsed;
    }
  }
  if (provider.protocol === "gpt_sovits") {
    const prompt = String(drafts?.prompt || "");
    if (!/[\u0000-\u001f\u007f-\u009f]/.test(prompt)) {
      const trimmed = prompt.trim();
      if (trimmed && [...trimmed].length <= 500) extras.prompt_text = trimmed;
    }
  }
  return extras;
}

/**
 * 原地单槽位模型配置器（Neon 曜石质感）。
 * 支持两层收起、原地选厂商、原地一行换密钥、能力真筛选、原地改能力、贴底锚点条与先选中再确认闭环。
 */
export function InlineSlotConfigurator({
  slotId,
  disabled = false,
  compact = false,
  onChanged,
  onVoiceSync,
  extraContent = null,
  showTestButton = true,
  testHint = "",
  filterLocalGatewayOnly,
  forEdit = false,
  onOpenKeyManager,
  onDraftChange,
  runtimeOverride = null,
  onSwitchToCloud,
  confirmNudgeNonce = 0,
}) {
  const {
    snapshot,
    catalog,
    loading,
    error: storeError,
    forbidden,
    voiceSync,
    voiceSyncTimedOut,
    refresh,
    applyMutationResult,
    retryVoiceSyncPoll,
  } = useAiRegistry({ enabled: !disabled });

  const [selectedProviderId, setSelectedProviderId] = useState("");
  const [vendorPickerOpen, setVendorPickerOpen] = useState(false);
  const [pickerCollapsed, setPickerCollapsed] = useState(false);
  const [makerManualByProvider, setMakerManualByProvider] = useState({});
  const [pendingSelection, setPendingSelection] = useState(null);
  const [revealAnchorNonce, setRevealAnchorNonce] = useState(0);
  const [nudgeActive, setNudgeActive] = useState(false);
  const [modelQuery, setModelQuery] = useState("");
  const [showAllFamilies, setShowAllFamilies] = useState(false);
  const [unknownOpen, setUnknownOpen] = useState(false);
  const [hiddenOpen, setHiddenOpen] = useState(false);
  const [editingCapModelId, setEditingCapModelId] = useState("");
  const [manualOpen, setManualOpen] = useState(false);
  const [manualModelId, setManualModelId] = useState("");
  const [busyTag, setBusyTag] = useState("");
  const [statusMsg, setStatusMsg] = useState("");
  const [errorMsg, setErrorMsg] = useState("");
  const [flashKeyProviderId, setFlashKeyProviderId] = useState("");
  const [testResult, setTestResult] = useState(null);
  const [testingTargetKey, setTestingTargetKey] = useState("");
  const [previewPlaying, setPreviewPlaying] = useState(false);
  const [previewHint, setPreviewHint] = useState("");
  const [lastUndoBinding, setLastUndoBinding] = useState(null);

  // 槽位专属本地草稿：voice_tts 音色 / 语速 / 参考原话、draw_image 手填改图模型
  const [ttsVoiceDraft, setTtsVoiceDraft] = useState("");
  const [ttsSpeedDraft, setTtsSpeedDraft] = useState("");
  const [ttsPromptDraft, setTtsPromptDraft] = useState("");
  const [ttsExtrasDirty, setTtsExtrasDirty] = useState(false);
  const [editModelInput, setEditModelInput] = useState("");

  const rootRef = useRef(null);
  const anchorBarRef = useRef(null);
  const flashTimerRef = useRef(null);
  const nudgeTimerRef = useRef(null);
  const prevNudgeNonceRef = useRef(confirmNudgeNonce);
  const onDraftChangeRef = useRef(onDraftChange);
  const prevDraftKeyRef = useRef("false||||");
  const testRequestGenRef = useRef(0);
  const testAbortRef = useRef(null);
  const audioRef = useRef(null);

  const releasePreviewAudio = useCallback(() => {
    const audio = audioRef.current;
    audioRef.current = null;
    if (!audio) return;
    audio.onended = null;
    audio.onerror = null;
    try {
      audio.pause();
    } catch {
      // 媒体元素已被浏览器回收时，停播失败不必再抛。
    }
  }, []);

  useEffect(() => {
    onDraftChangeRef.current = onDraftChange;
  }, [onDraftChange]);

  useEffect(() => () => {
    if (flashTimerRef.current) clearTimeout(flashTimerRef.current);
    if (nudgeTimerRef.current) clearTimeout(nudgeTimerRef.current);
    if (prevDraftKeyRef.current !== "false||||") {
      prevDraftKeyRef.current = "false||||";
      onDraftChangeRef.current?.(EMPTY_DRAFT);
    }
  }, []);

  const isReadonly = Boolean(disabled || forbidden);
  const isRuntimeOverride = Boolean(runtimeOverride?.active);
  const effectiveCatalog = catalog || FALLBACK_AI_CATALOG;
  const providers = useMemo(
    () => (Array.isArray(snapshot?.providers) ? snapshot.providers : []),
    [snapshot?.providers],
  );
  const revision = Number.isSafeInteger(snapshot?.registry_revision) ? snapshot.registry_revision : 0;
  const slotDef = useMemo(
    () => AI_SLOT_DEFS.find((d) => d.id === slotId) || null,
    [slotId],
  );
  const currentBinding = useMemo(
    () => snapshot?.slots?.[slotId] || { mode: "unbound" },
    [snapshot?.slots, slotId],
  );
  const isBound = currentBinding?.mode === "registry_ref" && Boolean(currentBinding.provider_id);
  const boundProvider = isBound ? selectProviderById(providers, currentBinding.provider_id) : null;
  const effectiveForEdit = Boolean(forEdit && slotId === "draw_image");
  const requiredCap = slotRequiredCapability(slotId, { forEdit: effectiveForEdit });
  const requiredCapLabel = capabilityActionLabel(requiredCap);

  // 过滤该槽位允许展示的已存服务商胶囊
  const slotProviders = useMemo(() => {
    return providers.filter((p) => {
      if (!p || !isProviderAllowedForSlot(slotId, p, effectiveCatalog)) return false;
      if (filterLocalGatewayOnly === true && p.protocol !== "local_gateway") return false;
      if (filterLocalGatewayOnly === false && p.protocol === "local_gateway") return false;
      return Boolean(p.enabled || (isBound && currentBinding.provider_id === p.id));
    });
  }, [providers, slotId, effectiveCatalog, filterLocalGatewayOnly, isBound, currentBinding.provider_id]);

  // 计算已存密钥（或免密）但因协议不支持当前槽位的已启用服务商，给出安静克制的解释
  const unsupportedSavedProviders = useMemo(() => {
    if (effectiveForEdit) return [];
    return providers.filter((p) => {
      if (!p || !p.enabled) return false;
      if (filterLocalGatewayOnly === true && p.protocol !== "local_gateway") return false;
      if (filterLocalGatewayOnly === false && p.protocol === "local_gateway") return false;
      const hasCredentialOrKeyless = Boolean(
        p.has_key || p.key_requirement === "optional" || protocolIsKeyless(p.protocol),
      );
      if (!hasCredentialOrKeyless) return false;
      return !isProviderAllowedForSlot(slotId, p, effectiveCatalog);
    });
  }, [effectiveForEdit, providers, filterLocalGatewayOnly, slotId, effectiveCatalog]);

  // 切换槽位时重置瞬态 UI 状态与未确认草稿
  useEffect(() => {
    setModelQuery("");
    setShowAllFamilies(false);
    setUnknownOpen(false);
    setHiddenOpen(false);
    setEditingCapModelId("");
    setManualOpen(false);
    setManualModelId("");
    setStatusMsg("");
    setErrorMsg("");
    setTestResult(null);
    releasePreviewAudio();
    setPreviewPlaying(false);
    setPreviewHint("");
    setLastUndoBinding(null);
    setVendorPickerOpen(false);
    setPickerCollapsed(false);
    setRevealAnchorNonce(0);
    setPendingSelection(null);
    setSelectedProviderId("");
  }, [slotId, effectiveForEdit, filterLocalGatewayOnly, releasePreviewAudio]);

  // 同步推导当前展示的服务商（首帧即命中，避免闪现厂商选择面板）
  const effectiveSelectedProviderId = useMemo(() => {
    if (effectiveForEdit) return boundProvider?.id || "";
    if (selectedProviderId && slotProviders.some((p) => p.id === selectedProviderId)) {
      return selectedProviderId;
    }
    if (boundProvider && slotProviders.some((p) => p.id === boundProvider.id)) {
      return boundProvider.id;
    }
    return slotProviders[0]?.id || "";
  }, [effectiveForEdit, boundProvider, selectedProviderId, slotProviders]);

  // 同步 voice_tts 专属草稿（未编辑时跟随快照）
  useEffect(() => {
    if (slotId !== "voice_tts" || ttsExtrasDirty) return;
    setTtsVoiceDraft(currentBinding?.extras?.voice || "");
    setTtsSpeedDraft(currentBinding?.extras?.speed != null ? String(currentBinding.extras.speed) : "");
    setTtsPromptDraft(currentBinding?.extras?.prompt_text || "");
  }, [
    slotId,
    ttsExtrasDirty,
    currentBinding?.extras?.voice,
    currentBinding?.extras?.speed,
    currentBinding?.extras?.prompt_text,
  ]);

  useEffect(() => {
    if (slotId !== "draw_image") return;
    setEditModelInput(currentBinding?.extras?.edit_model_id || "");
  }, [slotId, currentBinding?.extras?.edit_model_id]);

  const activeProvider = effectiveForEdit
    ? boundProvider
    : (selectProviderById(providers, effectiveSelectedProviderId) || null);

  const pendingProvider = useMemo(
    () => (pendingSelection ? selectProviderById(providers, pendingSelection.providerId) : null),
    [pendingSelection, providers],
  );

  // 若待确认草稿指向的服务商已在外部被删除，自动清空草稿、解除音色区锁定并清零外部脏态
  useEffect(() => {
    if (!pendingSelection || !snapshot) return;
    if (selectProviderById(providers, pendingSelection.providerId)) return;
    setPendingSelection(null);
    setErrorMsg("所选待确认模型对应的服务商已被移除，已自动取消该未确认选择。");
  }, [pendingSelection, snapshot, providers]);

  const pendingPlan = useMemo(() => {
    if (!pendingSelection || !pendingProvider) return null;
    return buildSlotBindingPlan({
      slotId,
      provider: pendingProvider,
      modelId: pendingSelection.modelId,
      currentBinding,
      providers,
      catalog: effectiveCatalog,
      forEdit: Boolean(pendingSelection.forEdit),
    });
  }, [pendingSelection, pendingProvider, slotId, currentBinding, providers, effectiveCatalog]);

  // 有待确认目标时只测它（停用或方案报错也保持同一目标，只是标成不可测）。
  // 没有待确认草稿时才测已绑定模型。浏览别家服务商不改变目标。
  const testTarget = useMemo(() => {
    if (pendingSelection) {
      const forEdit = Boolean(pendingSelection.forEdit);
      const modelId = forEdit && !pendingSelection.modelId
        ? String(currentBinding?.model_id || "")
        : String(pendingSelection.modelId || "");
      let untestableReason = "";
      if (!pendingProvider) {
        untestableReason = "所选服务商已不可用，请取消后重选";
      } else if (!pendingProvider.enabled) {
        untestableReason = `服务商「${pendingProvider.name}」已停用，请先重新启用或取消`;
      } else if (pendingPlan?.error) {
        untestableReason = pendingPlan.error;
      } else if (!modelId) {
        untestableReason = "请先选择要测试的模型";
      }
      return {
        provider: pendingProvider,
        modelId,
        forEdit,
        untestable: Boolean(untestableReason),
        untestableReason,
      };
    }
    if (isBound && boundProvider?.enabled) {
      const forEdit = effectiveForEdit;
      const modelId = forEdit
        ? String(currentBinding.extras?.edit_model_id || currentBinding.model_id || "")
        : String(currentBinding.model_id || "");
      if (modelId) {
        return {
          provider: boundProvider,
          modelId,
          forEdit,
          untestable: false,
          untestableReason: "",
        };
      }
    }
    return null;
  }, [
    pendingSelection,
    pendingProvider,
    pendingPlan,
    currentBinding,
    isBound,
    boundProvider,
    effectiveForEdit,
  ]);

  const testTargetKey = slotTestTargetKey(testTarget);

  // 目标、密钥或可测状态一变就丢掉上一次结果，并中止仍在飞的旧请求。
  useEffect(() => {
    setTestResult(null);
    releasePreviewAudio();
    setPreviewPlaying(false);
    setPreviewHint("");
    return () => {
      testRequestGenRef.current += 1;
      const ctrl = testAbortRef.current;
      testAbortRef.current = null;
      ctrl?.abort();
      setTestingTargetKey("");
      releasePreviewAudio();
    };
  }, [testTargetKey, releasePreviewAudio]);

  // 音色、语速或参考原话一改，旧试听就不能再代表当前表单。在途请求一并作废。
  const ttsDraftKey = `${ttsVoiceDraft}\u0000${ttsSpeedDraft}\u0000${ttsPromptDraft}`;
  const ttsDraftKeyRef = useRef(ttsDraftKey);
  useEffect(() => {
    if (ttsDraftKeyRef.current === ttsDraftKey) return;
    ttsDraftKeyRef.current = ttsDraftKey;
    if (slotId !== "voice_tts") return;
    testRequestGenRef.current += 1;
    const ctrl = testAbortRef.current;
    testAbortRef.current = null;
    ctrl?.abort();
    setTestingTargetKey("");
    releasePreviewAudio();
    setPreviewPlaying(false);
    setPreviewHint("");
    setTestResult(null);
  }, [ttsDraftKey, slotId, releasePreviewAudio]);

  const draftPayload = useMemo(() => {
    if (!pendingSelection || !pendingProvider) return EMPTY_DRAFT;
    const isFollowGen = Boolean(pendingSelection.forEdit && !pendingSelection.modelId);
    return {
      dirty: true,
      providerId: pendingProvider.id,
      providerName: pendingProvider.name,
      modelId: pendingSelection.modelId,
      label: isFollowGen ? "跟生图用同一个模型" : `${pendingProvider.name} · ${pendingSelection.modelId}`,
    };
  }, [pendingSelection, pendingProvider]);

  useEffect(() => {
    const key = `${draftPayload.dirty}|${draftPayload.providerId}|${draftPayload.providerName}|${draftPayload.modelId}|${draftPayload.label}`;
    if (key === prevDraftKeyRef.current) return;
    prevDraftKeyRef.current = key;
    onDraftChangeRef.current?.(draftPayload);
  }, [draftPayload]);

  // WebKit 点按钮或手填行移除后焦点可能落回 body。只在新选模型时补焦点，不让单按回车触发确认。
  useEffect(() => {
    if (!pendingSelection) return;
    const rootEl = rootRef.current;
    const activeEl = document.activeElement;
    if (!rootEl || rootEl.contains(activeEl)) return;
    // 手填模型保存期间，用户可能已在配置器外的输入框继续编辑。
    if (activeEl?.matches("input, textarea, select") || activeEl?.isContentEditable) return;
    if (!isElementVisible(rootEl) || !isOnTopmostSurface(rootEl)) return;
    rootEl.focus({ preventScroll: true });
  }, [pendingSelection]);

  // 外部递增 confirmNudgeNonce 时定位并脉冲高亮底部确认条
  useEffect(() => {
    if (confirmNudgeNonce <= 0 || confirmNudgeNonce === prevNudgeNonceRef.current) return;
    prevNudgeNonceRef.current = confirmNudgeNonce;
    if (!pendingSelection || !pendingProvider) return;
    anchorBarRef.current?.scrollIntoView?.({ behavior: "smooth", block: "nearest" });
    setNudgeActive(true);
    if (nudgeTimerRef.current) clearTimeout(nudgeTimerRef.current);
    nudgeTimerRef.current = setTimeout(() => setNudgeActive(false), 950);
  }, [confirmNudgeNonce, pendingSelection, pendingProvider]);

  const activeUsedSlots = useMemo(
    () => (activeProvider ? providerUsedSlots(snapshot, activeProvider.id) : []),
    [snapshot, activeProvider],
  );

  const partition = useMemo(
    () => partitionSlotModels(slotId, activeProvider, { forEdit: effectiveForEdit, query: modelQuery }),
    [slotId, activeProvider, effectiveForEdit, modelQuery],
  );

  // 当前已选模型（在列表中永不消失；不匹配时置顶标黄提醒不解绑）
  const activeBoundModelId = useMemo(() => {
    if (!isBound || !activeProvider || currentBinding.provider_id !== activeProvider.id) return "";
    if (effectiveForEdit) {
      return currentBinding.extras?.edit_model_id || "";
    }
    return currentBinding.model_id || "";
  }, [isBound, activeProvider, currentBinding, effectiveForEdit]);

  const pendingModelIdOnActiveProvider = useMemo(() => {
    if (!pendingSelection || !activeProvider) return "";
    if (pendingSelection.providerId !== activeProvider.id) return "";
    if (Boolean(pendingSelection.forEdit) !== effectiveForEdit) return "";
    return pendingSelection.modelId || "";
  }, [pendingSelection, activeProvider, effectiveForEdit]);

  // 点击「换模型」展开时将当前在用/待确认模型滚入视野
  useEffect(() => {
    if (revealAnchorNonce <= 0 || pickerCollapsed || typeof window === "undefined") return undefined;
    const targetId = pendingModelIdOnActiveProvider || activeBoundModelId;
    if (!targetId) return undefined;
    let raf2 = 0;
    const raf1 = window.requestAnimationFrame(() => {
      raf2 = window.requestAnimationFrame(() => {
        const container = rootRef.current;
        if (!container) return;
        const rows = container.querySelectorAll("[data-model-id]");
        for (const el of rows) {
          if (el.getAttribute("data-model-id") === targetId) {
            el.scrollIntoView?.({ behavior: "smooth", block: "nearest" });
            break;
          }
        }
      });
    });
    return () => {
      window.cancelAnimationFrame(raf1);
      if (raf2) window.cancelAnimationFrame(raf2);
    };
  }, [revealAnchorNonce, pickerCollapsed, pendingModelIdOnActiveProvider, activeBoundModelId]);

  const pinnedMismatchBoundModel = useMemo(() => {
    if (!activeBoundModelId || !activeProvider) return null;
    if (partition.matched.some((m) => m.id === activeBoundModelId)) return null;
    const fromFull = partitionSlotModels(slotId, activeProvider, { forEdit: effectiveForEdit });
    const found = [...fromFull.matched, ...fromFull.unknown, ...fromFull.hidden]
      .find((m) => m.id === activeBoundModelId);
    const modelObj = found || {
      id: activeBoundModelId,
      display_name: null,
      detected_capabilities: [],
      capability_overrides: null,
      provenance: "unknown",
    };
    const verdict = slotModelMatch(slotId, modelObj, { forEdit: effectiveForEdit });
    if (verdict === "match" && !modelQuery.trim()) return null;
    return { model: modelObj, verdict };
  }, [activeBoundModelId, activeProvider, partition.matched, slotId, effectiveForEdit, modelQuery]);

  const notifyAfterMutation = useCallback(async (res, opts = {}) => {
    const updatedSnap = await applyMutationResult(res, { sync: true });
    const vs = res?.data?.result?.voice_sync ?? updatedSnap?.voice_sync ?? null;
    onChanged?.(updatedSnap);
    if (vs) onVoiceSync?.(vs);
    if (opts.clearUndo) setLastUndoBinding(null);
    return updatedSnap;
  }, [applyMutationResult, onChanged, onVoiceSync]);

  const handleMutationError = useCallback(async (res, prefix) => {
    if (isRegistryConflict(res)) {
      await refresh({ silent: true });
      setErrorMsg("配置已在其他位置更新，已自动刷新最新状态，请再操作一次。");
      return;
    }
    setErrorMsg(`${prefix}：${aiProviderErrorMessage(res)}`);
  }, [refresh]);

  const runAction = async (tag, fn) => {
    setBusyTag(tag);
    setErrorMsg("");
    try {
      return await fn();
    } finally {
      setBusyTag("");
    }
  };

  // ── 原地替换密钥 ──
  const handleReplaceKey = async (provider, rawKey) => {
    if (isReadonly) return false;
    return runAction(`key-${provider.id}`, async () => {
      const res = await updateAiProvider(provider.id, {
        name: provider.name,
        protocol: provider.protocol,
        gateway_preset: provider.gateway_preset ?? null,
        enabled: provider.enabled,
        base_url: provider.base_url,
        key_requirement: provider.key_requirement,
        key_action: { action: "set", value: rawKey },
        ...(provider.vendor_id ? { vendor_id: provider.vendor_id } : {}),
        ...(provider.vendor_id && provider.region_id ? { region_id: provider.region_id } : {}),
        expected_registry_revision: revision,
      });
      if (!res.ok || !res.data?.success) {
        await handleMutationError(res, "替换密钥失败");
        return false;
      }
      await notifyAfterMutation(res);
      setFlashKeyProviderId(provider.id);
      if (flashTimerRef.current) clearTimeout(flashTimerRef.current);
      flashTimerRef.current = setTimeout(() => setFlashKeyProviderId(""), 2200);
      const sharedCount = activeUsedSlots.length;
      setStatusMsg(
        sharedCount > 1
          ? `「${provider.name}」密钥已替换，共 ${sharedCount} 处配置即时生效`
          : `「${provider.name}」密钥已替换并生效`,
      );
      return true;
    });
  };

  const handleEnableProvider = async (provider) => {
    if (isReadonly) return;
    await runAction(`enable-${provider.id}`, async () => {
      const res = await updateAiProvider(provider.id, {
        name: provider.name,
        protocol: provider.protocol,
        gateway_preset: provider.gateway_preset ?? null,
        enabled: true,
        base_url: provider.base_url,
        key_requirement: provider.key_requirement,
        key_action: { action: "keep" },
        ...(provider.vendor_id ? { vendor_id: provider.vendor_id } : {}),
        ...(provider.vendor_id && provider.region_id ? { region_id: provider.region_id } : {}),
        expected_registry_revision: revision,
      });
      if (!res.ok || !res.data?.success) {
        await handleMutationError(res, "重新启用失败");
        return;
      }
      await notifyAfterMutation(res);
      setStatusMsg(`已重新启用「${provider.name}」`);
    });
  };

  const handleClearKey = async (provider) => {
    if (isReadonly) return;
    const ok = await showConfirm(
      `确认清空「${provider.name}」已保存的密钥并改为免密运行吗？`,
      { title: "清空密钥", tone: "warning", confirmText: "清空", cancelText: "取消", defaultFocus: "cancel" },
    );
    if (!ok) return;
    await runAction(`clear-key-${provider.id}`, async () => {
      const res = await updateAiProvider(provider.id, {
        name: provider.name,
        protocol: provider.protocol,
        gateway_preset: provider.gateway_preset ?? null,
        enabled: provider.enabled,
        base_url: provider.base_url,
        key_requirement: "optional",
        key_action: { action: "clear" },
        ...(provider.vendor_id ? { vendor_id: provider.vendor_id } : {}),
        ...(provider.vendor_id && provider.region_id ? { region_id: provider.region_id } : {}),
        expected_registry_revision: revision,
      });
      if (!res.ok || !res.data?.success) {
        await handleMutationError(res, "清空密钥失败");
        return;
      }
      await notifyAfterMutation(res);
      setStatusMsg(`已清空「${provider.name}」密钥，改为免密运行`);
    });
  };

  // ── 免费刷新模型目录 ──
  const handleRefreshModels = async (provider) => {
    if (isReadonly || !provider) return;
    await runAction(`refresh-${provider.id}`, async () => {
      const res = await refreshAiProviderModels(provider.id);
      if (!res.ok || !res.data?.success) {
        await handleMutationError(res, "刷新模型列表失败");
        return;
      }
      await notifyAfterMutation(res);
      setStatusMsg(`「${provider.name}」${providerModelRefreshSummary(provider.protocol, res.data.result)}`);
    });
  };

  // ── 原地修改模型能力 / 一键标为能做 XX ──
  const handleUpdateModelCaps = async (provider, model, nextOverrides, successText) => {
    if (isReadonly || !provider || !model) return;
    await runAction(`cap-${model.id}`, async () => {
      const res = await upsertAiProviderModel(provider.id, model.id, {
        display_name: model.display_name ?? null,
        capability_overrides: nextOverrides,
        expected_registry_revision: revision,
      });
      if (!res.ok || !res.data?.success) {
        await handleMutationError(res, "更新能力标签失败");
        return;
      }
      await notifyAfterMutation(res);
      if (successText) setStatusMsg(successText);
    });
  };

  const handleQuickMarkCapable = (provider, model) => {
    if (!requiredCap || requiredCap === "jev") return;
    const nextCaps = [...new Set([...effectiveModelCapabilities(model), requiredCap])];
    void handleUpdateModelCaps(
      provider,
      model,
      nextCaps,
      `已将 ${model.id} 标为能做「${requiredCapLabel}」，现在可直接选用`,
    );
  };

  // ── 绑定槽位（保留原 extras，处理 409 与撤销） ──
  const commitSlotBinding = async (nextBinding, successText, { recordUndo = true } = {}) => {
    if (isReadonly) return null;
    const prevSnapshotBinding = currentBinding?.mode === "registry_ref"
      ? JSON.parse(JSON.stringify(currentBinding))
      : { mode: "unbound" };
    return runAction(`bind-${slotId}`, async () => {
      const res = await setAiSlotBinding(slotId, nextBinding, revision);
      if (!res.ok || !res.data?.success) {
        await handleMutationError(res, `切换「${slotDisplayName(slotId)}」模型失败`);
        return null;
      }
      const updatedSnap = await notifyAfterMutation(res);
      setLastUndoBinding(recordUndo ? prevSnapshotBinding : null);
      setStatusMsg(successText);
      return updatedSnap;
    });
  };

  // ── 先选中草稿（不直接发 PUT 请求） ──
  const handleStageModel = (provider, rawModelId) => {
    if (isReadonly || !provider) return;
    const modelId = String(rawModelId || "").trim();
    setErrorMsg("");

    if (effectiveForEdit) {
      if (!isBound || !boundProvider) return;
      const currentEditId = currentBinding.extras?.edit_model_id || "";
      const normalizedTarget = modelId === currentBinding.model_id ? "" : modelId;
      if (normalizedTarget === currentEditId) {
        setPendingSelection(null);
        return;
      }
      setPendingSelection({
        providerId: boundProvider.id,
        modelId: normalizedTarget,
        forEdit: true,
      });
      return;
    }

    if (!modelId) {
      setErrorMsg("请先填写模型 ID");
      return;
    }
    if (isBound && currentBinding.provider_id === provider.id && currentBinding.model_id === modelId) {
      setPendingSelection(null);
      return;
    }

    const plan = buildSlotBindingPlan({
      slotId,
      provider,
      modelId,
      currentBinding,
      providers,
      catalog: effectiveCatalog,
      forEdit: false,
    });
    if (plan.error) {
      setErrorMsg(plan.error);
      return;
    }
    setPendingSelection({
      providerId: provider.id,
      modelId,
      forEdit: false,
    });
  };

  // ── 使用这个模型：真正提交 PUT /api/ai/slots/:slot ──
  const handleConfirmPending = async () => {
    if (isReadonly || Boolean(busyTag) || !pendingSelection || !pendingProvider) return;
    if (!pendingProvider.enabled) {
      setErrorMsg(`服务商「${pendingProvider.name}」已停用，请先重新启用`);
      return;
    }
    const plan = buildSlotBindingPlan({
      slotId,
      provider: pendingProvider,
      modelId: pendingSelection.modelId,
      currentBinding,
      providers,
      catalog: effectiveCatalog,
      forEdit: Boolean(pendingSelection.forEdit),
    });
    if (plan.error || !plan.binding) {
      setErrorMsg(plan.error || "绑定配置无效");
      return;
    }

    const isForEditDraft = Boolean(pendingSelection.forEdit);
    const sameProvider = Boolean(isBound && currentBinding.provider_id === pendingProvider.id);
    const successText = isForEditDraft
      ? (pendingSelection.modelId ? `已换成改图模型 ${pendingSelection.modelId}` : "已换成跟生图用同一个模型")
      : (isRuntimeOverride
        ? `已保存云端模型：${pendingProvider.name} · ${pendingSelection.modelId}`
        : `已换成 ${pendingProvider.name} · ${pendingSelection.modelId}`);

    const updatedSnap = await commitSlotBinding(plan.binding, successText);
    if (!updatedSnap) {
      // 保存失败或 409 冲突：保留待确认草稿，不收起，让用户可直接再次点击「使用这个模型」
      return;
    }

    setPendingSelection(null);
    if (!isForEditDraft) {
      setSelectedProviderId(pendingProvider.id);
    }
    if (slotId === "voice_tts" && !sameProvider) {
      setTtsExtrasDirty(false);
      setTtsVoiceDraft("");
      setTtsSpeedDraft("");
      setTtsPromptDraft("");
    }
    // 确认后自动收起模型区；若存在缺密钥、服务商已停用或绑定能力不符则绝不自动收起
    if (!hasActiveBindingWarning(updatedSnap, slotId, isForEditDraft)) {
      setPickerCollapsed(true);
      setRevealAnchorNonce(0);
    }
  };

  // 存在待确认草稿时的快捷键：⌘/Ctrl + Enter 确认，Esc 取消并阻止外层弹窗关闭
  const handleConfirmPendingRef = useRef(handleConfirmPending);
  useEffect(() => {
    handleConfirmPendingRef.current = handleConfirmPending;
  });

  useEffect(() => {
    if (!pendingSelection || !pendingProvider || typeof window === "undefined" || typeof document === "undefined") {
      return undefined;
    }
    const onKeyDown = (e) => {
      if (e.isComposing || e.keyCode === 229) return;
      const rootEl = rootRef.current;
      if (!rootEl || !isElementVisible(rootEl) || !isOnTopmostSurface(rootEl)) {
        return;
      }
      const activeEl = document.activeElement;
      if (e.key === "Escape") {
        // 正在原地编辑 API Key 输入框时把 Esc 留给密钥输入取消
        if (
          activeEl?.classList?.contains("ai-inline-key-input")
          || (activeEl?.tagName === "INPUT" && activeEl.type === "password")
        ) {
          return;
        }
        const focusedDirty = activeEl?.closest?.('[data-slot-configurator][data-slot-dirty="true"]');
        if (focusedDirty && focusedDirty !== rootEl && isElementVisible(focusedDirty)) {
          return;
        }
        e.preventDefault();
        e.stopPropagation();
        e.stopImmediatePropagation?.();
        setPendingSelection(null);
        setErrorMsg("");
        return;
      }
      if ((e.metaKey || e.ctrlKey) && e.key === "Enter") {
        // 仅当焦点位于当前配置器内部，且不在密钥输入框或手填输入框内时触发确认
        if (!activeEl || !rootEl.contains(activeEl)) return;
        const isKeyInput = Boolean(
          activeEl.closest?.("[data-keybar-provider]")
            && (activeEl.tagName === "INPUT" || activeEl.tagName === "TEXTAREA"),
        ) || (activeEl.tagName === "INPUT" && activeEl.type === "password");
        const isManualInput = Boolean(
          activeEl.closest?.(".ai-inline-manual-row") && activeEl.tagName === "INPUT",
        );
        if (isKeyInput || isManualInput) return;
        e.preventDefault();
        e.stopPropagation();
        e.stopImmediatePropagation?.();
        void handleConfirmPendingRef.current();
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [pendingSelection, pendingProvider]);

  const handleAddAndStageManualModel = async (provider, rawId) => {
    if (isReadonly || !provider) return;
    const mid = String(rawId || "").trim();
    if (!mid) {
      setErrorMsg("请输入模型 ID");
      return;
    }
    const precheck = buildSlotBindingPlan({
      slotId,
      provider,
      modelId: mid,
      currentBinding,
      providers,
      catalog: effectiveCatalog,
      forEdit: effectiveForEdit,
    });
    if (precheck.error) {
      setErrorMsg(precheck.error);
      return;
    }

    const existing = Array.isArray(provider.models) && provider.models.some((m) => m.id === mid);
    if (!existing) {
      const caps = provider.protocol === "typesafe" || requiredCap === "jev"
        ? []
        : (requiredCap ? [requiredCap] : ["chat"]);
      const added = await runAction("add-manual", async () => {
        const res = await upsertAiProviderModel(provider.id, mid, {
          display_name: null,
          capability_overrides: caps,
          expected_registry_revision: revision,
        });
        if (!res.ok || !res.data?.success) {
          await handleMutationError(res, "添加模型失败");
          return null;
        }
        return notifyAfterMutation(res);
      });
      if (!added) return;
    }

    setManualModelId("");
    setManualOpen(false);
    setModelQuery("");
    handleStageModel(provider, mid);
    ensureMakersExpandedForModels(provider, [mid]);
    setRevealAnchorNonce((n) => n + 1);
  };

  const handleUndoLastSwitch = async () => {
    if (!lastUndoBinding || isReadonly) return;
    const updatedSnap = await commitSlotBinding(lastUndoBinding, "已撤销上一次切换", { recordUndo: false });
    if (updatedSnap) {
      setPendingSelection(null);
    }
  };

  const handleUnbindSlot = async () => {
    if (isReadonly || !isBound) return;
    const updatedSnap = await commitSlotBinding({ mode: "unbound" }, `已清空「${slotDisplayName(slotId)}」模型绑定`);
    if (updatedSnap) {
      setPendingSelection(null);
    }
  };

  // ── 槽位专属：draw_image 改图模型与出图方式 ──
  const handleSaveDrawEditModel = async (nextEditModelId) => {
    if (isReadonly || !boundProvider || !isBound) return;
    const trimmed = String(nextEditModelId || "").trim();
    const nextExtras = { ...(currentBinding.extras || {}) };
    if (!trimmed || trimmed === currentBinding.model_id) {
      delete nextExtras.edit_model_id;
    } else {
      nextExtras.edit_model_id = trimmed;
    }
    await commitSlotBinding(
      {
        mode: "registry_ref",
        provider_id: boundProvider.id,
        model_id: currentBinding.model_id,
        expected_binding_scope: boundProvider.binding_scope,
        extras: nextExtras,
      },
      trimmed ? `改图模型已设为 ${trimmed}` : "改图已恢复跟随生图模型",
    );
  };

  const handleSaveDrawImageDialect = async (nextDialect) => {
    if (isReadonly || !boundProvider || !isBound) return;
    const nextExtras = { ...(currentBinding.extras || {}) };
    if (!nextDialect || nextDialect === "auto") {
      delete nextExtras.image_dialect;
    } else {
      nextExtras.image_dialect = nextDialect;
    }
    await commitSlotBinding(
      {
        mode: "registry_ref",
        provider_id: boundProvider.id,
        model_id: currentBinding.model_id,
        expected_binding_scope: boundProvider.binding_scope,
        extras: nextExtras,
      },
      "已更新出图方式",
    );
  };

  // ── 槽位专属：voice_tts 音色 / 语速 / 参考原话 ──
  const handleSaveVoiceTtsExtras = async () => {
    if (isReadonly || !boundProvider || !isBound) return;
    const nextExtras = { ...(currentBinding.extras || {}) };
    const voiceVal = ttsVoiceDraft.trim();
    if (voiceVal) nextExtras.voice = voiceVal;
    else delete nextExtras.voice;

    const speedFixed = boundProvider.protocol === "dashscope" && isDashscopeMultimodalTtsModel(currentBinding.model_id);
    if (speedFixed) {
      delete nextExtras.speed;
    } else if (ttsSpeedDraft.trim()) {
      const parsed = Number(ttsSpeedDraft.trim());
      if (!Number.isFinite(parsed) || parsed < 0.5 || parsed > 2.0) {
        setErrorMsg("语速须在 0.5 ～ 2.0 之间");
        return;
      }
      nextExtras.speed = parsed;
    } else {
      delete nextExtras.speed;
    }

    if (boundProvider.protocol === "gpt_sovits") {
      if (/[\u0000-\u001f\u007f-\u009f]/.test(ttsPromptDraft)) {
        setErrorMsg("参考原话不能包含控制字符");
        return;
      }
      const promptTrimmed = ttsPromptDraft.trim();
      if ([...promptTrimmed].length > 500) {
        setErrorMsg("参考原话不能超过 500 个字符");
        return;
      }
      if (promptTrimmed) nextExtras.prompt_text = promptTrimmed;
      else delete nextExtras.prompt_text;
    } else {
      delete nextExtras.prompt_text;
    }

    const ok = await commitSlotBinding(
      {
        mode: "registry_ref",
        provider_id: boundProvider.id,
        model_id: currentBinding.model_id,
        expected_binding_scope: boundProvider.binding_scope,
        extras: nextExtras,
      },
      "声音设置已保存",
    );
    if (ok) setTtsExtrasDirty(false);
  };

  // ── 槽位专属：单层备用大模型（本机切云端强制 showConfirm 二次确认） ──
  const handleSelectFallback = async (encodedValue) => {
    if (isReadonly || !boundProvider || !isBound) return;
    if (!encodedValue) {
      await commitSlotBinding(
        {
          mode: "registry_ref",
          provider_id: boundProvider.id,
          model_id: currentBinding.model_id,
          expected_binding_scope: boundProvider.binding_scope,
          extras: currentBinding.extras || {},
        },
        "已取消备用大模型",
      );
      return;
    }
    const sepIdx = encodedValue.indexOf("|");
    if (sepIdx <= 0) return;
    const fbProvId = encodedValue.slice(0, sepIdx);
    const fbModelId = encodedValue.slice(sepIdx + 1);
    const fbProv = selectProviderById(providers, fbProvId);
    if (!fbProv || !fbModelId) return;

    const needsCloudEgress = isFallbackCloudEgress(boundProvider, fbProv);
    if (needsCloudEgress) {
      const ok = await showConfirm(
        `当前主模型运行在本机（${boundProvider.name}）。启用云端备用模型（${fbProv.name} · ${fbModelId}）后，主模型出错时本次对话内容会发往该云端服务商。确定启用吗？`,
        {
          title: "确认启用云端备用模型",
          tone: "warning",
          confirmText: "同意并启用",
          cancelText: "取消",
          defaultFocus: "cancel",
        },
      );
      if (!ok) return;
    }

    await commitSlotBinding(
      {
        mode: "registry_ref",
        provider_id: boundProvider.id,
        model_id: currentBinding.model_id,
        expected_binding_scope: boundProvider.binding_scope,
        extras: currentBinding.extras || {},
        fallback: {
          provider_id: fbProv.id,
          model_id: fbModelId,
          expected_binding_scope: fbProv.binding_scope,
          cloud_egress_confirmed: needsCloudEgress,
        },
      },
      `已设备用模型：${fbProv.name} · ${fbModelId}`,
    );
  };

  const stopSlotTest = () => {
    testRequestGenRef.current += 1;
    const ctrl = testAbortRef.current;
    testAbortRef.current = null;
    ctrl?.abort();
    releasePreviewAudio();
    setPreviewPlaying(false);
    setPreviewHint("");
    setTestingTargetKey("");
    setTestResult({ tone: "warn", text: "已停止测试" });
  };

  const startPreview = (url) => {
    if (!PREVIEW_AUDIO_DATA_URL.test(url)) {
      setPreviewHint("这段试听地址无法播放");
      setPreviewPlaying(false);
      return;
    }
    releasePreviewAudio();
    setPreviewHint("");
    let audio;
    try {
      audio = new Audio(url);
    } catch {
      setPreviewPlaying(false);
      setPreviewHint("浏览器无法播放这段试听");
      return;
    }
    audioRef.current = audio;
    audio.onended = () => {
      if (audioRef.current !== audio) return;
      audioRef.current = null;
      setPreviewPlaying(false);
    };
    audio.onerror = () => {
      if (audioRef.current !== audio) return;
      audioRef.current = null;
      setPreviewPlaying(false);
      setPreviewHint("试听播放失败，请再点一次");
    };
    setPreviewPlaying(true);
    try {
      const pending = audio.play();
      if (pending && typeof pending.then === "function") {
        pending.then(() => {
          if (audioRef.current !== audio) return;
        }).catch((err) => {
          if (audioRef.current !== audio) return;
          // pause() 打断还没开始的 play() 会以 AbortError 拒绝，不是浏览器拦截自动播放。
          if (err?.name === "AbortError") return;
          audioRef.current = null;
          try {
            audio.pause();
          } catch {
            // 播放被拦截后元素可能已不可用。
          }
          setPreviewPlaying(false);
          setPreviewHint("浏览器拦截了播放，请再点一次试听");
        });
      }
    } catch {
      audioRef.current = null;
      setPreviewPlaying(false);
      setPreviewHint("浏览器无法播放这段试听");
    }
  };

  // ── 贴底锚点条测连：只打 testTarget，不保存、不切换绑定，也不占用全局 busyTag ──
  const handleTestTarget = async () => {
    if (isReadonly || !showTestButton || !testTarget || testTarget.untestable || !testTarget.provider) return;
    const target = testTarget;
    const key = testTargetKey;
    const probe = slotSupportsModelProbe(slotId);
    if (!probe && !protocolSupportsHttpTest(target.provider.protocol)) return;
    const prevCtrl = testAbortRef.current;
    const controller = new AbortController();
    testAbortRef.current = controller;
    const gen = ++testRequestGenRef.current;
    setTestingTargetKey(key);
    releasePreviewAudio();
    setPreviewPlaying(false);
    setPreviewHint("");
    setTestResult(null);
    prevCtrl?.abort();
    const sameProviderTts = !pendingSelection
      || (isBound && currentBinding.provider_id === pendingSelection.providerId);
    const payload = slotId === "draw_image"
      ? {
        provider_id: target.provider.id,
        model_id: target.modelId,
        for_edit: Boolean(target.forEdit),
      }
      : slotId === "voice_tts"
        ? {
          provider_id: target.provider.id,
          model_id: target.modelId,
          extras: sameProviderTts
            ? buildVoiceTtsProbeExtras(target.provider, target.modelId, {
              voice: ttsVoiceDraft,
              speed: ttsSpeedDraft,
              prompt: ttsPromptDraft,
            })
            : {},
        }
        : { provider_id: target.provider.id, model_id: target.modelId };
    try {
      const res = probe
        ? await testAiSlotModel(slotId, payload, { signal: controller.signal })
        : await testAiProvider(
          { provider_id: target.provider.id },
          { signal: controller.signal },
        );
      if (gen !== testRequestGenRef.current || controller.signal.aborted) return;
      if (!res.ok || !res.data?.success) {
        setTestResult({ tone: "err", text: aiProviderErrorMessage(res) });
        return;
      }
      const r = res.data.result || {};
      const warning = typeof r.warning === "string" ? r.warning.trim() : "";
      const rawAudio = typeof r.audio_data_url === "string" ? r.audio_data_url : "";
      const audioDataUrl = PREVIEW_AUDIO_DATA_URL.test(rawAudio) ? rawAudio : "";
      const fallback = probe && slotId !== "draw_image"
        ? "模型可用"
        : "账号检查通过，未测试具体模型";
      const base = `${r.message || fallback}（${r.elapsed_ms ?? 0} ms）`;
      setTestResult({
        ok: true,
        tone: warning ? "warn" : "ok",
        text: warning ? `${base}· ${warning}` : base,
        ...(audioDataUrl ? { audioDataUrl } : {}),
      });
    } finally {
      if (testAbortRef.current === controller) {
        testAbortRef.current = null;
        setTestingTargetKey((current) => (current === key ? "" : current));
      }
    }
  };

  const renderModelRow = (provider, model, { mode = "matched", isMismatchPinned = false } = {}) => {
    const isActiveBound = Boolean(
      isBound
        && currentBinding.provider_id === provider.id
        && (effectiveForEdit
          ? currentBinding.extras?.edit_model_id === model.id
          : currentBinding.model_id === model.id),
    );
    const isPending = Boolean(
      pendingSelection
        && pendingSelection.providerId === provider.id
        && Boolean(pendingSelection.forEdit) === effectiveForEdit
        && pendingSelection.modelId === model.id,
    );
    const verdict = slotModelMatch(slotId, model, { forEdit: effectiveForEdit });
    const isDedicatedAudio = (slotId === "voice_asr" || slotId === "voice_tts")
      && isDedicatedAudioProtocolModel(model.id);
    const canPick = !isReadonly && provider.enabled && verdict === "match";
    const capOpen = editingCapModelId === model.id;
    const badges = buildCapabilityBadges(model, requiredCap);
    const ctxLabel = formatContextWindow(model.context_window);
    const brokenSlots = capOpen ? findBrokenSlotsForModel(snapshot, provider.id, model) : [];
    const modelState = isPending
      ? "pending"
      : isActiveBound
        ? (isRuntimeOverride ? "cloud-selected" : "active")
        : "idle";

    return (
      <div
        key={model.id}
        className={`ai-inline-model-row${isActiveBound ? " is-selected is-active" : ""}${isActiveBound && isRuntimeOverride ? " is-override" : ""}${isPending ? " is-pending" : ""}${capOpen ? " is-editing" : ""}${isMismatchPinned ? " is-mismatch" : ""}`}
        data-model-id={model.id}
        data-model-state={modelState}
      >
        <div className="ai-inline-model-main">
          <button
            type="button"
            className="ai-inline-model-pick"
            role="radio"
            aria-checked={isPending || (!pendingSelection && isActiveBound)}
            disabled={!canPick || Boolean(busyTag)}
            onClick={() => handleStageModel(provider, model.id)}
          >
            <span className="ai-inline-radio" aria-hidden="true">
              <Check size={11} strokeWidth={3} />
            </span>
            <span className="ai-inline-model-tx">
              <span className="ai-inline-model-id mono">{model.id}</span>
              {model.display_name && model.display_name !== model.id ? (
                <small className="ai-inline-model-sub">{model.display_name}</small>
              ) : null}
            </span>
            <span className="ai-inline-cap-badges">
              {ctxLabel ? <span className="ai-inline-cap-pill mono">{ctxLabel}</span> : null}
              {badges.map((b) => (
                <span key={b.key} className={`ai-inline-cap-pill${b.hit ? " is-hit" : ""}`}>
                  {b.label}
                </span>
              ))}
            </span>
          </button>

          {isDedicatedAudio ? (
            <span className="ai-inline-reason-pill" data-dedicated-protocol-tag="true">
              需要专用接口
            </span>
          ) : null}

          {isPending ? (
            <span className="ai-inline-pending-pill">待确认</span>
          ) : isActiveBound ? (
            verdict === "match" ? (
              isRuntimeOverride ? (
                <span className="ai-inline-cloud-selected">云端已选</span>
              ) : (
                <span className="ai-inline-inuse">正在用</span>
              )
            ) : (
              <span className="ai-inline-warn-pill">能力不符</span>
            )
          ) : null}

          {mode === "unknown" && !isReadonly && requiredCap && requiredCap !== "jev" && !isDedicatedAudio ? (
            <button
              type="button"
              className="btn btn-accent-soft btn-sm"
              disabled={Boolean(busyTag)}
              onClick={() => handleQuickMarkCapable(provider, model)}
            >
              标为能做{requiredCapLabel}
            </button>
          ) : null}

          {!isReadonly ? (
            <button
              type="button"
              className={`ai-inline-gear-btn${capOpen ? " is-open" : ""}`}
              aria-expanded={capOpen}
              disabled={Boolean(busyTag)}
              onClick={() => setEditingCapModelId(capOpen ? "" : model.id)}
            >
              <SlidersHorizontal size={12} aria-hidden="true" />
              <span>{capOpen ? "完成" : "改能力"}</span>
            </button>
          ) : null}
        </div>

        {capOpen ? (
          <ModelCapabilityEditor
            model={model}
            requiredCap={requiredCap}
            affectedBrokenSlots={brokenSlots}
            disabled={isReadonly}
            busy={Boolean(busyTag)}
            onToggleCap={(cap) => {
              const nextSet = new Set(effectiveModelCapabilities(model));
              if (nextSet.has(cap)) nextSet.delete(cap);
              else nextSet.add(cap);
              const nextOverrides = AI_CAPABILITY_KEYS.filter((k) => nextSet.has(k));
              void handleUpdateModelCaps(provider, model, nextOverrides, "");
            }}
            onResetOverrides={() => {
              void handleUpdateModelCaps(provider, model, null, `已恢复 ${model.id} 自动识别能力`);
            }}
          />
        ) : null}
      </div>
    );
  };

  // ── 槽位专属区渲染 ──
  const renderSlotExtras = () => {
    if (!isBound || !boundProvider || effectiveForEdit) return null;

    if (slotId === "draw_image") {
      const editPart = partitionSlotModels("draw_image", boundProvider, { forEdit: true });
      const currentGenModelObj = [...partitionSlotModels("draw_image", boundProvider).matched, ...(boundProvider.models || [])]
        .find((m) => m.id === currentBinding.model_id);
      const genSupportsEdit = Boolean(
        currentGenModelObj && slotModelMatch("draw_image", currentGenModelObj, { forEdit: true }) === "match",
      );
      const savedEditModel = currentBinding.extras?.edit_model_id || "";
      const allowedDialects = allowedImageDialectsForProtocol(boundProvider.protocol);
      const savedDialect = currentBinding.extras?.image_dialect || "auto";

      return (
        <div className="ai-inline-extras">
          <div className="ai-inline-extra-card">
            <div className="ai-inline-extra-head">
              <strong>参考改图模型</strong>
              <span className="ai-inline-note">留空则默认与生图用同一个模型</span>
            </div>
            {!genSupportsEdit && !savedEditModel ? (
              <p className="ai-inline-note is-warn" role="status">
                当前生图模型 {currentBinding.model_id} 未标注改图能力，建议在下方单独选一个可改图模型。
              </p>
            ) : null}
            <div className="ai-inline-extra-row">
              <select
                className="select-input"
                aria-label="参考改图模型"
                value={savedEditModel}
                disabled={isReadonly || Boolean(busyTag)}
                onChange={(e) => void handleSaveDrawEditModel(e.target.value)}
              >
                <option value="">跟随生图模型（{currentBinding.model_id}）</option>
                {savedEditModel && !editPart.matched.some((m) => m.id === savedEditModel) ? (
                  <option value={savedEditModel}>{savedEditModel}（当前已设）</option>
                ) : null}
                {editPart.matched.map((m) => (
                  <option key={m.id} value={m.id}>
                    {m.display_name && m.display_name !== m.id ? `${m.id} · ${m.display_name}` : m.id}
                  </option>
                ))}
              </select>
              {!isReadonly ? (
                <div className="ai-inline-inline-input">
                  <input
                    type="text"
                    className="text-input mono"
                    placeholder="或手填改图模型 ID"
                    value={editModelInput}
                    disabled={Boolean(busyTag)}
                    onChange={(e) => setEditModelInput(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") {
                        e.preventDefault();
                        void handleSaveDrawEditModel(editModelInput);
                      }
                    }}
                  />
                  <button
                    type="button"
                    className="btn btn-ghost btn-sm"
                    disabled={Boolean(busyTag) || editModelInput.trim() === savedEditModel}
                    onClick={() => void handleSaveDrawEditModel(editModelInput)}
                  >
                    使用这个改图模型
                  </button>
                </div>
              ) : null}
            </div>
            {allowedDialects.length > 1 ? (
              <details className="ai-inline-advanced">
                <summary>高级：出图方式</summary>
                <label className="ai-inline-field">
                  <span>接口方言</span>
                  <select
                    className="select-input"
                    aria-label="出图方式"
                    value={savedDialect}
                    disabled={isReadonly || Boolean(busyTag)}
                    onChange={(e) => void handleSaveDrawImageDialect(e.target.value)}
                  >
                    {allowedDialects.map((opt) => (
                      <option key={opt.id} value={opt.id}>{opt.label}</option>
                    ))}
                  </select>
                </label>
              </details>
            ) : null}
          </div>
        </div>
      );
    }

    if (slotId === "voice_tts") {
      if (pendingSelection && pendingProvider) {
        return (
          <div className="ai-inline-extras">
            <div className="ai-inline-extra-card is-pending-locked" data-tts-extras-locked="true">
              <div className="ai-inline-extra-head">
                <strong>声音参数</strong>
                <span className="ai-inline-pending-lock-hint">{isRuntimeOverride ? "保存后可设置音色与语速" : "确认切换模型后可设置音色与语速"}</span>
              </div>
            </div>
          </div>
        );
      }
      const speedFixed = boundProvider.protocol === "dashscope" && isDashscopeMultimodalTtsModel(currentBinding.model_id);
      const voicePlaceholder = boundProvider.protocol === "dashscope"
        ? "默认 Cherry"
        : boundProvider.protocol === "doubao_ws"
          ? "如 zh_female_vv_uranus_bigtts"
          : boundProvider.protocol === "edge_tts"
            ? "如 zh-CN-XiaoxiaoNeural"
            : boundProvider.protocol === "gpt_sovits"
              ? "服务端参考音频路径（IndexTTS 可填 default）"
              : boundProvider.protocol === "fish_audio"
                ? "Fish 音色 ID，留空用默认音色"
              : "默认 alloy";
      return (
        <div className="ai-inline-extras">
          <div className="ai-inline-extra-card">
            <div className="ai-inline-extra-head">
              <strong>声音参数</strong>
              {!isReadonly ? (
                <button
                  type="button"
                  className="btn btn-primary btn-sm"
                  disabled={Boolean(busyTag) || !ttsExtrasDirty}
                  onClick={() => void handleSaveVoiceTtsExtras()}
                >
                  保存声音设置
                </button>
              ) : null}
            </div>
            <div className="ai-inline-extra-grid">
              {boundProvider.protocol === "elevenlabs" ? (
                <ElevenLabsVoiceField
                  key={boundProvider.id}
                  providerId={boundProvider.id}
                  value={ttsVoiceDraft}
                  disabled={isReadonly || Boolean(busyTag)}
                  onChange={(voice) => {
                    setTtsVoiceDraft(voice);
                    setTtsExtrasDirty(true);
                  }}
                />
              ) : boundProvider.protocol === "deepgram" ? null : (
                <label className="ai-inline-field">
                  <span>音色</span>
                  <input
                    type="text"
                    className="text-input"
                    value={ttsVoiceDraft}
                    placeholder={voicePlaceholder}
                    disabled={isReadonly || Boolean(busyTag)}
                    onChange={(e) => {
                      setTtsVoiceDraft(e.target.value);
                      setTtsExtrasDirty(true);
                    }}
                  />
                </label>
              )}
              <label className="ai-inline-field">
                <span>语速（0.5 ～ 2.0）</span>
                <input
                  type="number"
                  className="text-input"
                  min="0.5"
                  max="2.0"
                  step="0.05"
                  value={speedFixed ? "" : ttsSpeedDraft}
                  placeholder={speedFixed ? "当前模型固定语速" : "1.0"}
                  disabled={isReadonly || Boolean(busyTag) || speedFixed}
                  onChange={(e) => {
                    setTtsSpeedDraft(e.target.value);
                    setTtsExtrasDirty(true);
                  }}
                />
              </label>
            </div>
            {boundProvider.protocol === "gpt_sovits" ? (
              <label className="ai-inline-field">
                <span>参考原话（可选，最多 500 字）</span>
                <input
                  type="text"
                  className="text-input"
                  value={ttsPromptDraft}
                  placeholder="填参考音频里说的那句话（IndexTTS 可留空）"
                  disabled={isReadonly || Boolean(busyTag)}
                  onChange={(e) => {
                    setTtsPromptDraft(e.target.value);
                    setTtsExtrasDirty(true);
                  }}
                />
              </label>
            ) : null}
            {boundProvider.protocol === "deepgram" ? (
              <p className="ai-inline-note is-warn">Deepgram 只有英文朗读，念不了中文；换音色请在上方换模型。</p>
            ) : null}
            {boundProvider.protocol === "elevenlabs" ? (
              <p className="ai-inline-note">语速实际范围 0.7 ～ 1.2；免费账号用不了音色库里的音色，提示用不了时请刷新后另选。</p>
            ) : null}
            {speedFixed ? (
              <p className="ai-inline-note">该模型仅支持系统音色，语速调节不生效。</p>
            ) : null}
          </div>
        </div>
      );
    }

    if (slotAllowsFallback(slotId, effectiveCatalog)) {
      const fb = currentBinding.fallback || null;
      const fbValue = fb?.provider_id && fb?.model_id ? `${fb.provider_id}|${fb.model_id}` : "";
      const fbProv = fb?.provider_id ? selectProviderById(providers, fb.provider_id) : null;
      const eligibleGroups = providers
        .filter((p) => (
          p.enabled
          && isProviderAllowedForSlot(slotId, p, effectiveCatalog)
          && (p.has_key || p.key_requirement === "optional")
        ))
        .map((p) => {
          const models = partitionSlotModels(slotId, p).matched.filter(
            (m) => !(p.id === boundProvider.id && m.id === currentBinding.model_id),
          );
          return { provider: p, models };
        })
        .filter((g) => g.models.length > 0);
      const hasSavedOptionInGroups = !fbValue || eligibleGroups.some(
        (g) => g.provider.id === fb.provider_id && g.models.some((m) => m.id === fb.model_id),
      );
      const isCloudEgressActive = Boolean(fbProv && isFallbackCloudEgress(boundProvider, fbProv));
      const showReasoningWarning = slotId === "draw_text" && isReasoningModelSelected(boundProvider, currentBinding.model_id);

      return (
        <div className="ai-inline-extras">
          {showReasoningWarning ? (
            <p className="ai-inline-note is-warn" role="note">
              当前为深度思考模型，画板文本生成可能较慢，易触发超时；日常建议优先选轻量对话模型。
            </p>
          ) : null}
          <div className="ai-inline-extra-card">
            <div className="ai-inline-extra-head">
              <strong>单层备用大模型</strong>
              <span className="ai-inline-note">主模型出错时顶上一次</span>
            </div>
            <label className="ai-inline-field">
              <span>主模型出错时改用</span>
              <select
                className="select-input"
                aria-label="单层备用大模型"
                value={fbValue}
                disabled={isReadonly || Boolean(busyTag)}
                onChange={(e) => void handleSelectFallback(e.target.value)}
              >
                <option value="">不设备用</option>
                {!hasSavedOptionInGroups && fbValue ? (
                  <option value={fbValue}>
                    {fbProv?.name || fb.provider_id} · {fb.model_id}（当前已设）
                  </option>
                ) : null}
                {eligibleGroups.map(({ provider: p, models }) => (
                  <optgroup key={p.id} label={p.name}>
                    {models.map((m) => (
                      <option key={`${p.id}|${m.id}`} value={`${p.id}|${m.id}`}>
                        {m.id}
                      </option>
                    ))}
                  </optgroup>
                ))}
              </select>
            </label>
            {isCloudEgressActive ? (
              <p className="ai-inline-note is-warn">
                已确认：本机主模型出错时，本次请求会切换到云端「{fbProv.name}」。
              </p>
            ) : null}
            <p className="ai-inline-note">只切换一层；已经开始回复或执行过工具后不会触发切换，避免重复动作。</p>
          </div>
        </div>
      );
    }

    return null;
  };

  // ── 渲染主体 ──
  const showVendorPanel = !effectiveForEdit && (vendorPickerOpen || (!activeProvider && !loading));
  const hasActivePendingDraft = Boolean(pendingSelection && pendingProvider);
  const showAnchorBar = Boolean((!showVendorPanel && activeProvider) || hasActivePendingDraft);
  const showPickerBody = Boolean(!showVendorPanel && activeProvider && !pickerCollapsed);
  const totalModelsOnProvider = Array.isArray(activeProvider?.models) ? activeProvider.models.length : 0;
  const trimmedModelQuery = modelQuery.trim();
  const showFamilyToggle = !trimmedModelQuery && partition.matched.length > 24;
  const latestFilter = useMemo(() => {
    if (!showFamilyToggle) {
      return { visible: partition.matched, collapsedCount: 0 };
    }
    const pinnedIds = new Set([activeBoundModelId, pendingModelIdOnActiveProvider].filter(Boolean));
    return filterLatestPerFamily(partition.matched, { pinnedIds });
  }, [showFamilyToggle, partition.matched, activeBoundModelId, pendingModelIdOnActiveProvider]);
  const displayedMatched = showFamilyToggle && !showAllFamilies
    ? latestFilter.visible
    : partition.matched;
  const collapsedOldCount = showFamilyToggle && !showAllFamilies ? latestFilter.collapsedCount : 0;
  const matchedMakerGroups = useMemo(
    () => groupModelsByMaker(displayedMatched),
    [displayedMatched],
  );
  const useCompactPills = displayedMatched.length > 12;
  const queryExistsExact = Boolean(
    trimmedModelQuery
      && [...partition.matched, ...partition.unknown, ...partition.hidden]
        .some((m) => m.id.toLowerCase() === trimmedModelQuery.toLowerCase()),
  );
  const effectiveUnknownOpen = Boolean(unknownOpen || trimmedModelQuery);

  const activeGroupSummary = useMemo(() => {
    if (!activeBoundModelId) return null;
    const obj = displayedMatched.find((m) => m.id === activeBoundModelId) || null;
    return {
      modelId: activeBoundModelId,
      label: obj ? modelShortDisplayName(obj) : modelShortDisplayName(activeBoundModelId),
      badgeLabel: isRuntimeOverride ? "云端已选" : "正在用",
      isOverride: isRuntimeOverride,
    };
  }, [activeBoundModelId, displayedMatched, isRuntimeOverride]);

  const pendingGroupSummary = useMemo(() => {
    if (!pendingModelIdOnActiveProvider) return null;
    const obj = displayedMatched.find((m) => m.id === pendingModelIdOnActiveProvider) || null;
    return {
      modelId: pendingModelIdOnActiveProvider,
      label: obj ? modelShortDisplayName(obj) : modelShortDisplayName(pendingModelIdOnActiveProvider),
    };
  }, [pendingModelIdOnActiveProvider, displayedMatched]);

  const anchorModelIdsForGroups = useMemo(
    () => [activeBoundModelId, pendingModelIdOnActiveProvider].filter(Boolean),
    [activeBoundModelId, pendingModelIdOnActiveProvider],
  );

  const revealModelIdsForGroups = useMemo(
    () => [pendingModelIdOnActiveProvider, activeBoundModelId].filter(Boolean),
    [pendingModelIdOnActiveProvider, activeBoundModelId],
  );

  const ensureMakersExpandedForModels = (provider, modelIds) => {
    if (!provider?.id || !Array.isArray(modelIds) || modelIds.length === 0) return;
    const cleanIds = modelIds.filter(Boolean);
    if (cleanIds.length === 0) return;
    const full = partitionSlotModels(slotId, provider, { forEdit: effectiveForEdit });
    const modelMap = new Map(
      [...full.matched, ...full.unknown, ...full.hidden].map((m) => [m.id, m]),
    );
    const makers = [...new Set(cleanIds.map((id) => inferModelMaker(modelMap.get(id) || id)))];
    setMakerManualByProvider((prev) => {
      const curr = prev[provider.id] || {};
      let changed = false;
      const next = { ...curr };
      for (const maker of makers) {
        if (next[maker] !== true) {
          next[maker] = true;
          changed = true;
        }
      }
      return changed ? { ...prev, [provider.id]: next } : prev;
    });
  };

  const collapsePicker = () => {
    setPickerCollapsed(true);
    setRevealAnchorNonce(0);
  };

  const handleExpandPicker = () => {
    setPickerCollapsed(false);
    setVendorPickerOpen(false);
    const targetProvId = effectiveForEdit
      ? (boundProvider?.id || "")
      : (pendingSelection?.providerId || (isBound ? currentBinding.provider_id : "") || activeProvider?.id || "");
    if (!effectiveForEdit && targetProvId && slotProviders.some((p) => p.id === targetProvId)) {
      setSelectedProviderId(targetProvId);
    }
    const targetProv = selectProviderById(providers, targetProvId);
    if (targetProv) {
      const targetModelIds = [];
      if (pendingSelection && pendingSelection.providerId === targetProv.id && Boolean(pendingSelection.forEdit) === effectiveForEdit && pendingSelection.modelId) {
        targetModelIds.push(pendingSelection.modelId);
      }
      if (isBound && currentBinding.provider_id === targetProv.id) {
        const boundId = effectiveForEdit ? (currentBinding.extras?.edit_model_id || "") : (currentBinding.model_id || "");
        if (boundId) targetModelIds.push(boundId);
      }
      ensureMakersExpandedForModels(targetProv, targetModelIds);
    }
    setRevealAnchorNonce((n) => n + 1);
  };

  const renderCompactPill = (provider, model, duplicateNames) => {
    const isActiveBound = Boolean(
      isBound
        && currentBinding.provider_id === provider.id
        && (effectiveForEdit
          ? currentBinding.extras?.edit_model_id === model.id
          : currentBinding.model_id === model.id),
    );
    const isPending = Boolean(
      pendingSelection
        && pendingSelection.providerId === provider.id
        && Boolean(pendingSelection.forEdit) === effectiveForEdit
        && pendingSelection.modelId === model.id,
    );
    const verdict = slotModelMatch(slotId, model, { forEdit: effectiveForEdit });
    const canPick = !isReadonly && provider.enabled && verdict === "match";
    const capOpen = editingCapModelId === model.id;
    const shortName = modelShortDisplayName(model);
    const isDuplicate = duplicateNames.has(shortName.toLowerCase());
    const ctxLabel = formatContextWindow(model.context_window);
    const capTags = compactModelCapTags(model, { slotId, forEdit: effectiveForEdit, inDrawer: false });
    const fullTitle = modelFullCapSummary(model);
    const modelState = isPending
      ? "pending"
      : isActiveBound
        ? (isRuntimeOverride ? "cloud-selected" : "active")
        : "idle";

    return (
      <div
        key={model.id}
        className={`ai-inline-mpill${isActiveBound ? " is-selected is-active" : ""}${isActiveBound && isRuntimeOverride ? " is-override" : ""}${isPending ? " is-pending" : ""}${capOpen ? " is-editing" : ""}`}
        data-model-id={model.id}
        data-model-state={modelState}
        data-compact-pill="true"
      >
        <button
          type="button"
          className="ai-inline-mpill-pick"
          role="radio"
          aria-checked={isPending || (!pendingSelection && isActiveBound)}
          title={fullTitle}
          aria-label={fullTitle}
          disabled={!canPick || Boolean(busyTag)}
          onClick={() => handleStageModel(provider, model.id)}
        >
          {isPending ? (
            <span className="ai-inline-mpill-check is-pending" aria-hidden="true">
              <Check size={10} strokeWidth={3.2} />
            </span>
          ) : isActiveBound ? (
            <span className={`ai-inline-mpill-check${isRuntimeOverride ? " is-override" : " is-active"}`} aria-hidden="true">
              <Check size={10} strokeWidth={3.2} />
            </span>
          ) : null}
          <span className="ai-inline-mpill-name">{shortName}</span>
          {capTags.length > 0 ? (
            <span className="ai-inline-mpill-caps" data-compact-caps={capTags.join(",")}>
              {capTags.join(" · ")}
            </span>
          ) : null}
          {isDuplicate && model.id !== shortName ? (
            <span className="ai-inline-mpill-disambig mono" data-disambig-id={model.id}>
              {model.id}
            </span>
          ) : null}
          {ctxLabel ? <span className="ai-inline-mpill-ctx mono">{ctxLabel}</span> : null}
          {isPending ? <span className="ai-inline-mpill-tag is-pending">待确认</span> : null}
        </button>
        {!isReadonly ? (
          <button
            type="button"
            className={`ai-inline-mpill-cap-btn${capOpen ? " is-open" : ""}`}
            aria-expanded={capOpen}
            aria-label={`修改 ${model.id} 能力`}
            title={capOpen ? "收起能力编辑" : "修改能力"}
            disabled={Boolean(busyTag)}
            onClick={() => setEditingCapModelId(capOpen ? "" : model.id)}
          >
            <SlidersHorizontal size={11} aria-hidden="true" />
          </button>
        ) : null}
      </div>
    );
  };

  const renderUnsupportedProvidersHint = () => {
    if (unsupportedSavedProviders.length === 0) return null;
    const keyed = unsupportedSavedProviders.filter((p) => p.has_key);
    const keyless = unsupportedSavedProviders.filter((p) => !p.has_key);
    const noun = slotServiceNoun(slotId);
    let text = "";
    if (keyed.length > 0 && keyless.length === 0) {
      text = `${keyed.map((p) => p.name).join("、")} 已存密钥，但 MOSS 的${noun}接不了它们的接口`;
    } else if (keyed.length === 0 && keyless.length > 0) {
      text = `${keyless.map((p) => p.name).join("、")} 已接入，但 MOSS 的${noun}接不了它们的接口`;
    } else {
      text = `${keyed.map((p) => p.name).join("、")} 已存密钥、${keyless.map((p) => p.name).join("、")} 已接入，但 MOSS 的${noun}接不了它们的接口`;
    }
    return (
      <p className="ai-inline-unsupported-hint" data-unsupported-providers-hint="true">
        <Info size={13} aria-hidden="true" />
        <span>{text}</span>
      </p>
    );
  };

  const renderSlotTestControl = () => {
    if (!showTestButton || isReadonly || !testTarget) return null;
    const probe = slotSupportsModelProbe(slotId);
    const accountOnly = !probe || slotId === "draw_image";
    const idleLabel = accountOnly ? "检查账号" : "测试这个模型";
    const testingThisTarget = Boolean(testTargetKey && testingTargetKey === testTargetKey);
    if (testTarget.untestable || !testTarget.provider) {
      return (
        <button
          type="button"
          className="btn btn-ghost btn-sm"
          data-slot-test-btn="true"
          data-slot-test-blocked="true"
          data-test-provider-id={testTarget.provider?.id || ""}
          data-test-model-id={testTarget.modelId || ""}
          data-test-for-edit={testTarget.forEdit ? "true" : "false"}
          disabled
          title={testTarget.untestableReason || "当前待确认目标暂不可测"}
        >
          <Wifi size={13} aria-hidden="true" />
          <span>{idleLabel}</span>
        </button>
      );
    }
    const httpOk = protocolSupportsHttpTest(testTarget.provider.protocol);
    if (!probe && !httpOk) {
      return (
        <span className="ai-inline-anchor-test-hint" data-slot-test-unsupported="true">
          该协议暂不支持免费检查，请在语音中心试说或试听验证
        </span>
      );
    }
    const defaultTitle = !probe
      ? "仅发 1 次免费只读请求检查该服务商账号"
      : slotId === "draw_image"
        ? "免费检查账号与列表，不自动生成测试图（避免产生费用）"
        : slotProbeTitle(slotId, testTarget.provider.protocol);
    return (
      <button
        type="button"
        className="btn btn-ghost btn-sm"
        data-slot-test-btn="true"
        data-slot-test-running={testingThisTarget ? "true" : "false"}
        data-test-provider-id={testTarget.provider.id}
        data-test-model-id={testTarget.modelId}
        data-test-for-edit={testTarget.forEdit ? "true" : "false"}
        disabled={Boolean(busyTag) && !testingThisTarget}
        title={testingThisTarget ? "停止这次测试" : (testHint || defaultTitle)}
        onClick={() => {
          if (testingThisTarget) {
            stopSlotTest();
            return;
          }
          void handleTestTarget();
        }}
      >
        {testingThisTarget ? <span className="ai-inline-spin" aria-hidden="true" /> : <Wifi size={13} aria-hidden="true" />}
        <span>{testingThisTarget ? "停止测试" : idleLabel}</span>
      </button>
    );
  };

  const renderAnchorBar = () => {
    if (!showAnchorBar) return null;
    const isConfirming = busyTag === `bind-${slotId}`;
    const hasPending = Boolean(pendingSelection && pendingProvider);
    const currentModelText = isBound && boundProvider
      ? (effectiveForEdit
        ? (currentBinding.extras?.edit_model_id
          ? `${boundProvider.name} · ${currentBinding.extras.edit_model_id}`
          : `${boundProvider.name} · 跟随生图（${currentBinding.model_id}）`)
        : `${boundProvider.name} · ${currentBinding.model_id}`)
      : "未设置";
    const pendingTargetText = hasPending
      ? (pendingSelection.forEdit && !pendingSelection.modelId
        ? `跟生图用同一个模型（${currentBinding.model_id}）`
        : `${pendingProvider.name} · ${pendingSelection.modelId}`)
      : "";
    const anchorState = hasPending
      ? "pending"
      : isBound && boundProvider
        ? (isRuntimeOverride ? "override" : "active")
        : "unbound";
    const confirmDisabled = Boolean(
      isReadonly
        || busyTag
        || !pendingProvider?.enabled
        || pendingPlan?.error,
    );
    const switchToCloudDisabled = Boolean(
      runtimeOverride?.switching
        || runtimeOverride?.switchDisabled
        || busyTag,
    );
    const switchDisabledReason = runtimeOverride?.canSwitchToCloud && runtimeOverride?.switchDisabled
      ? String(runtimeOverride.switchDisabledReason || "").trim()
      : "";
    const anchorErrorText = errorMsg
      || (hasPending ? (pendingPlan?.error || (!pendingProvider?.enabled ? `服务商「${pendingProvider.name}」已停用，请先重新启用或取消` : "")) : "");

    return (
      <div
        ref={anchorBarRef}
        className={`ai-inline-anchor-bar is-${anchorState}${nudgeActive ? " is-nudged" : ""}${pickerCollapsed ? " is-collapsed-picker" : ""}`}
        data-anchor-bar={slotId}
        data-anchor-state={anchorState}
      >
        <div className="ai-inline-anchor-main">
          {hasPending ? (
            <>
              <div className="ai-inline-anchor-info">
                <div className="ai-inline-anchor-line">
                  <span className="ai-inline-anchor-badge is-pending">待确认</span>
                  <strong className="ai-inline-anchor-primary" title={pendingTargetText}>
                    {isRuntimeOverride ? "将保存为云端模型" : "将换成"} {pendingTargetText}
                  </strong>
                </div>
                <span className="ai-inline-anchor-sub">当前：{currentModelText}</span>
              </div>
              <div className="ai-inline-anchor-actions">
                {renderSlotTestControl()}
                <button
                  type="button"
                  className="btn btn-primary btn-sm ai-inline-confirm-btn"
                  data-confirm-model-btn="true"
                  disabled={confirmDisabled}
                  title="快捷键：⌘/Ctrl + Enter"
                  onClick={() => void handleConfirmPending()}
                >
                  {isConfirming ? <span className="ai-inline-spin" aria-hidden="true" /> : null}
                  <span>
                    {isConfirming
                      ? (isRuntimeOverride ? "正在保存…" : "正在切换…")
                      : (isRuntimeOverride ? "保存为云端模型" : "使用这个模型")}
                  </span>
                </button>
                {isRuntimeOverride ? <span className="ai-inline-anchor-sub" data-save-only-note="true">暂不切换</span> : null}
                <button
                  type="button"
                  className="btn btn-ghost btn-sm"
                  data-cancel-model-btn="true"
                  disabled={Boolean(busyTag)}
                  title="快捷键：Esc"
                  onClick={() => {
                    setPendingSelection(null);
                    setErrorMsg("");
                  }}
                >
                  取消
                </button>
              </div>
            </>
          ) : isBound && boundProvider ? (
            <>
              <div className="ai-inline-anchor-info">
                <div className="ai-inline-anchor-line">
                  <span className={`ai-inline-anchor-badge${isRuntimeOverride ? " is-override" : " is-active"}`}>
                    {isRuntimeOverride ? "云端已选" : "正在用"}
                  </span>
                  <strong className="ai-inline-anchor-primary" title={currentModelText}>
                    {currentModelText}
                  </strong>
                </div>
                {isRuntimeOverride ? (
                  <span className="ai-inline-anchor-sub">
                    当前实际用 {runtimeOverride.label}
                    {runtimeOverride.detail ? `（${runtimeOverride.detail}）` : ""}
                    {switchDisabledReason ? ` · ${switchDisabledReason}` : ""}
                  </span>
                ) : null}
              </div>
              <div className="ai-inline-anchor-actions">
                {renderSlotTestControl()}
                {isRuntimeOverride && runtimeOverride.canSwitchToCloud && onSwitchToCloud && !isReadonly ? (
                  <button
                    type="button"
                    className="btn btn-ghost btn-sm"
                    data-switch-to-cloud-btn="true"
                    disabled={switchToCloudDisabled}
                    title={runtimeOverride.switchDisabledReason || undefined}
                    onClick={() => {
                      if (!switchToCloudDisabled) void onSwitchToCloud();
                    }}
                  >
                    {runtimeOverride.switching ? <span className="ai-inline-spin" aria-hidden="true" /> : null}
                    <span>{runtimeOverride.switching ? "切换中…" : "使用云端模型"}</span>
                  </button>
                ) : null}
                <button
                  type="button"
                  className="btn btn-ghost btn-sm"
                  data-toggle-picker-btn="true"
                  aria-expanded={!pickerCollapsed}
                  onClick={() => (pickerCollapsed ? handleExpandPicker() : collapsePicker())}
                >
                  <span>{pickerCollapsed ? "换模型" : "收起模型"}</span>
                </button>
              </div>
            </>
          ) : (
            <>
              <div className="ai-inline-anchor-info">
                <div className="ai-inline-anchor-line">
                  <span className="ai-inline-anchor-badge is-unbound">未设置</span>
                  <strong className="ai-inline-anchor-primary">还没选模型</strong>
                </div>
                {isRuntimeOverride ? (
                  <span className="ai-inline-anchor-sub">
                    当前实际用 {runtimeOverride.label}
                    {runtimeOverride.detail ? `（${runtimeOverride.detail}）` : ""}
                    {switchDisabledReason ? ` · ${switchDisabledReason}` : ""}
                  </span>
                ) : null}
              </div>
              <div className="ai-inline-anchor-actions">
                {renderSlotTestControl()}
                {isRuntimeOverride && runtimeOverride.canSwitchToCloud && onSwitchToCloud && !isReadonly ? (
                  <button
                    type="button"
                    className="btn btn-ghost btn-sm"
                    data-switch-to-cloud-btn="true"
                    disabled={switchToCloudDisabled}
                    title={runtimeOverride.switchDisabledReason || undefined}
                    onClick={() => {
                      if (!switchToCloudDisabled) void onSwitchToCloud();
                    }}
                  >
                    {runtimeOverride.switching ? <span className="ai-inline-spin" aria-hidden="true" /> : null}
                    <span>{runtimeOverride.switching ? "切换中…" : "使用云端模型"}</span>
                  </button>
                ) : null}
                <button
                  type="button"
                  className="btn btn-ghost btn-sm"
                  data-toggle-picker-btn="true"
                  aria-expanded={!pickerCollapsed}
                  onClick={() => (pickerCollapsed ? handleExpandPicker() : collapsePicker())}
                >
                  <span>{pickerCollapsed ? "选模型" : "收起模型"}</span>
                </button>
              </div>
            </>
          )}
        </div>

        {hasPending && pendingPlan?.warnings?.length > 0 ? (
          <div className="ai-inline-anchor-warn" role="status" data-anchor-warnings="true">
            <AlertTriangle size={13} aria-hidden="true" />
            <span>{pendingPlan.warnings.join("；")}</span>
          </div>
        ) : null}

        {anchorErrorText ? (
          <div className="ai-inline-anchor-err" role="alert">
            <AlertTriangle size={13} aria-hidden="true" />
            <span>{anchorErrorText}</span>
          </div>
        ) : null}

        {statusMsg ? (
          <div className="ai-inline-anchor-status" role="status">
            <CheckCircle2 size={13} className="ai-inline-ico-ok" aria-hidden="true" />
            <span className="ai-inline-keybar-grow">{statusMsg}</span>
            {lastUndoBinding && !isReadonly ? (
              <button
                type="button"
                className="ai-inline-link-accent"
                disabled={Boolean(busyTag)}
                onClick={() => void handleUndoLastSwitch()}
              >
                撤销
              </button>
            ) : null}
          </div>
        ) : null}

        {voiceSync?.applied_mode === "pending" ? (
          <div className={`ai-inline-anchor-sync${voiceSyncTimedOut ? " is-warn" : ""}`} role="status">
            {voiceSyncTimedOut ? (
              <>
                <span>语音服务热同步等待超时，请手动刷新检查。</span>
                <button type="button" className="btn btn-ghost btn-sm" onClick={() => void retryVoiceSyncPoll()}>
                  立即刷新
                </button>
              </>
            ) : (
              <>
                <span className="ai-inline-spin" aria-hidden="true" />
                <span>语音服务正在同步最新模型配置…</span>
              </>
            )}
          </div>
        ) : null}

        {testResult ? (
          <div
            className={
              testResult.tone === "ok"
                ? "ai-inline-anchor-status"
                : testResult.tone === "warn"
                  ? "ai-inline-anchor-warn"
                  : "ai-inline-anchor-err"
            }
            role={testResult.tone === "err" ? "alert" : "status"}
            data-slot-test-result={testResult.tone}
          >
            {testResult.tone === "ok"
              ? <CheckCircle2 size={13} className="ai-inline-ico-ok" aria-hidden="true" />
              : <AlertTriangle size={13} aria-hidden="true" />}
            <span className="ai-inline-anchor-test-copy">
              <span>{testResult.text}</span>
              {isRuntimeOverride ? (
                <span className="ai-inline-anchor-test-cloud" data-slot-test-cloud-note="true">
                  （本次测的是云端已选模型，不是当前运行的本地模型）
                </span>
              ) : null}
            </span>
            {testResult.ok && testResult.audioDataUrl && PREVIEW_AUDIO_DATA_URL.test(testResult.audioDataUrl) ? (
              <button
                type="button"
                className="btn btn-ghost btn-sm ai-inline-preview-btn"
                data-slot-test-preview="true"
                aria-pressed={previewPlaying}
                title={previewPlaying ? "停止试听" : "试听刚才合成的声音"}
                onClick={() => {
                  if (previewPlaying) {
                    releasePreviewAudio();
                    setPreviewPlaying(false);
                    setPreviewHint("");
                    return;
                  }
                  startPreview(testResult.audioDataUrl);
                }}
              >
                <Volume2 size={13} aria-hidden="true" />
                <span>{previewPlaying ? "停止" : "试听"}</span>
              </button>
            ) : null}
            {previewHint ? (
              <span className="ai-inline-preview-hint" data-slot-test-preview-hint="true">{previewHint}</span>
            ) : null}
          </div>
        ) : null}
      </div>
    );
  };

  return (
    <div
      ref={rootRef}
      tabIndex={-1}
      className={`ai-inline-cfg${compact ? " is-compact" : ""}${isReadonly ? " is-readonly" : ""}`}
      data-slot-configurator={slotId}
      data-slot-dirty={draftPayload.dirty ? "true" : "false"}
      data-picker-collapsed={pickerCollapsed ? "true" : "false"}
    >
      {isReadonly ? (
        <div className="ai-inline-readonly-banner" role="note">
          <ShieldAlert size={14} aria-hidden="true" />
          <span>模型与密钥仅支持在电脑端主窗口修改。</span>
        </div>
      ) : null}

      {loading && !snapshot ? (
        <div className="ai-inline-loading">
          <span className="ai-inline-spin" aria-hidden="true" />
          <span>正在加载可用服务商与模型…</span>
        </div>
      ) : null}

      {storeError && !forbidden ? (
        <p className="ai-inline-note is-warn" role="alert">{storeError}</p>
      ) : null}

      {!showAnchorBar && errorMsg ? (
        <p className="ai-inline-note is-warn" role="alert">{errorMsg}</p>
      ) : null}

      {!showAnchorBar && statusMsg ? (
        <div className="ai-inline-status-bar" role="status">
          <CheckCircle2 size={14} className="ai-inline-ico-ok" aria-hidden="true" />
          <span className="ai-inline-keybar-grow">{statusMsg}</span>
          {lastUndoBinding && !isReadonly ? (
            <button
              type="button"
              className="ai-inline-link-accent"
              disabled={Boolean(busyTag)}
              onClick={() => void handleUndoLastSwitch()}
            >
              撤销
            </button>
          ) : null}
        </div>
      ) : null}

      {!showAnchorBar && voiceSync?.applied_mode === "pending" ? (
        <div className={`ai-inline-sync-bar${voiceSyncTimedOut ? " is-warn" : ""}`} role="status">
          {voiceSyncTimedOut ? (
            <>
              <span>语音服务热同步等待超时，请手动刷新检查。</span>
              <button type="button" className="btn btn-ghost btn-sm" onClick={() => void retryVoiceSyncPoll()}>
                立即刷新
              </button>
            </>
          ) : (
            <>
              <span className="ai-inline-spin" aria-hidden="true" />
              <span>语音服务正在同步最新模型配置…</span>
            </>
          )}
        </div>
      ) : null}

      {/* 1. 选厂商胶囊行（draw_image 改图独立模式共用生图服务商，不另切服务商） */}
      {!effectiveForEdit ? (
        <>
          <div className="ai-inline-pills" role="group" aria-label={`${slotDef?.label || slotId} 服务商`}>
            {slotProviders.map((prov) => {
              const active = !showVendorPanel && activeProvider?.id === prov.id;
              const hasPendingHere = Boolean(pendingSelection && pendingSelection.providerId === prov.id);
              const vid = resolveProviderVendorId(prov, effectiveCatalog);
              return (
                <button
                  key={prov.id}
                  type="button"
                  className={`ai-inline-pill${active ? " is-on" : ""}${active && pickerCollapsed ? " is-collapsed" : ""}${hasPendingHere ? " has-pending" : ""}`}
                  aria-pressed={active}
                  aria-expanded={active ? !pickerCollapsed : undefined}
                  title={active ? (pickerCollapsed ? "点击展开模型列表" : "再次点击收起模型列表") : undefined}
                  onClick={() => {
                    if (active) {
                      if (pickerCollapsed) {
                        setPickerCollapsed(false);
                      } else {
                        collapsePicker();
                      }
                      return;
                    }
                    setSelectedProviderId(prov.id);
                    setVendorPickerOpen(false);
                    setPickerCollapsed(false);
                    setModelQuery("");
                    setShowAllFamilies(false);
                    setEditingCapModelId("");
                    setErrorMsg("");
                  }}
                >
                  <VendorMark vendorId={vid} />
                  <span>{prov.name}</span>
                  {prov.has_key ? (
                    <span className="ai-inline-pill-key" title="已存密钥">
                      <KeyRound size={12} aria-hidden="true" />
                    </span>
                  ) : null}
                  {hasPendingHere ? (
                    <span className="ai-inline-pill-pending-dot" title="有待确认模型" aria-hidden="true" />
                  ) : null}
                  {!prov.enabled ? <span className="ai-inline-pill-off">已停用</span> : null}
                  {active ? (
                    <span className={`ai-inline-pill-caret${pickerCollapsed ? " is-collapsed" : ""}`} aria-hidden="true">
                      <ChevronUp size={13} />
                    </span>
                  ) : null}
                </button>
              );
            })}
            {!isReadonly ? (
              <button
                type="button"
                className={`ai-inline-pill is-more${showVendorPanel ? " is-on" : ""}`}
                aria-expanded={showVendorPanel}
                onClick={() => {
                  setVendorPickerOpen((prev) => {
                    const next = !prev;
                    if (next) setPickerCollapsed(false);
                    return next;
                  });
                  setErrorMsg("");
                }}
              >
                {showVendorPanel && activeProvider ? <X size={14} aria-hidden="true" /> : <Plus size={14} aria-hidden="true" />}
                <span>
                  {showVendorPanel && activeProvider
                    ? "收起"
                    : filterLocalGatewayOnly === true
                      ? "其他本机服务"
                      : "更多厂商"}
                </span>
              </button>
            ) : null}
          </div>
          {renderUnsupportedProvidersHint()}
        </>
      ) : null}

      {/* 2. 更多厂商分组搜索 & 首次接入表单 */}
      {showVendorPanel ? (
        <VendorConnectFlow
          slotId={slotId}
          catalog={effectiveCatalog}
          snapshot={snapshot}
          providers={providers}
          filterLocalGatewayOnly={filterLocalGatewayOnly}
          disabled={isReadonly}
          busy={Boolean(busyTag)}
          showFooterLink={!isReadonly}
          onOpenKeyManager={onOpenKeyManager}
          onCancel={activeProvider ? () => setVendorPickerOpen(false) : undefined}
          onSelectExisting={(prov) => {
            setSelectedProviderId(prov.id);
            setVendorPickerOpen(false);
            setPickerCollapsed(false);
            setModelQuery("");
            setErrorMsg("");
          }}
          onCreatedProvider={async (created, createRes, refreshRes, note) => {
            await notifyAfterMutation(refreshRes?.ok ? refreshRes : createRes);
            if (created?.id) {
              setSelectedProviderId(created.id);
              setVendorPickerOpen(false);
              setPickerCollapsed(false);
            }
            setStatusMsg(note || "已接入新服务商");
          }}
        />
      ) : null}

      {/* 3. draw_image 独立改图但尚未选生图模型时的空态 */}
      {effectiveForEdit && !activeProvider ? (
        <div className="ai-inline-empty">
          <strong>请先选定生图服务商与模型</strong>
          <span>参考改图与生图共用同一家服务商与密钥。</span>
        </div>
      ) : null}

      {/* 4. 选中服务商且未收起外层模型区：原地密钥区 + 能力真筛选模型列表 + 底部轻操作栏 */}
      {showPickerBody ? (
        <>
          <InlineKeyReplaceRow
            provider={activeProvider}
            usedSlots={activeUsedSlots}
            currentSlotId={slotId}
            catalog={effectiveCatalog}
            disabled={isReadonly}
            busy={Boolean(busyTag)}
            flashDone={flashKeyProviderId === activeProvider.id}
            onReplaceKey={handleReplaceKey}
            onEnableProvider={handleEnableProvider}
            onClearKey={handleClearKey}
          />

          {/* 搜索、每系最新/全部切换、能力明确计数与免费刷新 */}
          <div className="ai-inline-tools">
            <div className="ai-inline-search-wrap">
              <Search size={14} className="ai-inline-search-ico" aria-hidden="true" />
              <input
                type="text"
                className="text-input ai-inline-search-input"
                autoComplete="off"
                aria-label="搜索模型"
                placeholder="搜模型，或输入完整模型 ID 添加"
                value={modelQuery}
                onChange={(e) => setModelQuery(e.target.value)}
              />
              {modelQuery ? (
                <button
                  type="button"
                  className="ai-inline-icon-btn"
                  aria-label="清空模型搜索"
                  onClick={() => setModelQuery("")}
                >
                  <X size={13} aria-hidden="true" />
                </button>
              ) : null}
            </div>
            {showFamilyToggle ? (
              <div className="ai-inline-family-seg" role="group" aria-label="模型版本筛选">
                <button
                  type="button"
                  className={`ai-inline-seg-btn${!showAllFamilies ? " is-on" : ""}`}
                  aria-pressed={!showAllFamilies}
                  onClick={() => setShowAllFamilies(false)}
                >
                  每系最新
                </button>
                <button
                  type="button"
                  className={`ai-inline-seg-btn${showAllFamilies ? " is-on" : ""}`}
                  aria-pressed={showAllFamilies}
                  onClick={() => setShowAllFamilies(true)}
                >
                  全部
                </button>
              </div>
            ) : null}
            <span className="ai-inline-count">
              {slotCapListLabel(slotId, requiredCapLabel)} · {displayedMatched.length} 个
              {collapsedOldCount > 0 ? ` · 另有 ${collapsedOldCount} 个旧款` : ""}
              {partition.hidden.length > 0 ? ` · 已隐藏 ${partition.hidden.length} 个` : ""}
            </span>
            {!isReadonly ? (
              <button
                type="button"
                className="btn btn-ghost btn-sm"
                disabled={Boolean(busyTag)}
                title={protocolUsesStaticModelPresets(activeProvider.protocol)
                  ? "读取内置预设模型，不发网络请求"
                  : "仅发 1 次免费只读请求获取模型列表"}
                onClick={() => void handleRefreshModels(activeProvider)}
              >
                {busyTag === `refresh-${activeProvider.id}`
                  ? <span className="ai-inline-spin" aria-hidden="true" />
                  : <RefreshCw size={13} aria-hidden="true" />}
                <span>{protocolUsesStaticModelPresets(activeProvider.protocol) ? "载入预设" : "刷新列表"}</span>
              </button>
            ) : null}
          </div>

          {/* 当前已绑模型不匹配时的置顶提醒（绝不消失、绝不自动解绑） */}
          {pinnedMismatchBoundModel ? (
            <div className="ai-inline-pinned-warn">
              <p className="ai-inline-note is-warn" role="status">
                当前在用的 <span className="mono">{pinnedMismatchBoundModel.model.id}</span>{" "}
                {(slotId === "voice_asr" || slotId === "voice_tts") && isDedicatedAudioProtocolModel(pinnedMismatchBoundModel.model.id)
                  ? "需要专用接口，当前槽位不支持"
                  : pinnedMismatchBoundModel.verdict === "unknown"
                    ? "尚未标注能力"
                    : `未标「${requiredCapLabel}」能力`}
                ，已保留绑定不会自动解绑；可点「改能力」补标，或改选下方模型。
              </p>
              {renderModelRow(activeProvider, pinnedMismatchBoundModel.model, {
                mode: pinnedMismatchBoundModel.verdict === "unknown" ? "unknown" : "matched",
                isMismatchPinned: true,
              })}
            </div>
          ) : null}

          {/* 主列表：使用共享 ModelMakerGroups 承载单出品方无组头、>12 锚点展开与一键全收/全展 */}
          <div
            className={`ai-inline-model-list${useCompactPills ? " is-pill-grid" : ""}`}
            role="radiogroup"
            aria-label="可用模型列表"
          >
            {effectiveForEdit && isBound ? (() => {
              const isFollowGenActive = !currentBinding.extras?.edit_model_id;
              const isFollowGenPending = Boolean(pendingSelection?.forEdit && pendingSelection.modelId === "");
              return (
                <div
                  className={`ai-inline-model-row${isFollowGenActive ? " is-selected is-active" : ""}${isFollowGenActive && isRuntimeOverride ? " is-override" : ""}${isFollowGenPending ? " is-pending" : ""}`}
                  data-model-id=""
                >
                  <div className="ai-inline-model-main">
                    <button
                      type="button"
                      className="ai-inline-model-pick"
                      role="radio"
                      aria-checked={isFollowGenPending || (!pendingSelection && isFollowGenActive)}
                      disabled={isReadonly || Boolean(busyTag)}
                      onClick={() => handleStageModel(boundProvider, "")}
                    >
                      <span className="ai-inline-radio" aria-hidden="true">
                        <Check size={11} strokeWidth={3} />
                      </span>
                      <span className="ai-inline-model-tx">
                        <span className="ai-inline-model-id">跟生图用同一个模型</span>
                        <small className="ai-inline-model-sub mono">{currentBinding.model_id}</small>
                      </span>
                    </button>
                    {isFollowGenPending ? (
                      <span className="ai-inline-pending-pill">待确认</span>
                    ) : isFollowGenActive ? (
                      isRuntimeOverride ? (
                        <span className="ai-inline-cloud-selected">云端已选</span>
                      ) : (
                        <span className="ai-inline-inuse">正在用</span>
                      )
                    ) : null}
                  </div>
                </div>
              );
            })() : null}

            <ModelMakerGroups
              providerId={activeProvider.id}
              groups={matchedMakerGroups}
              totalCount={displayedMatched.length}
              useCompactPills={useCompactPills}
              hasSearchQuery={Boolean(trimmedModelQuery)}
              anchorModelIds={anchorModelIdsForGroups}
              activeSummary={activeGroupSummary}
              pendingSummary={pendingGroupSummary}
              groupDataAttr="data-maker-group"
              editingModelId={isReadonly ? "" : editingCapModelId}
              revealNonce={revealAnchorNonce}
              revealModelIds={revealModelIdsForGroups}
              manualByProvider={makerManualByProvider}
              onManualByProviderChange={setMakerManualByProvider}
              renderModel={(model, group) => (
                useCompactPills
                  ? renderCompactPill(activeProvider, model, group.duplicateNames)
                  : renderModelRow(activeProvider, model, { mode: "matched" })
              )}
              renderGroupCapEditor={(editingModel) => {
                const brokenSlots = findBrokenSlotsForModel(snapshot, activeProvider.id, editingModel);
                return (
                  <div
                    className="ai-inline-maker-cap-panel"
                    data-editing-model-id={editingModel.id}
                  >
                    <div className="ai-inline-maker-cap-head">
                      <span className="mono">{editingModel.id}</span>
                      <button
                        type="button"
                        className="ai-inline-link-subtle"
                        onClick={() => setEditingCapModelId("")}
                      >
                        完成
                      </button>
                    </div>
                    <ModelCapabilityEditor
                      model={editingModel}
                      requiredCap={requiredCap}
                      affectedBrokenSlots={brokenSlots}
                      disabled={isReadonly}
                      busy={Boolean(busyTag)}
                      onToggleCap={(cap) => {
                        const nextSet = new Set(effectiveModelCapabilities(editingModel));
                        if (nextSet.has(cap)) nextSet.delete(cap);
                        else nextSet.add(cap);
                        const nextOverrides = AI_CAPABILITY_KEYS.filter((k) => nextSet.has(k));
                        void handleUpdateModelCaps(activeProvider, editingModel, nextOverrides, "");
                      }}
                      onResetOverrides={() => {
                        void handleUpdateModelCaps(
                          activeProvider,
                          editingModel,
                          null,
                          `已恢复 ${editingModel.id} 自动识别能力`,
                        );
                      }}
                    />
                  </div>
                );
              }}
            />

            {partition.matched.length === 0 && !pinnedMismatchBoundModel ? (
              <div className="ai-inline-empty">
                <strong>
                  {trimmedModelQuery
                    ? `没有匹配「${trimmedModelQuery}」的${requiredCapLabel}模型`
                    : totalModelsOnProvider === 0
                      ? "还没有拉取模型目录"
                      : `当前服务商下暂无标为能做「${requiredCapLabel}」的模型`}
                </strong>
                <span>
                  {trimmedModelQuery
                    ? "可直接点击下方添加该模型 ID，或在下方折叠区检查未标注模型。"
                    : "可点上方「刷新列表」、展开下方未标注模型补标能力，或手动输入模型 ID。"}
                </span>
              </div>
            ) : null}

            {/* 折叠区 1：未标注能力模型 */}
            {partition.unknown.length > 0 ? (
              <div className="ai-inline-fold-block">
                <button
                  type="button"
                  className={`ai-inline-fold${effectiveUnknownOpen ? " is-open" : ""}`}
                  aria-expanded={effectiveUnknownOpen}
                  onClick={() => setUnknownOpen((prev) => !prev)}
                >
                  <Layers size={14} className="ai-inline-fold-ico" aria-hidden="true" />
                  <span>还有 {partition.unknown.length} 个没标能力</span>
                  <span className="ai-inline-fold-count">{partition.unknown.length}</span>
                  <span className="ai-inline-fold-hint">
                    {effectiveUnknownOpen ? "收起" : `确认可用可一键标为能做${requiredCapLabel}`}
                  </span>
                  <ChevronRight size={14} className="ai-inline-fold-chev" aria-hidden="true" />
                </button>
                {effectiveUnknownOpen ? (
                  <div className="ai-inline-fold-list">
                    {partition.unknown.map((model) => renderModelRow(activeProvider, model, { mode: "unknown" }))}
                  </div>
                ) : null}
              </div>
            ) : null}

            {/* 折叠区 2：已隐藏不匹配能力的模型 */}
            {partition.hidden.length > 0 ? (
              <div className="ai-inline-fold-block">
                <button
                  type="button"
                  className={`ai-inline-fold is-muted${hiddenOpen ? " is-open" : ""}`}
                  aria-expanded={hiddenOpen}
                  onClick={() => setHiddenOpen((prev) => !prev)}
                >
                  <Wrench size={14} className="ai-inline-fold-ico" aria-hidden="true" />
                  <span>
                    {requiredCap === "jev"
                      ? `已隐藏 ${partition.hidden.length} 个其他对话 / 非 Jev 模型`
                      : `已隐藏 ${partition.hidden.length} 个不能${requiredCapLabel}的`}
                  </span>
                  <span className="ai-inline-fold-count">{partition.hidden.length}</span>
                  <span className="ai-inline-fold-hint">{hiddenOpen ? "收起" : "点此展开核对或改能力"}</span>
                  <ChevronRight size={14} className="ai-inline-fold-chev" aria-hidden="true" />
                </button>
                {hiddenOpen ? (
                  <div className="ai-inline-fold-list">
                    {partition.hidden.map((model) => renderModelRow(activeProvider, model, { mode: "hidden" }))}
                  </div>
                ) : null}
              </div>
            ) : null}

            {/* 搜索词直接作为手填模型 ID 添加退路 */}
            {!isReadonly && trimmedModelQuery && !queryExistsExact ? (
              <button
                type="button"
                className="ai-inline-add-model-btn"
                disabled={Boolean(busyTag)}
                onClick={() => void handleAddAndStageManualModel(activeProvider, trimmedModelQuery)}
              >
                <Plus size={14} aria-hidden="true" />
                <span>
                  手动添加并选中 <span className="mono">{trimmedModelQuery}</span>
                </span>
              </button>
            ) : null}
          </div>

          {/* 底部轻操作栏：手填模型 ID 退路 + 清空绑定。测连在贴底锚点条。 */}
          <div className="ai-inline-bottom-bar">
            {!isReadonly ? (
              <button
                type="button"
                className="ai-inline-link-subtle"
                aria-expanded={manualOpen}
                onClick={() => setManualOpen((prev) => !prev)}
              >
                <ChevronDown size={13} className={manualOpen ? "is-rotated" : ""} aria-hidden="true" />
                <span>手填模型 ID</span>
              </button>
            ) : null}

            <span className="ai-inline-keybar-grow" />

            {!isReadonly && isBound && !effectiveForEdit ? (
              <button
                type="button"
                className="ai-inline-link-subtle"
                disabled={Boolean(busyTag)}
                onClick={() => void handleUnbindSlot()}
              >
                暂不使用
              </button>
            ) : null}
          </div>

          {manualOpen && !isReadonly ? (
            <div className="ai-inline-manual-row">
              <input
                type="text"
                className="text-input mono"
                value={manualModelId}
                disabled={Boolean(busyTag)}
                placeholder={
                  activeProvider.protocol === "typesafe"
                    ? "输入模型 ID，如 jev-latest"
                    : activeProvider.protocol === "openrouter" && requiredCap === "jev"
                      ? "输入模型 ID，如 typesafe/jev-1.14"
                      : "输入完整模型 ID，回车添加并选中"
                }
                onChange={(e) => setManualModelId(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && manualModelId.trim()) {
                    e.preventDefault();
                    void handleAddAndStageManualModel(activeProvider, manualModelId);
                  }
                }}
              />
              <button
                type="button"
                className="btn btn-primary btn-sm"
                disabled={Boolean(busyTag) || !manualModelId.trim()}
                onClick={() => void handleAddAndStageManualModel(activeProvider, manualModelId)}
              >
                添加并选中
              </button>
            </div>
          ) : null}
        </>
      ) : null}

      {/* 5. 贴底当前模型锚点条（唯一状态与确认入口，不透明曜石底色，零 backdrop-filter） */}
      {renderAnchorBar()}

      {/* 6. 槽位专属区（改图模型/方言、TTS 声音、单层备用大模型） */}
      {renderSlotExtras()}

      {/* 7. 调用方透传的附加区域 */}
      {extraContent ? <div className="ai-inline-parent-extra">{extraContent}</div> : null}
    </div>
  );
}
