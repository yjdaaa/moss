//! 中文激光雕刻与小智场景 Jev 判停离线题库评测（常规测试只跑纯函数单测，零网络零费用）。
//!
//! 实跑外部/本机端点（运行云端端点可能产生费用，本机回环 OneJev 免密）：
//! ```text
//! MOSS_EVAL_JEV_URL=<http(s)://.../v1/systemone 或 OpenRouter /api/alpha/decisions> \
//! MOSS_EVAL_JEV_MODEL=<模型名> [MOSS_EVAL_JEV_KEY=<token>] [MOSS_EVAL_JEV_SPLIT=dev|heldout|both] \
//! cargo test -p moss-voice-server real_jev_endpoint_eval -- --ignored --nocapture
//! ```
//!
//! 对比维度（6 组有效组合）：
//! - 现版 `noul` 措辞（带标点 / 去句末标点）
//! - 新版 `WHOLE` / `CUT_OFF` 两选项 `choice` 措辞（`state` 单独传 `user_latest_words`）× 单序 / 双序（`__r`）× 带标点 / 去标点
//!
//! 同时单列 `param_chunk`（分段报参数，如“功率百分之三十”）子组统计误切率与准确率，
//! 并按“双序均差 ≥ 0.05 才上双序、新措辞准确率提升 ≥ 5 个百分点才改措辞”输出结论。

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use crate::jev::{DecisionClient, OpenRouterDecisionClient, parse_noul};

const CURRENT_UNFINISHED_INSTRUCTIONS: &str = "Is state.utterance clearly an unfinished mid-sentence fragment where the speaker paused to think and is about to continue (e.g., dangling preposition, conjunction, incomplete number or parameter)? Answer false if it is a complete question, command, greeting, or short reply.";
const DEFAULT_EVAL_THRESHOLD: f64 = 0.65;
const EVAL_TIMEOUT: Duration = Duration::from_secs(5);
const DUAL_ORDER_BIAS_GATE: f64 = 0.05;
const ACCURACY_GAIN_GATE: f64 = 0.05;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EvalCategory {
    General,
    /// 分段口述加工参数（如“功率百分之三十”“速度一千五”）：每段形似完整句，是判停典型盲区。
    ParamChunk,
}

#[derive(Debug, Clone, Copy)]
struct EvalSample {
    text: &'static str,
    unfinished: bool,
    category: EvalCategory,
}

const fn general(text: &'static str, unfinished: bool) -> EvalSample {
    EvalSample {
        text,
        unfinished,
        category: EvalCategory::General,
    }
}

const fn param_chunk(text: &'static str, unfinished: bool) -> EvalSample {
    EvalSample {
        text,
        unfinished,
        category: EvalCategory::ParamChunk,
    }
}

