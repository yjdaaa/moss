import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { RECENT_WORKFLOWS_MAX_LIMIT, useRecentWorks } from "../engrave/useRecentWorks.js";
import { isReadOnlyReferenceClient, isRemoteMode } from "../shared/api/authSession.js";
import { shouldShowExportSettings } from "../shared/lib/exportSettings.js";
import {
  buildPageSearchEntries,
  canOpenGlobalSearchShortcut,
  isGlobalSearchShortcut,
} from "./globalSearchIndex.js";
import { hasBlockingDomOverlay } from "./homeDropState.js";

/**
 * 全局搜索开关、Ctrl/⌘K 快捷键守门与按需数据加载：
 * - 不在首页首屏预拉材料库或 200 件作品，仅在打开全局搜索时按需触发；
 * - 在输入框、输入法组词或已有其他弹窗/审批窗时绝不拦截快捷键。
 */
export function useGlobalSearch({
  voiceEnabled,
  cameraEnabled,
  canEditOperatorSettings,
  recentWorks = [],
  blocked = false,
  activateMaterials,
}) {
  const [open, setOpen] = useState(false);
  const openRef = useRef(false);
  openRef.current = open;
  const blockedRef = useRef(false);
  blockedRef.current = blocked;

  const extraWorks = useRecentWorks({
    limit: RECENT_WORKFLOWS_MAX_LIMIT,
    engravedOnly: true,
    recallableOnly: false,
    includeDrafts: false,
    autoLoad: false,
  });
  const { reload: reloadExtraWorks } = extraWorks;
  const recentCountRef = useRef(0);
  recentCountRef.current = Array.isArray(recentWorks) ? recentWorks.length : 0;

  const openSearch = useCallback(() => {
    activateMaterials?.();
    setOpen(true);
    if (recentCountRef.current >= 50) {
      void reloadExtraWorks({ silent: true });
    }
  }, [activateMaterials, reloadExtraWorks]);

  const closeSearch = useCallback(() => {
    setOpen(false);
  }, []);

  useEffect(() => {
    if (typeof window === "undefined") return undefined;
    const onKeyDown = (e) => {
      if (!isGlobalSearchShortcut(e)) return;
      if (openRef.current) {
        if (e.isComposing || e.keyCode === 229) return;
        e.preventDefault();
        setOpen(false);
        return;
      }
      if (
        !canOpenGlobalSearchShortcut({
          activeElement: typeof document !== "undefined" ? document.activeElement : null,
          isComposing: Boolean(e.isComposing),
          keyCode: e.keyCode || 0,
          hasBlockingOverlay: blockedRef.current || hasBlockingDomOverlay(),
        })
      ) {
        return;
      }
      e.preventDefault();
      openSearch();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [openSearch]);

  const canEdit = !isReadOnlyReferenceClient() && canEditOperatorSettings !== false;
  const showExport = shouldShowExportSettings();
  const remoteMode = isRemoteMode();

  const pageEntries = useMemo(
    () =>
      buildPageSearchEntries({
        voiceEnabled,
        cameraEnabled,
        canEdit,
        showExport,
        remoteMode,
      }),
    [voiceEnabled, cameraEnabled, canEdit, showExport, remoteMode],
  );

  const works = extraWorks.status === "ready" && extraWorks.items.length >= recentWorks.length
    ? extraWorks.items
    : recentWorks;

  return {
    open,
    openSearch,
    closeSearch,
    works,
    pageEntries,
  };
}
