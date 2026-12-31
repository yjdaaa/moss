import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { CircleX, Layers, Search } from "lucide-react";
import { JOB_WAKEUP_EVENT } from "../../api/client.js";
import { RECENT_WORKFLOWS_MAX_LIMIT, useRecentWorks } from "../../engrave/useRecentWorks.js";
import { usePhoneLayout } from "../../shared/lib/phoneLayout.js";
import { splitHighlightParts } from "../../shared/lib/searchHighlight.js";
import { Button, Empty, LinkButton, Segmented, Spinner, Warn } from "../../ui/index.js";
import { WorkCover } from "./WorkCover.jsx";
import { filterWorks, formatWorkCard } from "./homeState.js";

const FILTER_OPTIONS = Object.freeze([
  { value: "all", label: "全部" },
  { value: "completed", label: "刻完的" },
  { value: "incomplete", label: "没刻完" },
  { value: "ai", label: "小智刻的" },
]);

function renderHighlight(text, query) {
  const parts = splitHighlightParts(text, query);
  if (parts.length <= 1 && !parts[0]?.match) return text;
  return parts.map((part, idx) =>
    part.match ? (
      <mark key={idx} className="m-hl">
        {part.text}
      </mark>
    ) : (
      <React.Fragment key={idx}>{part.text}</React.Fragment>
    ),
  );
}

/**
 * 全部作品页（`/?p=works`）：
 * - 按需拉取到接口上限 200 条（不影响首页首屏速度），达到上限时明确提示“只搜最近 200 件”；
 * - 名字/材料关键词搜索与 4 个分类叠加，匹配字高亮；点一件只回填到工作台预览，绝不直接重发。
 */
const VALID_FILTERS = new Set(FILTER_OPTIONS.map((opt) => opt.value));

function buildWorksUrl(filter, query) {
  const qs = new URLSearchParams({ p: "works" });
  if (filter && filter !== "all" && VALID_FILTERS.has(filter)) qs.set("tab", filter);
  const trimmed = String(query || "").trim();
  if (trimmed) qs.set("q", trimmed);
  return `/?${qs.toString()}`;
}

