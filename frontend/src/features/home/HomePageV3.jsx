import React, { useEffect, useMemo, useRef, useState } from "react";
import { Folder, Image as ImageIcon, PenTool, Type } from "lucide-react";
import { MAKE_FILE_ACCEPT, MAKE_IMAGE_ACCEPT } from "../../engrave/makeFileRouter.js";
import { Button, LinkButton, Spinner, Tile, Warn, useTheme } from "../../ui/index.js";
import { usePhoneLayout } from "../../shared/lib/phoneLayout.js";
import textLight from "./shots/text-light.webp";
import textDark from "./shots/text-dark.webp";
import photoLight from "./shots/photo-light.webp";
import photoDark from "./shots/photo-dark.webp";
import drawLight from "./shots/draw-light.webp";
import drawDark from "./shots/draw-dark.webp";
import fileLight from "./shots/file-light.webp";
import fileDark from "./shots/file-dark.webp";
import { HomeBanner } from "./HomeBanner.jsx";
import { HomeRunSection } from "./HomeRunSection.jsx";
import { WorkCover } from "./WorkCover.jsx";
import { buildHomeRunItems, formatWorkCard, resolveHomeRunHeading } from "./homeState.js";

const MAKE_CARDS = Object.freeze([
  {
    tool: "text",
    title: "写几个字",
    subtitle: "名字、祝福、门牌",
    tone: "blue",
    Icon: Type,
    lightShot: textLight,
    darkShot: textDark,
  },
  {
    tool: "image",
    title: "刻张照片",
    subtitle: "相册里选一张",
    tone: "orange",
    Icon: ImageIcon,
    lightShot: photoLight,
    darkShot: photoDark,
  },
  {
    tool: "draw",
    title: "自己画",
    subtitle: "随手画，或让 AI 画",
    tone: "indigo",
    Icon: PenTool,
    lightShot: drawLight,
    darkShot: drawDark,
  },
  {
    tool: "gcode",
    title: "打开文件",
    subtitle: "SVG、DXF、G 码",
    tone: "green",
    Icon: Folder,
    lightShot: fileLight,
    darkShot: fileDark,
  },
]);

const HOME_HAS_WORKS_CACHE_KEY = "moss_home_has_works_v1";

function readCachedHasWorks() {
  try {
    const raw = globalThis.localStorage?.getItem?.(HOME_HAS_WORKS_CACHE_KEY);
    if (raw === "1") return true;
    if (raw === "0") return false;
  } catch {
    // 禁用存储时退回默认
  }
  return null;
}

function writeCachedHasWorks(hasWorks) {
  try {
    globalThis.localStorage?.setItem?.(HOME_HAS_WORKS_CACHE_KEY, hasWorks ? "1" : "0");
  } catch {
    // 禁用存储时静默忽略
  }
}

/**
 * 新首页（版本三）：打开就问“想刻点什么？”，顶部状态横条 + 四张大图卡片 + 最近刻过。
 */