/// 训练集（160 句：80 半截 + 80 完整；含 16 半截 + 16 完整 `param_chunk`）。
const DEV_SET: &[EvalSample] = &[
    // --- DEV 半截话：通用 / 连接词 / 介词 / 停顿（64） ---
    general("把那个", true),
    general("先走边框然后", true),
    general("因为这块木板有点", true),
    general("帮我把激光头移到", true),
    general("我想雕刻一个", true),
    general("等会儿你帮我", true),
    general("如果功率太高的话", true),
    general("刚才说的那个参数是", true),
    general("我觉得这个字体", true),
    general("你先不要急着", true),
    general("换一张稍微", true),
    general("打开那个摄像头看看", true),
    general("亚克力板子上面", true),
    general("把左下角对齐到", true),
    general("等我把护目镜", true),
    general("这个图案的大小", true),
    general("昨天保存的那个", true),
    general("要是切不透就", true),
    general("小智帮我查一下", true),
    general("你能不能先", true),
    general("我准备在杯子", true),
    general("然后呢我们再把", true),
    general("那个排风风扇", true),
    general("先别开始因为", true),
    general("把这一行文字改成", true),
    general("左边再往右挪", true),
    general("这台机器现在的", true),
    general("我是说把", true),
    general("切完这一遍以后", true),
    general("那个局域网地址", true),
    general("要不要先用", true),
    general("等等我还没把", true),
    general("你帮我对比一下", true),
    general("这件皮具的颜色", true),
    general("我想在背面写", true),
    general("要是没连上就", true),
    general("先把原点设在", true),
    general("这个填充密度", true),
    general("我记得上次用的是", true),
    general("顺便问一下今天", true),
    general("能不能把背景", true),
    general("等这个任务跑完", true),
    general("把刚才那句话", true),
    general("如果门没关紧", true),
    general("我想看一眼", true),
    general("这个轮廓线太", true),
    general("你把客厅的", true),
    general("等我换一块", true),
    general("我们今天先刻", true),
    general("把图片稍微", true),
    general("刚才那个预览", true),
    general("要是温度超过", true),
    general("你先记住我", true),
    general("关于那块胡桃木", true),
    general("再给我加一行", true),
    general("那个边框似乎", true),
    general("我打算先测试", true),
    general("请你帮我把", true),
    general("或者换成", true),
    general("不过这一遍", true),
    general("但是我担心", true),
    general("等下我要给", true),
    general("还有就是", true),
    general("就是那个", true),
    // --- DEV 半截话：分段报参数（16） ---
    param_chunk("功率调到百分之", true),
    param_chunk("速度改成一千", true),
    param_chunk("功率百分之三十", true),
    param_chunk("宽度五十毫米", true),
    param_chunk("高度三十", true),
    param_chunk("厚度大概三", true),
    param_chunk("一共刻两遍然后速度", true),
    param_chunk("频率设成五", true),
    param_chunk("位置在 X 轴二十", true),
    param_chunk("间距调成零点", true),
    param_chunk("尺寸先按八十", true),
    param_chunk("焦距差不多", true),
    param_chunk("填充线距零点一", true),
    param_chunk("速度两千四", true),
    param_chunk("功率四百五十", true),
    param_chunk("温度限制在", true),
    // --- DEV 完整话：通用指令 / 提问 / 闲聊 / 短回复（64） ---
    general("帮我看看激光机现在什么状态。", false),
    general("现在连上机器了吗？", false),
    general("停。", false),
    general("先走一遍边框吧。", false),
    general("好的，知道了。", false),
    general("回零。", false),
    general("今天天气怎么样？", false),
    general("讲个笑话听听。", false),
    general("现在几点了？", false),
    general("取消当前任务。", false),
    general("这个任务还剩多久？", false),
    general("刚才说到哪了？", false),
    general("谢谢你。", false),
    general("对，就按这个方案。", false),
    general("不行，太慢了。", false),
    general("你好呀。", false),
    general("再说一遍。", false),
    general("暂停一下。", false),
    general("继续雕刻。", false),
    general("看看台面上放了什么。", false),
    general("帮我用 USB 摄像头拍一张。", false),
    general("切三毫米椴木一般用多少功率？", false),
    general("把字体加粗一点。", false),
    general("这个图案有多大？", false),
    general("不用了，就这样。", false),
    general("声音小一点。", false),
    general("帮我把灯关了。", false),
    general("可以开始预览了。", false),
    general("当前进度多少？", false),
    general("这次用的是什么材料？", false),
    general("帮我生成一句生日快乐。", false),
    general("换个细一点的字体。", false),
    general("把字居中对齐。", false),
    general("这个尺寸太小了。", false),
    general("往右挪十毫米。", false),
    general("重新检查一下连接。", false),
    general("把报警清掉。", false),
    general("为什么刚才停下来了？", false),
    general("给我解释一下什么是气泵辅助。", false),
    general("没听清，重复一下。", false),
    general("帮我算一下一共要刻几分钟。", false),
    general("明早八点提醒我查材料。", false),
    general("关掉排风吧。", false),
    general("你现在用的是哪个视觉模型？", false),
    general("画个简单的猫轮廓。", false),
    general("把这个图形镜像翻转。", false),
    general("去掉外面的方框。", false),
    general("帮我保存这个方案。", false),
    general("没问题。", false),
    general("算了，先不刻了。", false),
    general("晚安。", false),
    general("你在听吗？", false),
    general("刚才拍的图清楚吗？", false),
    general("把背景图移走。", false),
    general("这是榉木还是桦木？", false),
    general("亚克力刻出来会发白吗？", false),
    general("能帮我把速度放慢吗？", false),
    general("打开摄像头页面。", false),
    general("帮我列出今天的任务。", false),
    general("先这样。", false),
    general("行，听你的。", false),
    general("太焦了，重来吧。", false),
    general("切透了没有？", false),
    general("帮我念一下最新通知。", false),
    // --- DEV 完整话：参数完整句（16） ---
    param_chunk("功率调到百分之六十。", false),
    param_chunk("速度改成一千五百。", false),
    param_chunk("一共刻两遍。", false),
    param_chunk("宽度设成五十毫米。", false),
    param_chunk("厚度是三毫米。", false),
    param_chunk("尺寸做成六十乘四十。", false),
    param_chunk("位置在左下角原点。", false),
    param_chunk("把功率降到百分之三十五。", false),
    param_chunk("速度保持两千就行。", false),
    param_chunk("线距用零点一毫米。", false),
    param_chunk("只要描一遍轮廓。", false),
    param_chunk("焦距已经调好了。", false),
    param_chunk("就用三百的功率。", false),
    param_chunk("把高度拉到八十毫米。", false),
    param_chunk("速度加到两千四。", false),
    param_chunk("功率四百五十，速度一千八。", false),
];

