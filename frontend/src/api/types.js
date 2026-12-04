/**
 * MOSS 前端与后端 HTTP / Tauri 契约的 JSDoc 共享类型定义（与 `crates/laser-contracts` 及 `docs/developer/api-contracts.md` 对齐）。
 * 零运行时开销；供 `api/client.js`、`voiceApi.js`、页面与编辑器类型提示/校验共用。
 */

/**
 * @typedef {Object} ApiEnvelope
 * @property {boolean} success
 * @property {*} result
 * @property {Record<string, *>=} detail
 * @property {string=} error_code
 */

/**
 * @typedef {Object} RequestOptions
 * @property {AbortSignal=} signal
 * @property {number=} timeoutMs
 */

/**
 * @typedef {Object} JsonResult
 * @property {number} status
 * @property {boolean} ok
 * @property {boolean=} timedOut
 * @property {ApiEnvelope} data
 */

/**
 * @typedef {Object} PreviewTextResult
 * @property {boolean} ok
 * @property {number} status
 * @property {string} text
 * @property {string} error
 * @property {boolean=} timedOut
 */

/**
 * @typedef {Object} ConnectionSpecInput
 * @property {"serial" | "network"=} connection_mode
 * @property {"serial" | "network"=} preferred_mode
 * @property {string=} port
 * @property {number=} baudrate
 * @property {string=} network_host
 * @property {string=} host
 * @property {number=} network_telnet_port
 * @property {number=} telnet_port
 * @property {number=} network_http_port
 * @property {number=} http_port
 */

/**
 * @typedef {Object} MaterialRecommendation
 * @property {string} material
 * @property {number} thickness_mm
 * @property {number} matched_thickness_mm
 * @property {"surface" | "exact" | "nearest_thickness"} match
 * @property {string} laser_mode
 * @property {number} laser_max_power
 * @property {number} feed_rate
 * @property {number} passes
 * @property {string=} title
 * @property {string=} engraving_mode
 * @property {Record<string, *>=} fill_options
 * @property {Record<string, *>=} cut_options
 */

/**
 * @typedef {Object} SystemInfoResult
 * @property {string} version
 * @property {boolean} auto_check_update
 * @property {boolean} check_prerelease
 * @property {boolean} process_trace_enabled 完整过程记录开关（2026-12-04 n213 起未设置时默认 true，用户显式关闭才为 false）
 * @property {number} actual_port
 * @property {number} preferred_port
 * @property {boolean} is_fallback
 * @property {string} web_host
 * @property {Record<string, *>} mcp
 * @property {{ mode: "official" | "builtin", device_sessions: number | null, phase: string | null, level: number }} voice
 */

/**
 * @typedef {Object} ApprovalItem
 * @property {string} approval_id
 * @property {string} kind
 * @property {string} status
 * @property {string} source
 * @property {string} summary
 * @property {string} target_record
 * @property {string} digest
 * @property {number} created_at
 * @property {number} expires_at
 */

export {};

/**
 * 语音对话记录（2026-12-04 n213，经 `voice_asr_corpus_manage` 的 `chat_log_*` 动作读取；保存在本机 SQLite，不按条数删）。
 * @typedef {Object} ChatLogItem
 * @property {number} id 记录编号（翻页游标与删除用）
 * @property {number} at_ms 毫秒时间戳
 * @property {string} device_id
 * @property {string} session_id
 * @property {number} turn
 * @property {string} raw_asr
 * @property {string} corrected_asr
 * @property {Array<{name: string, arguments: string, result: string, blocked?: boolean, block_reason?: string}>} tools
 * @property {string} reply
 * @property {string} spoken
 * @property {string} outcome
 * @property {boolean=} has_audio 该轮是否有原始录音（`plain` 模式不带）
 *
 * @typedef {Object} ChatLogPage
 * @property {ChatLogItem[]} items 从新到旧
 * @property {boolean} has_more 是否还有更早的记录
 * @property {{at_ms: number, id: number} | null} next_cursor 下一页的 `before`
 *
 * @typedef {Object} ChatLogStats
 * @property {number} count 对话记录条数
 * @property {number} approx_bytes 文字库占用估算
 * @property {number | null} oldest_at_ms
 * @property {number | null} newest_at_ms
 * @property {number} retention_days 当前保留时长（天，0 永久；对话记录与过程记录共用）
 * @property {{enabled: boolean, bytes: number, days: number, low_disk: boolean, free_bytes: number | null}} trace 过程记录与录音占用，`low_disk` 为剩余空间低于 5 GB 已暂停保存录音
 * @property {{retention_days: number, count: number, approx_bytes: number, trace_days: number, trace_bytes: number} | null} would_delete 带 `retention_days` 查询时：改成这一档将删除的数量
 */
