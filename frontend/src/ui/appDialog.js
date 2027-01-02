/**
 * 应用内对话框状态中心（替代原生 window.alert / window.confirm）。
 *
 * - 纯逻辑模块，不依赖 React，便于单元测试。
 * - 通过 `subscribe` 由 <AppDialogHost /> 订阅当前对话框；
 *   `showAlert` / `showConfirm` 返回 Promise，调用方可以 await 用户操作。
 * - 未挂载 Host 时（例如极早期启动或纯脚本环境）自动降级为原生弹窗，
 *   保证提示不会静默丢失。
 */

const TONES = new Set(["info", "success", "warning", "error"]);

const listeners = new Set();
const queue = [];
let seq = 0;
let hostMounted = false;

function notify() {
  const current = getCurrentDialog();
  listeners.forEach((fn) => {
    try {
      fn(current);
    } catch (err) {
      console.error("appDialog listener error", err);
    }
  });
}

function normalizeTone(tone) {
  return TONES.has(tone) ? tone : "info";
}

/**
 * 兼容历史写法：`【发送失败 · 设备未连接】\n\n正文...`
 * 将首行的【】标题拆出，返回 { title, body }。
 */
export function parseLegacyMessage(text) {
  const raw = text == null ? "" : String(text);
  const match = raw.match(/^\s*【([^】]+)】\s*\n*([\s\S]*)$/);
  if (match) {
    return { title: match[1].trim(), body: match[2].trim() };
  }
  return { title: "", body: raw.trim() };
}

export function getCurrentDialog() {
  return queue.length ? queue[0] : null;
}

export function subscribe(listener) {
  listeners.add(listener);
  hostMounted = true;
  listener(getCurrentDialog());
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0) hostMounted = false;
  };
}

export function isHostMounted() {
  return hostMounted;
}

function normalizeItems(items) {
  if (!Array.isArray(items) || items.length === 0) return null;
  const normalized = [];
  for (const entry of items) {
    if (Array.isArray(entry) && entry.length >= 2) {
      normalized.push({ label: String(entry[0] ?? ""), value: String(entry[1] ?? ""), mono: Boolean(entry[2]) });
    } else if (entry && typeof entry === "object") {
      normalized.push({
        label: String(entry.label ?? ""),
        value: String(entry.value ?? ""),
        mono: Boolean(entry.mono),
        ...(entry.origin ? { origin: String(entry.origin) } : {}),
      });
    }
  }
  return normalized.length > 0 ? normalized : null;
}

function normalizeWarning(warning) {
  if (!warning) return null;
  if (typeof warning === "string") {
    const text = warning.trim();
    return text ? { text, tone: "warn", title: "" } : null;
  }
  if (typeof warning === "object") {
    const text = String(warning.text ?? "").trim();
    if (!text) return null;
    const tone = warning.tone === "error" || warning.tone === "info" ? warning.tone : "warn";
    return { text, tone, title: String(warning.title ?? "").trim() };
  }
  return null;
}

function normalizeRequireCheck(requireCheck) {
  if (!requireCheck) return null;
  if (typeof requireCheck === "string") {
    const label = requireCheck.trim();
    return label ? { label, description: "" } : null;
  }
  if (typeof requireCheck === "object") {
    const label = String(requireCheck.label ?? "").trim();
    if (!label) return null;
    return { label, description: String(requireCheck.description ?? "").trim() };
  }
  return null;
}

/**
 * 通用入口。options:
 *  - kind: "alert" | "confirm" | "choice"（choice 区分“确认 / 取消按钮 / 直接关闭”三种结果）
 *  - title, message, tone
 *  - confirmText, cancelText
 *  - danger: 确认按钮是否使用危险样式
 *  - confirmsEstop: 确认按钮就是急停，触屏按急停按钮的规则触发（见 estopTouch.js）
 *  - defaultFocus: "cancel" 时默认焦点在取消按钮（仅 confirm / choice / prompt 有取消按钮）
 *  - items: 清单行 `[[标签, 值], ...]` 或 `[{ label, value, mono? }, ...]`
 *  - warning: 警告条文字或 `{ text, tone?, title? }`
 *  - requireCheck: 勾选后才能确认的说明文字或 `{ label, description? }`
 */