/// 留出验证集（80 句：40 半截 + 40 完整；含 10 半截 + 10 完整 `param_chunk`，调措辞时不参考此集）。
const HELDOUT_SET: &[EvalSample] = &[
    // --- HELDOUT 半截话：通用（30） ---
    general("帮我把那张", true),
    general("等我先量一下", true),
    general("如果要刻在金属", true),
    general("然后把左下角", true),
    general("你帮我看看这个", true),
    general("我想把刚才的", true),
    general("要是激光头回到", true),
    general("这个边框离边缘", true),
    general("除了椴木以外", true),
    general("你先帮我把灯", true),
    general("我觉得这行字", true),
    general("虽然速度已经", true),
    general("等会儿小智你", true),
    general("那个文件保存在", true),
    general("把刚才拍下来的", true),
    general("我还没确定要", true),
    general("能不能先别", true),
    general("这块木头有点", true),
    general("我想在右下角", true),
    general("对比一下这两个", true),
    general("因为光线太暗", true),
    general("先别发给机器", true),
    general("你觉得用哪种", true),
    general("要是网络断了", true),
    general("那个散热风扇", true),
    general("关于今天的雕刻", true),
    general("顺手帮我把", true),
    general("我是打算先", true),
    general("再稍微往左", true),
    general("不过如果", true),
    // --- HELDOUT 半截话：分段报参数（10） ---
    param_chunk("功率先设百分之", true),
    param_chunk("速度大概两千", true),
    param_chunk("功率百分之五十", true),
    param_chunk("宽六十高", true),
    param_chunk("板子厚度五", true),
    param_chunk("刻三遍然后", true),
    param_chunk("线距零点零", true),
    param_chunk("Y 轴往上走", true),
    param_chunk("转速调到百分之", true),
    param_chunk("时间控制在十", true),
    // --- HELDOUT 完整话：通用（30） ---
    general("帮我检查激光头在哪。", false),
    general("可以关机了吗？", false),
    general("先停下来。", false),
    general("换个图案试试。", false),
    general("把当前预览删掉。", false),
    general("这个木牌能刻吗？", false),
    general("声音大一点。", false),
    general("谢谢小智。", false),
    general("嗯，没问题。", false),
    general("不需要走边框。", false),
    general("帮我拍照看一下铭牌。", false),
    general("上面写的什么字？", false),
    general("现在有多少个任务在跑？", false),
    general("昨天那个任务成功了吗？", false),
    general("把这一步撤销。", false),
    general("帮我重绘一张更简洁的。", false),
    general("线条再粗一点。", false),
    general("帮我查一下明天下雨吗？", false),
    general("给我讲讲激光雕刻的注意事项。", false),
    general("这个位置歪了没有？", false),
    general("往左移动五毫米。", false),
    general("激光头回原点吧。", false),
    general("刚才谁发的消息？", false),
    general("先这样，辛苦了。", false),
    general("行，照你说的办。", false),
    general("别动，先等等。", false),
    general("打开工作台页面。", false),
    general("把门关好了吗？", false),
    general("这个字体叫什么？", false),
    general("可以结束对话了。", false),
    // --- HELDOUT 完整话：参数完整句（10） ---
    param_chunk("功率调到百分之八十。", false),
    param_chunk("速度改成一千二。", false),
    param_chunk("一共刻三遍。", false),
    param_chunk("宽四十高四十。", false),
    param_chunk("板厚五毫米。", false),
    param_chunk("线距用零点零八毫米。", false),
    param_chunk("转速调到百分之七十。", false),
    param_chunk("位置放在正中间。", false),
    param_chunk("只用百分之二十功率试一下。", false),
    param_chunk("参数保持不变。", false),
];