export function HomePageV3({
  homeData,
  runItems: injectedRunItems = null,
  hasRunningJob = false,
  resumeBusy = false,
  hasImageDraft = false,
  hasFileDraft = false,
  onResumeWork = null,
  onOpenMake,
  onPickMakeFile = null,
  onNavigate,
  onOpenConnection,
}) {
  const { theme } = useTheme();
  const phone = usePhoneLayout();
  const isDark = theme === "dark";
  const run = homeData.banners?.run || null;
  const [cachedHasWorks, setCachedHasWorks] = useState(readCachedHasWorks);
  const imageInputRef = useRef(null);
  const fileInputRef = useRef(null);

  const handleMakeCardClick = (tool) => {
    if (tool === "draw") {
      onNavigate("/draw");
      return;
    }
    if (tool === "image" && onPickMakeFile && !hasImageDraft && imageInputRef.current) {
      imageInputRef.current.value = "";
      imageInputRef.current.click();
      return;
    }
    if (tool === "gcode" && onPickMakeFile && !hasFileDraft && fileInputRef.current) {
      fileInputRef.current.value = "";
      fileInputRef.current.click();
      return;
    }
    onOpenMake(tool, null);
  };

  const runItems = useMemo(
    () => (Array.isArray(injectedRunItems) ? injectedRunItems : (run ? buildHomeRunItems({ ...run, recentWorks: homeData.recentWorks }) : [])),
    [injectedRunItems, run, homeData.recentWorks],
  );
  const hasRunCards = runItems.length > 0;
  const pageHeading = resolveHomeRunHeading(runItems);
  const hasRedBanner = Boolean(homeData.banners?.primary?.bad);

  const runningWorkflowIds = useMemo(() => {
    const ids = new Set();
    for (const item of runItems) {
      if (item.kind === "job" && item.view?.workflowId && !item.view.framing) {
        ids.add(item.view.workflowId);
      } else if (item.kind === "sending" && item.workflowId) {
        ids.add(item.workflowId);
      }
    }
    return ids;
  }, [runItems]);

  const rawRecentWorks = useMemo(
    () => (Array.isArray(homeData.recentWorks) ? homeData.recentWorks : []),
    [homeData.recentWorks],
  );
  useEffect(() => {
    if (homeData.loading || homeData.error) return;
    const next = rawRecentWorks.length > 0;
    setCachedHasWorks(next);
    writeCachedHasWorks(next);
  }, [homeData.loading, homeData.error, rawRecentWorks.length]);

  const cards = useMemo(() => {
    const source = hasRunCards && runningWorkflowIds.size > 0
      ? rawRecentWorks.filter((wf) => !runningWorkflowIds.has(String(wf?.workflow_id || "")))
      : rawRecentWorks;
    return source.slice(0, 8).map((wf) => {
      const card = formatWorkCard(wf);
      return runningWorkflowIds.has(card.id) && !card.badge ? { ...card, badge: "正在刻" } : card;
    });
  }, [rawRecentWorks, hasRunCards, runningWorkflowIds]);

  const isInitialLoading = Boolean(homeData.loading && rawRecentWorks.length === 0 && !homeData.error);
  // 空库且无在刻任务时电脑端放大成 2×2；加载期沿用上次是否空库的缓存避免四列骤跳
  const useLargeMakeGrid =
    !phone
    && !hasRunCards
    && cards.length === 0
    && (isInitialLoading ? cachedHasWorks === false : !homeData.error);

  const bannerNode = (
    <HomeBanner
      banners={homeData.banners}
      busyAction={resumeBusy ? "resume" : homeData.busyAction}
      hasRunningJob={hasRunningJob}
      unlockDisabled={homeData.unlockDisabled}
      unlockDisabledReason={homeData.unlockDisabledReason}
      onOpenConnection={onOpenConnection}
      onAckAirOff={homeData.acknowledgeAirOff}
      onAckHalt={homeData.acknowledgeHalt}
      onUnlockAlarm={homeData.unlockAlarm}
      onResumeWork={onResumeWork}
      onOpenMake={onOpenMake}
      onDismissStopped={homeData.dismissStopped}
      onDismissDone={homeData.dismissDone}
    />
  );

  return (
    <div className="m-page" data-page="home">
      {onPickMakeFile ? (
        <>
          <input
            ref={imageInputRef}
            type="file"
            accept={MAKE_IMAGE_ACCEPT}
            tabIndex={-1}
            aria-hidden="true"
            className="m-sr-only"
            data-testid="home-image-file-input"
            onChange={(e) => {
              const file = e.target.files?.[0] || null;
              e.target.value = "";
              if (file) onPickMakeFile(file, "image");
            }}
          />
          <input
            ref={fileInputRef}
            type="file"
            accept={MAKE_FILE_ACCEPT}
            tabIndex={-1}
            aria-hidden="true"
            className="m-sr-only"
            data-testid="home-open-file-input"
            onChange={(e) => {
              const file = e.target.files?.[0] || null;
              e.target.value = "";
              if (file) onPickMakeFile(file, "file");
            }}
          />
        </>
      ) : null}
      <div className="m-page-in is-wide">
        {!phone ? <h1 className="m-page-h1">{pageHeading}</h1> : null}

        {hasRedBanner ? bannerNode : null}

        {hasRunCards ? (
          <HomeRunSection run={run} items={runItems} onNavigate={onNavigate} />
        ) : null}

        {!hasRedBanner ? bannerNode : null}

        {hasRunCards ? (
          <div className="m-sec-head m-makes-head">
            <h2>接着准备下一件</h2>
          </div>
        ) : null}

        <div
          className={`m-makes${useLargeMakeGrid ? " is-large" : ""}${hasRunCards ? " is-slim" : ""}`}
          data-testid="home-make-grid"
        >
          {MAKE_CARDS.map(({ tool, title, subtitle, tone, Icon, lightShot, darkShot }) => (
            <button
              key={tool}
              type="button"
              className="m-make"
              data-testid={`home-make-${tool}`}
              onClick={() => handleMakeCardClick(tool)}
            >
              <span className="m-make-h">
                <Tile tone={tone} size="lg" icon={<Icon />} />
                <span className="m-make-tx">
                  <b className="m-make-title">{title}</b>
                  <small className="m-make-sub">{subtitle}</small>
                </span>
              </span>
              {!hasRunCards ? (
                <span className="m-make-art" aria-hidden="true">
                  <img
                    src={isDark ? darkShot : lightShot}
                    alt=""
                    className="m-make-img"
                    draggable="false"
                  />
                </span>
              ) : null}
            </button>
          ))}
        </div>

        {isInitialLoading && !useLargeMakeGrid ? (
          <div className="m-recent-loading" data-testid="home-recents-loading">
            <Spinner label="正在读取最近刻过…" />
          </div>
        ) : null}

        {homeData.error ? (
          <div className="m-recent-error">
            <Warn
              tone="warn"
              title="暂时读不到最近刻过的作品"
              action={
                <Button size="sm" variant="sec" onClick={() => void homeData.reload({ silent: false })}>
                  重试
                </Button>
              }
            >
              {homeData.error}
            </Warn>
          </div>
        ) : null}

        {cards.length > 0 ? (
          <section className="m-recents" aria-label="最近刻过" data-testid="home-recents">
            <div className="m-sec-head">
              <h2>最近刻过</h2>
              <LinkButton onClick={() => onNavigate("/?p=works")} data-testid="home-recents-all">
                全部
              </LinkButton>
            </div>
            <div className={`m-covers${hasRunCards ? " is-low" : ""}`}>
              {cards.map((item) => (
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
                  <b className="m-work-name">{item.name}</b>
                  {item.meta ? <small className="m-work-meta">{item.meta}</small> : null}
                </button>
              ))}
            </div>
          </section>
        ) : null}
      </div>
    </div>
  );
}