function showDialog(options = {}) {
  const kind =
    options.kind === "confirm" || options.kind === "choice" || options.kind === "prompt"
      ? options.kind
      : "alert";
  const parsed = parseLegacyMessage(options.message);
  const tone = normalizeTone(options.tone);
  const title = (options.title || parsed.title || defaultTitle(kind, tone)).trim();
  const message = options.title ? String(options.message ?? "").trim() : parsed.body;
  const defaultValue = options.defaultValue == null ? "" : String(options.defaultValue);
  const placeholder = options.placeholder == null ? "" : String(options.placeholder);
  const items = normalizeItems(options.items);
  const warning = normalizeWarning(options.warning);
  const requireCheck = normalizeRequireCheck(options.requireCheck);

  if (!hostMounted) {
    return Promise.resolve(fallbackNative(kind, title, message, defaultValue, { items, warning, requireCheck }));
  }

  return new Promise((resolve) => {
    const dialog = {
      id: ++seq,
      kind,
      tone,
      title,
      message,
      items,
      warning,
      requireCheck,
      defaultValue,
      placeholder,
      confirmText: options.confirmText || "确定",
      cancelText: options.cancelText || "取消",
      danger: Boolean(options.danger),
      confirmsEstop: Boolean(options.confirmsEstop),
      // "cancel"：打开后焦点落在取消按钮（危险确认用，防止回车误确认）；默认落在确认按钮
      defaultFocus: options.defaultFocus === "cancel" ? "cancel" : "confirm",
      origin: options.origin || null,
      estop: options.estop || null,
      priority: options.priority === "emergency" ? "emergency" : "normal",
      resolve,
    };
    if (dialog.estop) {
      insertEstopResult(dialog);
    } else if (dialog.confirmsEstop || dialog.priority === "emergency") {
      insertByRank(dialog);
    } else {
      queue.push(dialog);
    }
    if (queue[0] === dialog) notify();
  });
}

/** 队列优先级：急停失败(0) > 急停已发(1) > 急停在途(2) > 单机急停确认(3) > 紧急红条确认(4) > 普通弹窗(5)。 */
function dialogRank({ estop, tone, confirmsEstop, priority }) {
  if (estop) return estop.pending ? 2 : tone === "error" ? 0 : 1;
  if (confirmsEstop) return 3;
  return priority === "emergency" ? 4 : 5;
}

/** 输入框弹窗被高优弹窗插队卸载前保存已输入内容，回来时恢复（安全勾选绝不保存）。 */
export function setDialogDraftValue(id, value) {
  const dialog = queue.find((d) => d.id === id && d.kind === "prompt");
  if (dialog) dialog.draftValue = String(value ?? "");
}

function insertByRank(dialog) {
  const myRank = dialogRank(dialog);
  const index = queue.findIndex((item) => dialogRank(item) > myRank);
  queue.splice(index === -1 ? queue.length : index, 0, dialog);
}

/** 结果属于哪几台设备；有一台说不清就整体当作不知道是哪台。 */
function normalizeEstopTargets(target) {
  const keys = [target].flat().map((key) => (typeof key === "string" ? key.trim().toLowerCase() : ""));
  return keys.every(Boolean) ? keys : [];
}

/**
 * 急停结果排在所有普通弹窗前面；没停住的排在已发送的前面，“还没返回”的提示排最后。
 * 失败提示（tone === "error"）只能被同一台设备的更新结果顶掉，绝不被其他设备的成功或失败顶掉；
 * 两个都不知道是哪台的结果，也不能互相顶掉。
 */