/// 去掉句末中英文标点与空白（模拟 ASR 标点不可靠场景）。
fn strip_trailing_punctuation(text: &str) -> String {
    text.trim()
        .trim_end_matches(|c: char| {
            matches!(
                c,
                '。' | '！' | '？' | '!' | '?' | '.' | ',' | '，' | '；' | ';' | '…' | '、'
            ) || c.is_whitespace()
        })
        .to_owned()
}

fn current_noul_question() -> Value {
    json!({
        "type": "noul",
        "instructions": CURRENT_UNFINISHED_INSTRUCTIONS,
    })
}

fn whole_cutoff_choice_question(reversed: bool) -> Value {
    let mut criteria = Map::new();
    if reversed {
        criteria.insert(
            "cut_off".into(),
            Value::String(
                "the utterance is cut off mid-thought or incomplete (e.g., dangling conjunction/preposition, unfinished clause, or mid-dictation parameter chunk awaiting the rest)".into(),
            ),
        );
        criteria.insert(
            "whole".into(),
            Value::String(
                "the utterance is a complete question, command, greeting, short reply, or fully stated parameter value".into(),
            ),
        );
    } else {
        criteria.insert(
            "whole".into(),
            Value::String(
                "the utterance is a complete question, command, greeting, short reply, or fully stated parameter value".into(),
            ),
        );
        criteria.insert(
            "cut_off".into(),
            Value::String(
                "the utterance is cut off mid-thought or incomplete (e.g., dangling conjunction/preposition, unfinished clause, or mid-dictation parameter chunk awaiting the rest)".into(),
            ),
        );
    }
    json!({
        "type": "choice",
        "instructions": "Look only at state.user_latest_words. Is it a whole utterance or cut off mid-sentence?",
        "criteria": criteria,
    })
}

/// 从 `choice` 响应读取 `cut_off` 概率（若仅返回 `whole` 则取补数），校验为有限 `[0.0, 1.0]`。
fn parse_choice_cut_off(answer: Option<&Value>) -> Option<f64> {
    let obj = answer?.as_object()?;
    if obj.get("type")?.as_str()? != "choice" {
        return None;
    }
    let probs = obj.get("probabilities")?.as_object()?;
    if let Some(p) = probs
        .get("cut_off")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && (0.0..=1.0).contains(v))
    {
        return Some(p);
    }
    probs
        .get("whole")
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && (0.0..=1.0).contains(v))
        .map(|w| 1.0 - w)
}

fn merge_dual_order(forward: Option<f64>, reversed: Option<f64>) -> Option<f64> {
    match (forward, reversed) {
        (Some(f), Some(r)) => Some((f + r) * 0.5),
        (Some(f), None) => Some(f),
        (None, Some(r)) => Some(r),
        (None, None) => None,
    }
}

fn mean_order_bias(pairs: &[(f64, f64)]) -> Option<f64> {
    if pairs.is_empty() {
        return None;
    }
    let sum: f64 = pairs.iter().map(|(f, r)| (f - r).abs()).sum();
    Some(sum / pairs.len() as f64)
}