export function WorksPage({ homeData, initialTab = "all", initialQuery = "", onOpenMake, onNavigate, onBack }) {
  const phone = usePhoneLayout();
  const [filter, setFilter] = useState(() => (VALID_FILTERS.has(initialTab) ? initialTab : "all"));
  const [query, setQuery] = useState(() => String(initialQuery || ""));
  const inputRef = useRef(null);

  useEffect(() => {
    if (typeof window === "undefined") return;
    const nextUrl = buildWorksUrl(filter, query);
    const currentUrl = `${window.location.pathname}${window.location.search}`;
    if (currentUrl !== nextUrl) {
      window.history.replaceState(window.history.state, "", nextUrl);
    }
  }, [filter, query]);

  const fullWorks = useRecentWorks({
    limit: RECENT_WORKFLOWS_MAX_LIMIT,
    engravedOnly: true,
    recallableOnly: false,
    includeDrafts: false,
    autoLoad: true,
  });
  const { reload: reloadFullWorks } = fullWorks;

  useEffect(() => {
    if (typeof window === "undefined") return undefined;
    const onWake = () => {
      void reloadFullWorks({ silent: true });
    };
    window.addEventListener(JOB_WAKEUP_EVENT, onWake);
    return () => window.removeEventListener(JOB_WAKEUP_EVENT, onWake);
  }, [reloadFullWorks]);

  const rawList = useMemo(
    () => (fullWorks.status === "ready" ? fullWorks.items : (homeData.recentWorks || [])),
    [fullWorks.status, fullWorks.items, homeData.recentWorks],
  );
  const allCards = useMemo(() => rawList.map((wf) => formatWorkCard(wf)), [rawList]);
  const trimmedQuery = query.trim();
  const shownCards = useMemo(
    () => filterWorks(allCards, { tab: filter, query: trimmedQuery }),
    [allCards, filter, trimmedQuery],
  );

  const clearSearch = useCallback(() => {
    setQuery("");
    inputRef.current?.focus();
  }, []);

  const { reload: reloadHomeData } = homeData;
  const retryLoad = useCallback(() => {
    void reloadFullWorks({ silent: false });
    void reloadHomeData({ silent: false });
  }, [reloadFullWorks, reloadHomeData]);

  const activeFilterLabel = FILTER_OPTIONS.find((opt) => opt.value === filter)?.label || "全部";
  const showError = (fullWorks.status === "error" && rawList.length === 0) || (homeData.error && rawList.length === 0);
  const errorText = fullWorks.error || homeData.error;
  const isInitialLoading = (fullWorks.loading || homeData.loading) && allCards.length === 0;
  const showTools = !showError && !isInitialLoading && allCards.length > 0;

  return (
    <div className="m-page" data-page="works">
      <div className="m-page-in is-wide">
        {!phone ? (
          <div className="m-page-back">
            <LinkButton back onClick={onBack}>
              首页
            </LinkButton>
          </div>
        ) : null}
        <h1 className="m-page-h1">全部作品</h1>

        {showTools ? (
          <div className="m-works-tools">
            <div className="m-works-search">
              <Search className="m-works-search-ic" aria-hidden="true" />
              <input
                ref={inputRef}
                type="text"
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                onKeyDown={(e) => {
                  if (e.isComposing || e.keyCode === 229) return;
                  if (e.key === "Escape" && query) {
                    e.preventDefault();
                    e.stopPropagation();
                    setQuery("");
                  }
                }}
                placeholder="搜名字或材料，比如 杯垫、胡桃木"
                aria-label="搜作品"
                data-testid="works-search-input"
              />
              {query ? (
                <button
                  type="button"
                  className="m-works-search-clear"
                  aria-label="清空搜索"
                  data-testid="works-search-clear"
                  onClick={clearSearch}
                >
                  <CircleX aria-hidden="true" />
                </button>
              ) : null}
            </div>

            <div className="m-works-filter">
              <Segmented
                label="筛选作品"
                value={filter}
                onChange={setFilter}
                options={FILTER_OPTIONS}
              />
            </div>

            <div className="m-works-count" data-testid="works-count" role="status" aria-live="polite">
              <span className="m-num">{shownCards.length} 件</span>
              {fullWorks.reachedLimit ? (
                <span className="m-works-limit" data-testid="works-limit-note">
                  只搜最近 {RECENT_WORKFLOWS_MAX_LIMIT} 件
                </span>
              ) : null}
            </div>
          </div>
        ) : null}

        {showError ? (
          <Warn
            tone="warn"
            title="读取作品列表失败"
            action={
              <Button size="sm" variant="sec" onClick={retryLoad}>
                重试
              </Button>
            }
          >
            {errorText}
          </Warn>
        ) : isInitialLoading ? (
          <Spinner label="正在读取作品记录" />
        ) : shownCards.length === 0 ? (
          trimmedQuery ? (
            <Empty
              icon={<Search />}
              title={`没有找到“${trimmedQuery}”`}
              detail={
                filter !== "all"
                  ? `当前在「${activeFilterLabel}」里没有匹配${fullWorks.reachedLimit ? `（只搜最近 ${RECENT_WORKFLOWS_MAX_LIMIT} 件）` : ""}，可以清空搜索或看看「全部」。`
                  : `${fullWorks.reachedLimit ? `只搜最近 ${RECENT_WORKFLOWS_MAX_LIMIT} 件，` : ""}换个词试试，或清空搜索查看全部作品。`
              }
              actions={
                <>
                  <Button
                    variant="sec"
                    size="sm"
                    data-testid="works-empty-clear-search"
                    onClick={clearSearch}
                  >
                    清空搜索
                  </Button>
                  {filter !== "all" ? (
                    <Button variant="sec" size="sm" onClick={() => setFilter("all")}>
                      看全部
                    </Button>
                  ) : null}
                </>
              }
            />
          ) : (
            <Empty
              icon={<Layers />}
              title={filter === "all" ? "还没有刻过的作品" : "这个分类里还没有作品"}
              detail={filter === "all" ? "回到首页选一种方式开始第一次雕刻。" : "切换其他分类看看，或回到首页开始新作品。"}
              actions={
                <Button variant="sec" size="sm" onClick={() => (filter === "all" ? onNavigate("/") : setFilter("all"))}>
                  {filter === "all" ? "回到首页" : "看全部"}
                </Button>
              }
            />
          )
        ) : (
          <div className="m-covers is-grid" data-testid="works-grid">
            {shownCards.map((item) => (
              <button
                key={item.id}
                type="button"
                className="m-work-card"
                data-testid="work-item"
                data-work-id={item.id}
                onClick={() =>
                  item.sourceType === "draw"
                    ? onNavigate("/draw")
                    : onOpenMake(item.sourceType, item.workflow)
                }
              >
                <WorkCover
                  thumbPath={item.thumbPath}
                  material={item.material}
                  name={item.name}
                  sourceType={item.sourceType}
                  badge={item.badge}
                />
                <b className="m-work-name">{renderHighlight(item.name, trimmedQuery)}</b>
                {item.material || item.when ? (
                  <small className="m-work-meta">
                    {item.material ? renderHighlight(item.material, trimmedQuery) : null}
                    {item.material && item.when ? " · " : null}
                    {item.when || null}
                  </small>
                ) : null}
              </button>
            ))}
          </div>
        )}
      </div>
    </div>
  );
}