function insertEstopResult(dialog) {
  const { run, pending, targets } = dialog.estop;
  const replaced = queue.filter((item) => {
    const estop = item.estop;
    if (!estop) return false;
    if (estop.pending) return true;
    if (pending) return false;
    if (estop.run >= run) return false;
    if (estop.targets.length === 0) return item.tone !== "error" && targets.length > 0;
    return item.tone !== "error" || estop.targets.every((key) => targets.includes(key));
  });
  removeDialogs(replaced);
  insertByRank(dialog);
}

/**
 * 急停结果提示：按下急停的广播清不掉它，只有新一轮急停的结果能顶替；
 * 失败提示只能被同一台设备的新结果顶掉。
 * - `run` 取自急停发出时的 `beginEstopRun()` / `currentEstopRun()`；
 * - `target`：规范化的设备标识（如 `tcp:192.0.2.1:23` / `serial:com3@115200`），一条结果涉及几台就传数组，
 *   由 `globalEstop.js::estopTargetKey` 生成；
 * - `pending`：请求还没返回。这一轮已经有结果摆着时不再插入，任何结果都能顶替，全部返回后由 `clearEstopPending` 清掉。
 */
export function showEstopResult(message, { run, pending = false, target = "", ...options }) {
  if (pending && queue.some(({ estop }) => estop && !estop.pending && estop.run === run)) return Promise.resolve();
  return showAlert(message, {
    ...options,
    estop: { run, pending, targets: normalizeEstopTargets(target) },
  });
}

/** 急停请求已全部返回：“还没有返回”的提示不再成立。 */
export function clearEstopPending() {
  removeAndNotify((dialog) => dialog.estop?.pending);
}

/**
 * 回车键怎么处理（2026-12-05 修复：危险确认框里点了文字、或弹出后焦点还没挪到取消键时按回车，会直接确认删除）。
 *
 * `action` 是事件目标所在按钮的 `data-dialog-action`（`confirm` / `cancel` / `dismiss`，不在按钮上为空）。
 * - 焦点就在某个按钮上：按那个按钮的意思办；
 * - 焦点不在任何按钮上：`defaultFocus === "cancel"` 或 `danger` 为真（危险确认）时回车什么也不确认，
 *   只把焦点拉回取消键（`"focus-cancel"`）；普通确认框仍按“确认”；输入框弹窗在输入框里回车就是提交。
 */
export function enterKeyOutcome(dialog, action, { checked = true } = {}) {
  if (action === "cancel" || action === "dismiss") return action;
  const locked = Boolean(dialog?.requireCheck) && !checked;
  if (action === "confirm") return locked ? "focus-check" : "confirm";
  if (locked) return "focus-check";
  if (
    dialog?.kind !== "prompt" &&
    dialog?.kind !== "alert" &&
    (dialog?.defaultFocus === "cancel" || Boolean(dialog?.danger))
  ) {
    return "focus-cancel";
  }
  return "confirm";
}

/**
 * Tab 键在弹窗内循环（弹窗是模态的，焦点不该跑到背后的页面）。`count` 是弹窗内可聚焦元素个数，
 * `activeIndex` 是当前焦点在其中的下标（不在弹窗内为 -1）；返回需要手动挪到的下标，不需要接管时返回 `null`（交给浏览器）。
 */
export function trapTabTarget(count, activeIndex, shift) {
  if (!(count > 0)) return null;
  if (activeIndex < 0) return shift ? count - 1 : 0;
  if (shift && activeIndex === 0) return count - 1;
  if (!shift && activeIndex === count - 1) return 0;
  return null;
}

export function showAlert(message, options = {}) {
  return showDialog({ ...options, kind: "alert", message }).then(() => undefined);
}

export function showConfirm(message, options = {}) {
  return showDialog({ ...options, kind: "confirm", message });
}

export function showPrompt(message, options = {}) {
  return showDialog({ ...options, kind: "prompt", message });
}

/**
 * 两个动作 + 关闭：返回 "confirm"（确认按钮）、"cancel"（取消按钮，可作为第二个动作）或 "dismiss"（× / Esc）。
 */