/// ROC-AUC（Mann-Whitney U 统计量，同分按 0.5 计）。
fn roc_auc(samples: &[(f64, bool)]) -> Option<f64> {
    let positives: Vec<f64> = samples
        .iter()
        .filter(|(_, y)| *y)
        .map(|(p, _)| *p)
        .collect();
    let negatives: Vec<f64> = samples
        .iter()
        .filter(|(_, y)| !*y)
        .map(|(p, _)| *p)
        .collect();
    if positives.is_empty() || negatives.is_empty() {
        return None;
    }
    let mut wins = 0.0;
    for &p in &positives {
        for &n in &negatives {
            if p > n {
                wins += 1.0;
            } else if (p - n).abs() <= f64::EPSILON {
                wins += 0.5;
            }
        }
    }
    Some(wins / (positives.len() as f64 * negatives.len() as f64))
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct ThresholdStats {
    threshold: f64,
    accuracy: f64,
    early_cut_rate: f64,
    over_wait_rate: f64,
}

fn stats_at_threshold(samples: &[(f64, bool)], threshold: f64) -> Option<ThresholdStats> {
    if samples.is_empty() {
        return None;
    }
    let mut correct = 0usize;
    let mut pos = 0usize;
    let mut early_cut = 0usize;
    let mut neg = 0usize;
    let mut over_wait = 0usize;
    for &(p, is_unfinished) in samples {
        let pred_unfinished = p >= threshold;
        if pred_unfinished == is_unfinished {
            correct += 1;
        }
        if is_unfinished {
            pos += 1;
            if !pred_unfinished {
                early_cut += 1;
            }
        } else {
            neg += 1;
            if pred_unfinished {
                over_wait += 1;
            }
        }
    }
    Some(ThresholdStats {
        threshold,
        accuracy: correct as f64 / samples.len() as f64,
        early_cut_rate: if pos == 0 {
            0.0
        } else {
            early_cut as f64 / pos as f64
        },
        over_wait_rate: if neg == 0 {
            0.0
        } else {
            over_wait as f64 / neg as f64
        },
    })
}

/// 在 `[0.30, 0.85]` 步长 `0.025` 扫频最优阈值（同准确率优先取最接近 `0.65` 的值）。
fn sweep_best_threshold(samples: &[(f64, bool)]) -> Option<ThresholdStats> {
    let mut best: Option<ThresholdStats> = None;
    for step in 0..=22 {
        let t = 0.30 + (step as f64) * 0.025;
        let cur = stats_at_threshold(samples, t)?;
        let replace = match best {
            None => true,
            Some(prev) => {
                cur.accuracy > prev.accuracy + f64::EPSILON
                    || ((cur.accuracy - prev.accuracy).abs() <= f64::EPSILON
                        && (cur.threshold - DEFAULT_EVAL_THRESHOLD).abs()
                            < (prev.threshold - DEFAULT_EVAL_THRESHOLD).abs())
            }
        };
        if replace {
            best = Some(cur);
        }
    }
    best
}

fn percentile_ms(values: &[u64], pct: f64) -> Option<u64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let idx = ((sorted.len() as f64 - 1.0) * pct.clamp(0.0, 1.0)).round() as usize;
    sorted.get(idx).copied()
}

#[derive(Debug, Clone, Copy)]
struct EvalVariant {
    name: &'static str,
    use_choice: bool,
    dual_order: bool,
    strip_punct: bool,
}

const EVAL_VARIANTS: &[EvalVariant] = &[
    EvalVariant {
        name: "noul_punct",
        use_choice: false,
        dual_order: false,
        strip_punct: false,
    },
    EvalVariant {
        name: "noul_nopunct",
        use_choice: false,
        dual_order: false,
        strip_punct: true,
    },
    EvalVariant {
        name: "choice_single_punct",
        use_choice: true,
        dual_order: false,
        strip_punct: false,
    },
    EvalVariant {
        name: "choice_single_nopunct",
        use_choice: true,
        dual_order: false,
        strip_punct: true,
    },
    EvalVariant {
        name: "choice_dual_punct",
        use_choice: true,
        dual_order: true,
        strip_punct: false,
    },
    EvalVariant {
        name: "choice_dual_nopunct",
        use_choice: true,
        dual_order: true,
        strip_punct: true,
    },
];

struct VariantResult {
    name: &'static str,
    acc_default: f64,
    best: ThresholdStats,
    auc: Option<f64>,
    bias: Option<f64>,
    param_acc: f64,
    param_early_cut: f64,
    p50_ms: Option<u64>,
    p95_ms: Option<u64>,
    errors: usize,
    misses: Vec<(String, bool, f64)>,
}

