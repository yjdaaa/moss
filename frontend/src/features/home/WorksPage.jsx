import React, { useMemo, useState } from "react";
import { Layers } from "lucide-react";
import { Button, Empty, LinkButton, Segmented, Spinner, Warn } from "../../ui/index.js";
import { usePhoneLayout } from "../../shared/lib/phoneLayout.js";
import { WorkCover } from "./WorkCover.jsx";
import { filterWorksByTab, formatWorkCard } from "./homeState.js";

const FILTER_OPTIONS = Object.freeze([
  { value: "all", label: "全部" },
  { value: "completed", label: "刻完的" },
  { value: "incomplete", label: "没刻完" },
  { value: "ai", label: "小智刻的" },
]);

/**
 * 全部作品页（`/?p=works`）：按状态/来源筛选已刻作品；点一件回填到工作台，绝不直接重发。
 */
export function WorksPage({ homeData, onOpenMake, onNavigate, onBack }) {
  const phone = usePhoneLayout();
  const [filter, setFilter] = useState("all");

  const allCards = useMemo(
    () => (homeData.recentWorks || []).map((wf) => formatWorkCard(wf)),
    [homeData.recentWorks],
  );
  const shownCards = useMemo(() => filterWorksByTab(allCards, filter), [allCards, filter]);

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

        <div className="m-works-filter">
          <Segmented
            size="sm"
            label="筛选作品"
            value={filter}
            onChange={setFilter}
            options={FILTER_OPTIONS}
          />
        </div>

        {homeData.error ? (
          <Warn
            tone="warn"
            title="读取作品列表失败"
            action={
              <Button size="sm" variant="sec" onClick={() => void homeData.reload({ silent: false })}>
                重试
              </Button>
            }
          >
            {homeData.error}
          </Warn>
        ) : homeData.loading && allCards.length === 0 ? (
          <Spinner label="正在读取作品记录" />
        ) : shownCards.length === 0 ? (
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
                <b className="m-work-name">{item.name}</b>
                {item.meta ? <small className="m-work-meta">{item.meta}</small> : null}
              </button>
            ))}
          </div>
        )}
      </div>
    </div>
  );
}