export function showChoice(message, options = {}) {
  return showDialog({ ...options, kind: "choice", message });
}

function choiceValue(value) {
  if (value === true) return "confirm";
  if (value === false) return "cancel";
  return "dismiss";
}

/** Host 在用户点击后调用；alert 固定 resolve(true)，confirm 传入布尔值。 */
export function resolveDialog(id, value) {
  const index = queue.findIndex((d) => d.id === id);
  if (index === -1) return false;
  const [dialog] = queue.splice(index, 1);
  dialog.resolve(
    dialog.kind === "confirm"
      ? Boolean(value)
      : dialog.kind === "choice"
        ? choiceValue(value)
        : dialog.kind === "prompt"
          ? typeof value === "string"
            ? value
            : null
          : true,
  );
  notify();
  return true;
}

/** 按下急停：等待确认的弹窗全部作废（等同取消），急停结果留着。 */
export function abandonDialogs() {
  removeAndNotify((dialog) => !dialog.estop);
}

function removeAndNotify(predicate) {
  const head = queue[0];
  removeDialogs(queue.filter(predicate));
  if (queue[0] !== head) notify();
}

/** 清空所有挂起对话框，全部按取消处理（测试与热重载用）。 */
export function resetDialogs() {
  removeDialogs([...queue]);
  notify();
}

function removeDialogs(dialogs) {
  for (const dialog of dialogs) {
    queue.splice(queue.indexOf(dialog), 1);
    dialog.resolve(
      dialog.kind === "confirm"
        ? false
        : dialog.kind === "choice"
          ? "dismiss"
          : dialog.kind === "prompt"
            ? null
            : true,
    );
  }
}

function defaultTitle(kind, tone) {
  if (kind === "confirm") return "请确认";
  if (kind === "prompt") return "请输入";
  switch (tone) {
    case "error":
      return "操作失败";
    case "warning":
      return "注意";
    case "success":
      return "操作成功";
    default:
      return "提示";
  }
}

/**
 * 原生降级。桌面端 Tauri 的对话框插件把 window.confirm 换成了返回 Promise 的异步函数，
 * 直接当布尔值用会永远判为“确认”（2026-10-15 实机发现）；所以一律 await，出错按取消处理。
 */
async function fallbackNative(kind, title, message, defaultValue = "", { items, warning, requireCheck } = {}) {
  const text = [title, message, items?.map((row) => `${row.label}：${row.value}`).join("\n"), warning?.text]
    .filter(Boolean)
    .join("\n\n");
  if (typeof window === "undefined") {
    return kind === "confirm" ? false : kind === "choice" ? "dismiss" : kind === "prompt" ? null : true;
  }
  // 原生弹窗没有勾选框，不能把“确定”当成已勾选：说明原因后按取消处理
  if (requireCheck) {
    try {
      await window.alert?.(`${text}\n\n需要先勾选「${requireCheck.label}」才能继续，请等界面加载完再试。`);
    } catch (_error) {
      // 提示失败也不放行
    }
    return kind === "choice" ? "dismiss" : kind === "prompt" ? null : false;
  }
  if (kind === "prompt") {
    if (typeof window.prompt !== "function") return null;
    try {
      const val = await window.prompt(text, defaultValue);
      return typeof val === "string" ? val : null;
    } catch (_error) {
      return null;
    }
  }
  const ask = async () => {
    if (typeof window.confirm !== "function") return null;
    try {
      return (await window.confirm(text)) === true;
    } catch (_error) {
      return null;
    }
  };
  if (kind === "confirm") return (await ask()) === true;
  if (kind === "choice") {
    const answer = await ask();
    return answer === null ? "dismiss" : answer ? "confirm" : "cancel";
  }
  try {
    if (typeof window.alert === "function") await window.alert(text);
  } catch (_error) {
    // 提示失败不影响流程
  }
  return true;
}