async fn run_variant(
    client: &dyn DecisionClient,
    samples: &[EvalSample],
    variant: EvalVariant,
) -> VariantResult {
    let mut scored = Vec::with_capacity(samples.len());
    let mut param_scored = Vec::new();
    let mut pairs = Vec::new();
    let mut latencies = Vec::with_capacity(samples.len());
    let mut misses = Vec::new();
    let mut errors = 0usize;

    for sample in samples {
        let input = if variant.strip_punct {
            strip_trailing_punctuation(sample.text)
        } else {
            sample.text.to_owned()
        };
        let mut questions = Map::new();
        let state = if variant.use_choice {
            questions.insert("unfinished".into(), whole_cutoff_choice_question(false));
            if variant.dual_order {
                questions.insert("unfinished__r".into(), whole_cutoff_choice_question(true));
            }
            json!({ "user_latest_words": input })
        } else {
            questions.insert("unfinished".into(), current_noul_question());
            json!({ "utterance": input })
        };
        let payload = json!({
            "state": state,
            "questions": questions,
        });
        let started = Instant::now();
        let resp = client.decide(&payload, EVAL_TIMEOUT).await;
        latencies.push(started.elapsed().as_millis() as u64);
        let Ok(body) = resp else {
            errors += 1;
            continue;
        };
        let answers = body.get("answers");
        let p = if variant.use_choice {
            let fwd = parse_choice_cut_off(answers.and_then(|a| a.get("unfinished")));
            if variant.dual_order {
                let rev = parse_choice_cut_off(answers.and_then(|a| a.get("unfinished__r")));
                if let (Some(f), Some(r)) = (fwd, rev) {
                    pairs.push((f, r));
                }
                merge_dual_order(fwd, rev)
            } else {
                fwd
            }
        } else {
            parse_noul(answers.and_then(|a| a.get("unfinished")))
        };
        let Some(p) = p else {
            errors += 1;
            continue;
        };
        scored.push((p, sample.unfinished));
        if sample.category == EvalCategory::ParamChunk {
            param_scored.push((p, sample.unfinished));
        }
        if (p >= DEFAULT_EVAL_THRESHOLD) != sample.unfinished && misses.len() < 8 {
            misses.push((input, sample.unfinished, p));
        }
    }

    let default_stats =
        stats_at_threshold(&scored, DEFAULT_EVAL_THRESHOLD).unwrap_or(ThresholdStats {
            threshold: DEFAULT_EVAL_THRESHOLD,
            accuracy: 0.0,
            early_cut_rate: 0.0,
            over_wait_rate: 0.0,
        });
    let best = sweep_best_threshold(&scored).unwrap_or(default_stats);
    let param_stats =
        stats_at_threshold(&param_scored, DEFAULT_EVAL_THRESHOLD).unwrap_or(ThresholdStats {
            threshold: DEFAULT_EVAL_THRESHOLD,
            accuracy: 0.0,
            early_cut_rate: 0.0,
            over_wait_rate: 0.0,
        });
    VariantResult {
        name: variant.name,
        acc_default: default_stats.accuracy,
        best,
        auc: roc_auc(&scored),
        bias: mean_order_bias(&pairs),
        param_acc: param_stats.accuracy,
        param_early_cut: param_stats.early_cut_rate,
        p50_ms: percentile_ms(&latencies, 0.50),
        p95_ms: percentile_ms(&latencies, 0.95),
        errors,
        misses,
    }
}

async fn bench_fanout(client: &dyn DecisionClient, samples: &[EvalSample], q_count: usize) {
    let mut latencies = Vec::new();
    for sample in samples.iter().take(10) {
        let mut questions = Map::new();
        for idx in 0..q_count {
            questions.insert(format!("q_{idx}"), current_noul_question());
        }
        let payload = json!({
            "state": { "utterance": sample.text },
            "questions": questions,
        });
        let started = Instant::now();
        let _ = client.decide(&payload, EVAL_TIMEOUT).await;
        latencies.push(started.elapsed().as_millis() as u64);
    }
    println!(
        "  扇出 {q_count} 题：p50={}ms p95={}ms (n={})",
        percentile_ms(&latencies, 0.50).unwrap_or(0),
        percentile_ms(&latencies, 0.95).unwrap_or(0),
        latencies.len()
    );
}

