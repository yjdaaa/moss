import React, { useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import {
  Activity,
  AudioLines,
  Box,
  Camera,
  CircleX,
  Cpu,
  Folder,
  KeyRound,
  Layers,
  Moon,
  Move,
  PenTool,
  RefreshCw,
  ScrollText,
  Search,
  Smartphone,
  Target,
  Wifi,
  Wrench,
} from "lucide-react";
import { WorkCover } from "../features/home/WorkCover.jsx";
import { onEstopPressed } from "../shared/job/estopBus.js";
import { useTabletLayout } from "../shared/lib/phoneLayout.js";
import { splitHighlightParts } from "../shared/lib/searchHighlight.js";
import {
  getTopmostModalContainer,
  isEscapeKeyEvent,
  isTopmostModalBackdrop,
} from "../ui/modalStack.js";
import { shouldCloseOnBackdropClick } from "../ui/Sheet.jsx";
import { resolveModalTabWrap } from "../ui/useModalFocusTrap.js";
import { buildGlobalSearchResults } from "./globalSearchIndex.js";
import "./globalSearch.css";

const PAGE_ICONS = Object.freeze({
  wifi: Wifi,
  move: Move,
  key: KeyRound,
  moon: Moon,
  target: Target,
  activity: Activity,
  scroll: ScrollText,
  box: Box,
  pen: PenTool,
  layers: Layers,
  smartphone: Smartphone,
  folder: Folder,
  refresh: RefreshCw,
  wrench: Wrench,
  audio: AudioLines,
  cpu: Cpu,
  camera: Camera,
});

function renderHighlight(text, query) {
  const parts = splitHighlightParts(text, query);
  if (parts.length <= 1 && !parts[0]?.match) return text;
  return parts.map((part, idx) =>
    part.match ? (
      <mark key={idx} className="m-gsearch-hl">
        {part.text}
      </mark>
    ) : (
      <React.Fragment key={idx}>{part.text}</React.Fragment>
    ),
  );
}

/**
 * 全局搜索浮层（Ctrl/⌘K 或顶栏「搜索」打开）：
 * - 分「作品 / 材料 / 页面和设置」三组，每组最多 4 条；
 * - ↑↓ 选、Enter 打开、Esc 关闭并还原焦点；中文输入法组词按回车不触发；
 * - 顶部留出 --estop-safe-top 且层级低于顶栏急停，按下急停立即收起。
 */
export function GlobalSearchModal({ open = false, ...props }) {
  if (!open) return null;
  return <GlobalSearchPortal {...props} />;
}

function GlobalSearchPortal({
  works = [],
  materials = {},
  pageEntries = [],
  phone = false,
  onClose,
  onSelectWork,
  onSelectMaterial,
  onSelectPage,
}) {
  const listId = useId();
  const tablet = useTabletLayout();
  const hideShortcuts = phone || tablet;
  const [query, setQuery] = useState("");
  const [activeIndex, setActiveIndex] = useState(0);

  const backdropRef = useRef(null);
  const dialogRef = useRef(null);
  const inputRef = useRef(null);
  const optionRefs = useRef([]);
  const backdropPressRef = useRef(false);
  const composingRef = useRef(false);
  const skipFocusRestoreRef = useRef(false);
  const previousFocusRef = useRef(typeof document !== "undefined" ? document.activeElement : null);
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  const { groups, flatItems } = useMemo(
    () => buildGlobalSearchResults({ query, works, materials, pageEntries }),
    [query, works, materials, pageEntries],
  );

  const safeActiveIndex = flatItems.length > 0 ? Math.min(activeIndex, flatItems.length - 1) : -1;

  useEffect(() => {
    setActiveIndex(0);
  }, [query]);

  // 挂载即同步聚焦输入框（快打字不漏首字），关闭卸载时把焦点还原到原处（选中条目跳转或打开其他弹窗时除外）
  useLayoutEffect(() => {
    const previousFocus = previousFocusRef.current;
    const backdropEl = backdropRef.current;
    inputRef.current?.focus?.({ preventScroll: true });
    return () => {
      if (skipFocusRestoreRef.current) return;
      const topModal = getTopmostModalContainer(document, window, backdropEl);
      if (topModal) return;
      if (
        previousFocus
        && typeof previousFocus.focus === "function"
        && document.contains(previousFocus)
      ) {
        previousFocus.focus({ preventScroll: true });
      }
    };
  }, []);

  // 选中项随键盘滚动进入可视区
  useEffect(() => {
    if (safeActiveIndex < 0) return;
    optionRefs.current[safeActiveIndex]?.scrollIntoView?.({ block: "nearest" });
  }, [safeActiveIndex]);

  const closeWithReason = useCallback((reason) => {
    if (reason === "select") {
      skipFocusRestoreRef.current = true;
    }
    onCloseRef.current?.(reason);
  }, []);

  // 急停按下时立刻收起，不挡现场处置
  useEffect(() => onEstopPressed(() => closeWithReason("estop")), [closeWithReason]);

  // Esc 关闭最顶层浮层 + Tab 焦点循环（兼容安卓返回键 backNavigation.js）
  useEffect(() => {
    const onKeyDown = (event) => {
      if (composingRef.current || event.isComposing || event.keyCode === 229) return;
      if (isEscapeKeyEvent(event) && isTopmostModalBackdrop(backdropRef.current)) {
        event.preventDefault();
        event.stopPropagation();
        closeWithReason("escape");
        return;
      }
      if (event.key === "Tab" && dialogRef.current && isTopmostModalBackdrop(backdropRef.current)) {
        const next = resolveModalTabWrap({
          dialogEl: dialogRef.current,
          activeElement: document.activeElement,
          shiftKey: Boolean(event.shiftKey),
        });
        if (next && typeof next.focus === "function") {
          event.preventDefault();
          next.focus();
        }
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [closeWithReason]);

  const activateItem = useCallback(
    (item) => {
      if (!item) return;
      closeWithReason("select");
      if (item.group === "works") {
        onSelectWork?.(item.card);
      } else if (item.group === "materials") {
        onSelectMaterial?.(item.name);
      } else if (item.group === "pages") {
        onSelectPage?.(item);
      }
    },
    [closeWithReason, onSelectMaterial, onSelectPage, onSelectWork],
  );

  const handleInputKeyDown = (e) => {
    const nativeComposing = Boolean(e.nativeEvent?.isComposing);
    if (composingRef.current || e.isComposing || nativeComposing || e.keyCode === 229) {
      return;
    }
    if (e.key === "ArrowDown") {
      e.preventDefault();
      if (flatItems.length > 0) {
        setActiveIndex((prev) => (prev + 1) % flatItems.length);
      }
      return;
    }
    if (e.key === "ArrowUp") {
      e.preventDefault();
      if (flatItems.length > 0) {
        setActiveIndex((prev) => (prev - 1 + flatItems.length) % flatItems.length);
      }
      return;
    }
    if (e.key === "Enter") {
      e.preventDefault();
      if (safeActiveIndex >= 0 && flatItems[safeActiveIndex]) {
        activateItem(flatItems[safeActiveIndex]);
      }
      return;
    }
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      closeWithReason("escape");
    }
  };

  const trimmedQuery = query.trim();
  const activeOptionId = safeActiveIndex >= 0 ? `${listId}-opt-${safeActiveIndex}` : undefined;

  const content = (
    <div
      ref={backdropRef}
      className="m-ui m-scrim m-gsearch-scrim"
      data-modal-layer="search"
      data-testid="global-search-backdrop"
      onMouseDown={(e) => {
        backdropPressRef.current = e.button === 0 && e.target === e.currentTarget;
      }}
      onMouseUp={(e) => {
        const started = backdropPressRef.current;
        backdropPressRef.current = false;
        if (
          shouldCloseOnBackdropClick({
            startedOnBackdrop: started,
            endedOnBackdrop: e.target === e.currentTarget,
            canClose: true,
          })
        ) {
          closeWithReason("backdrop");
        }
      }}
    >
      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-label="全局搜索"
        tabIndex={-1}
        className="m-gsearch m-raised"
        data-testid="global-search-modal"
      >
        <div className="m-gsearch-head">
          <Search className="m-gsearch-head-ic" aria-hidden="true" />
          <input
            ref={inputRef}
            type="text"
            role="combobox"
            aria-expanded="true"
            aria-controls={listId}
            aria-activedescendant={activeOptionId}
            aria-autocomplete="list"
            aria-label="搜作品、材料、设置"
            placeholder="搜作品、材料、设置"
            className="m-gsearch-input"
            data-testid="global-search-input"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onCompositionStart={() => {
              composingRef.current = true;
            }}
            onCompositionEnd={() => {
              composingRef.current = false;
            }}
            onKeyDown={handleInputKeyDown}
          />
          {query ? (
            <button
              type="button"
              className="m-gsearch-clear"
              aria-label="清空搜索"
              data-testid="global-search-clear"
              onClick={() => {
                setQuery("");
                inputRef.current?.focus();
              }}
            >
              <CircleX aria-hidden="true" />
            </button>
          ) : null}
          {hideShortcuts ? (
            <button
              type="button"
              className="m-link m-gsearch-cancel"
              onClick={() => closeWithReason("close")}
            >
              取消
            </button>
          ) : (
            <kbd className="m-gsearch-kbd">Esc</kbd>
          )}
        </div>

        <ul
          id={listId}
          role="listbox"
          aria-label="搜索结果"
          className="m-gsearch-list"
          data-testid="global-search-list"
        >
          {groups.length === 0 ? (
            <li className="m-gsearch-empty" role="status" data-testid="global-search-empty">
              <b>没有找到“{trimmedQuery}”</b>
              <span>换个词试试，比如材料名、作品名或设置项</span>
            </li>
          ) : (
            groups.map((group) => (
              <React.Fragment key={group.id}>
                <li
                  className="m-gsearch-group"
                  role="presentation"
                  data-testid={`global-search-group-${group.id}`}
                >
                  {group.label}
                </li>
                {group.items.map((item) => {
                  const selected = item.flatIndex === safeActiveIndex;
                  const PageIcon = item.group === "pages" ? (PAGE_ICONS[item.icon] || Search) : null;
                  return (
                    <li
                      key={item.key}
                      id={`${listId}-opt-${item.flatIndex}`}
                      ref={(el) => {
                        optionRefs.current[item.flatIndex] = el;
                      }}
                      role="option"
                      aria-selected={selected}
                      className="m-gsearch-item"
                      data-testid="global-search-item"
                      data-group={item.group}
                      data-entry-id={item.id || item.name || item.card?.id || ""}
                      onPointerMove={() => {
                        if (activeIndex !== item.flatIndex) setActiveIndex(item.flatIndex);
                      }}
                      onMouseDown={(e) => {
                        // 防止点击列表项时让输入框失焦抖动
                        e.preventDefault();
                      }}
                      onClick={() => activateItem(item)}
                    >
                      {item.group === "works" ? (
                        <span className="m-gsearch-thumb" aria-hidden="true">
                          <WorkCover
                            thumbPath={item.card.thumbPath}
                            material={item.card.material}
                            name=""
                            sourceType={item.card.sourceType}
                            maxSize={120}
                            className="m-gsearch-cover"
                          />
                        </span>
                      ) : item.group === "materials" ? (
                        <span
                          className="m-gsearch-thumb m-gsearch-swatch"
                          style={{ backgroundImage: `url("${item.swatch}")` }}
                          aria-hidden="true"
                        />
                      ) : (
                        <span className="m-gsearch-ic" aria-hidden="true">
                          {PageIcon ? <PageIcon /> : null}
                        </span>
                      )}
                      <span className="m-gsearch-text">
                        <b>{renderHighlight(item.title, trimmedQuery)}</b>
                        {item.subtitle ? <small>{renderHighlight(item.subtitle, trimmedQuery)}</small> : null}
                      </span>
                      {selected ? <em className="m-gsearch-go" aria-hidden="true">↵</em> : null}
                    </li>
                  );
                })}
              </React.Fragment>
            ))
          )}
        </ul>

        <div className="m-gsearch-foot">
          {!hideShortcuts ? (
            <>
              <span>
                <kbd className="m-gsearch-kbd">↑</kbd>
                <kbd className="m-gsearch-kbd">↓</kbd>
                选
              </span>
              <span>
                <kbd className="m-gsearch-kbd">Enter</kbd>
                打开
              </span>
            </>
          ) : null}
          <span className="m-gsearch-safe">只打开页面，不会让机器动</span>
        </div>
      </div>
    </div>
  );

  return typeof document !== "undefined" && document.body
    ? createPortal(content, document.body)
    : content;
}