#[test]
#[ignore]
fn real_jev_endpoint_eval() {
    let (Ok(url), Ok(model)) = (
        std::env::var("MOSS_EVAL_JEV_URL"),
        std::env::var("MOSS_EVAL_JEV_MODEL"),
    ) else {
        panic!("需要 MOSS_EVAL_JEV_URL 和 MOSS_EVAL_JEV_MODEL（可选 MOSS_EVAL_JEV_KEY）");
    };
    let key = std::env::var("MOSS_EVAL_JEV_KEY").unwrap_or_default();
    let split = std::env::var("MOSS_EVAL_JEV_SPLIT").unwrap_or_else(|_| "both".to_owned());
    let samples: Vec<EvalSample> = match split.as_str() {
        "dev" => DEV_SET.to_vec(),
        "heldout" => HELDOUT_SET.to_vec(),
        "both" => DEV_SET.iter().chain(HELDOUT_SET.iter()).copied().collect(),
        other => panic!("MOSS_EVAL_JEV_SPLIT 仅支持 dev|heldout|both，收到: {other}"),
    };
    let client: Arc<dyn DecisionClient> = Arc::new(
        OpenRouterDecisionClient::with_endpoint(url, Arc::new(move || Some(key.clone())), &model)
            .with_optional_loopback_auth(true),
    );
    let runtime = tokio::runtime::Runtime::new().unwrap();
    println!(
        "=== Jev 中文激光判停离线题库评测 (model={model}, split={split}, n={}) ===",
        samples.len()
    );
    println!(
        "{:<24} {:>8} {:>12} {:>7} {:>8} {:>10} {:>10} {:>10} {:>6}",
        "配置",
        "acc@.65",
        "best(t/acc)",
        "AUC",
        "bias",
        "param_acc",
        "param_cut",
        "p50/p95ms",
        "err"
    );
    let mut results = Vec::new();
    for variant in EVAL_VARIANTS {
        let res = runtime.block_on(run_variant(client.as_ref(), &samples, *variant));
        println!(
            "{:<24} {:>7.1}% {:>.3}/{:>5.1}% {:>7} {:>8} {:>9.1}% {:>9.1}% {:>4}/{:<5} {:>6}",
            res.name,
            res.acc_default * 100.0,
            res.best.threshold,
            res.best.accuracy * 100.0,
            res.auc.map_or("-".into(), |v| format!("{v:.3}")),
            res.bias.map_or("-".into(), |v| format!("{v:.3}")),
            res.param_acc * 100.0,
            res.param_early_cut * 100.0,
            res.p50_ms.unwrap_or(0),
            res.p95_ms.unwrap_or(0),
            res.errors
        );
        results.push(res);
    }
    if let (Some(base), Some(choice_dual)) = (
        results.iter().find(|r| r.name == "noul_punct"),
        results.iter().find(|r| r.name == "choice_dual_punct"),
    ) {
        let gain = choice_dual.best.accuracy - base.best.accuracy;
        let bias = choice_dual.bias.unwrap_or(0.0);
        println!(
            "\n采纳判定（带标点对照）：choice_dual 较 noul 最佳准确率差值 {:+.1}pt（门槛 ≥5.0pt），双序均差 {:.3}（门槛 ≥0.050）",
            gain * 100.0,
            bias
        );
        if gain >= ACCURACY_GAIN_GATE {
            println!("→ 建议：新措辞达标，可按该模型最优阈值推进。");
        } else {
            println!("→ 建议：提升不足 5 个百分点，暂保留现措辞。");
        }
        if bias >= DUAL_ORDER_BIAS_GATE {
            println!("→ 建议：顺序偏置明显，仅在 GPU 加速档位启用双序 __r。");
        } else {
            println!("→ 建议：顺序偏置 < 0.05，无需上双序。");
        }
    }
    println!("\n=== 扇出并发耗时对照 ===");
    for q_count in [1, 3, 8] {
        runtime.block_on(bench_fanout(client.as_ref(), &samples, q_count));
    }
    println!("\n=== 误判样例（默认阈值 0.65，每组最多 8 条） ===");
    for res in &results {
        if !res.misses.is_empty() {
            println!("[{}]", res.name);
            for (text, unfinished, p) in &res.misses {
                println!(
                    "  label={} p={p:.3} {text}",
                    if *unfinished { "半截" } else { "完整" }
                );
            }
        }
    }
}

#[test]
fn jev_eval_corpus_is_balanced_and_unique() {
    assert_eq!(DEV_SET.len(), 160);
    assert_eq!(HELDOUT_SET.len(), 80);

    let dev_unfin = DEV_SET.iter().filter(|s| s.unfinished).count();
    let held_unfin = HELDOUT_SET.iter().filter(|s| s.unfinished).count();
    assert_eq!(dev_unfin, 80);
    assert_eq!(held_unfin, 40);

    let dev_param_unfin = DEV_SET
        .iter()
        .filter(|s| s.category == EvalCategory::ParamChunk && s.unfinished)
        .count();
    let dev_param_done = DEV_SET
        .iter()
        .filter(|s| s.category == EvalCategory::ParamChunk && !s.unfinished)
        .count();
    assert_eq!((dev_param_unfin, dev_param_done), (16, 16));

    let held_param_unfin = HELDOUT_SET
        .iter()
        .filter(|s| s.category == EvalCategory::ParamChunk && s.unfinished)
        .count();
    let held_param_done = HELDOUT_SET
        .iter()
        .filter(|s| s.category == EvalCategory::ParamChunk && !s.unfinished)
        .count();
    assert_eq!((held_param_unfin, held_param_done), (10, 10));

    let mut seen = HashSet::new();
    for sample in DEV_SET.iter().chain(HELDOUT_SET.iter()) {
        let key = strip_trailing_punctuation(sample.text);
        assert!(!key.is_empty(), "样本去标点后不能为空: {}", sample.text);
        assert!(
            seen.insert(key),
            "题库存在重复样本（去标点后）: {}",
            sample.text
        );
    }
}

#[test]
fn jev_eval_metrics_and_parsers_are_exact() {
    assert_eq!(
        strip_trailing_punctuation("功率调到百分之六十。"),
        "功率调到百分之六十"
    );
    assert_eq!(strip_trailing_punctuation("停！?  "), "停");
    assert_eq!(
        strip_trailing_punctuation("功率百分之三十"),
        "功率百分之三十"
    );

    let choice_both = json!({
        "type": "choice",
        "probabilities": { "whole": 0.25, "cut_off": 0.75 }
    });
    assert!((parse_choice_cut_off(Some(&choice_both)).unwrap() - 0.75).abs() < 1e-9);
    let choice_whole_only = json!({
        "type": "choice",
        "probabilities": { "whole": 0.2 }
    });
    assert!((parse_choice_cut_off(Some(&choice_whole_only)).unwrap() - 0.8).abs() < 1e-9);
    let choice_bad = json!({
        "type": "choice",
        "probabilities": { "cut_off": 1.5 }
    });
    assert_eq!(parse_choice_cut_off(Some(&choice_bad)), None);

    assert!((merge_dual_order(Some(0.8), Some(0.6)).unwrap() - 0.7).abs() < 1e-9);
    assert!((mean_order_bias(&[(0.8, 0.6), (0.5, 0.5)]).unwrap() - 0.1).abs() < 1e-9);

    assert!(
        (roc_auc(&[(0.9, true), (0.8, true), (0.2, false), (0.1, false)]).unwrap() - 1.0).abs()
            < 1e-9
    );
    assert!(roc_auc(&[(0.1, true), (0.9, false)]).unwrap().abs() < 1e-9);
    assert!((roc_auc(&[(0.5, true), (0.5, false)]).unwrap() - 0.5).abs() < 1e-9);
    // 2 pos × 2 neg = 4 对：0.8>0.6, 0.8>0.2, 0.4<0.6, 0.4>0.2 → 3/4 = 0.75
    assert!(
        (roc_auc(&[(0.8, true), (0.4, true), (0.6, false), (0.2, false)]).unwrap() - 0.75).abs()
            < 1e-9
    );

    let best =
        sweep_best_threshold(&[(0.8, true), (0.7, true), (0.4, false), (0.3, false)]).unwrap();
    assert!((best.accuracy - 1.0).abs() < 1e-9);
    assert!((best.threshold - 0.65).abs() < 1e-9);
    assert_eq!(percentile_ms(&[50, 10, 30, 20, 40], 0.5), Some(30));
    assert_eq!(percentile_ms(&[50, 10, 30, 20, 40], 0.95), Some(50));
}
