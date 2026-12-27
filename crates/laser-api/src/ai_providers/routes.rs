use serde_json::json;

use crate::ApiService;
use crate::http::{failure, http_json};

pub(super) fn percent_decode_segment(raw: &str) -> Result<String, String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err("路径中的百分号编码不完整".into());
            }
            let hex_str =
                std::str::from_utf8(&bytes[i + 1..i + 3]).map_err(|_| "路径编码非法".to_owned())?;
            let val = u8::from_str_radix(hex_str, 16)
                .map_err(|_| "路径中的百分号编码不是有效十六进制".to_owned())?;
            out.push(val);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| "路径解码后不是有效 UTF-8".to_owned())
}

impl ApiService {
    /// 严格要求 `CallerContext::Desktop`（对齐 docs/developer/safety/ai-providers.md §4.14）：
    /// 局域网一律 403 `lan_read_only`；未启用桌面会话的普通回环、语音、MCP、网关一律 403 `desktop_session_required`。
    pub(crate) fn require_ai_provider_desktop_only(
        &self,
        ctx: &laser_contracts::CallerContext,
    ) -> Option<Vec<u8>> {
        if matches!(ctx, laser_contracts::CallerContext::Desktop) {
            return None;
        }
        if matches!(ctx, laser_contracts::CallerContext::Lan { .. }) {
            return Some(http_json(
                403,
                failure(
                    "手机 / 局域网连接不能查看或修改统一模型供应商账本，请在电脑桌面主窗口操作",
                    Some(json!({"error_code": "lan_read_only"})),
                ),
            ));
        }
        Some(http_json(
            403,
            failure(
                "统一模型供应商账本仅允许在已认证的 MOSS 桌面主窗口操作",
                Some(json!({"error_code": "desktop_session_required"})),
            ),
        ))
    }

    pub(crate) fn route_ai_providers(
        &self,
        method: &str,
        _path: &str,
        route: &str,
        body: &[u8],
        ctx: &laser_contracts::CallerContext,
    ) -> Option<Vec<u8>> {
        if route == "/api/ai/readiness" {
            return Some(if method == "GET" {
                self.handle_ai_readiness()
            } else {
                http_json(405, failure("仅支持 GET 请求", None))
            });
        }

        if route == "/api/ai-providers/catalog" {
            if let Some(denied) = self.require_ai_provider_desktop_only(ctx) {
                return Some(denied);
            }
            return Some(if method == "GET" {
                self.handle_ai_providers_catalog()
            } else {
                http_json(405, failure("仅支持 GET 请求", None))
            });
        }

        if route == "/api/ai/providers" {
            if let Some(denied) = self.require_ai_provider_desktop_only(ctx) {
                return Some(denied);
            }
            return Some(match method {
                "GET" => self.handle_ai_providers_get(),
                "POST" => self.handle_ai_providers_create(body),
                _ => http_json(405, failure("不支持的请求方法", None)),
            });
        }

        if let Some(rest) = route.strip_prefix("/api/ai/providers/") {
            if let Some(denied) = self.require_ai_provider_desktop_only(ctx) {
                return Some(denied);
            }
            if rest == "test" {
                return Some(if method == "POST" {
                    match self.prepare_ai_providers_test(body, ctx) {
                        Ok(prepared) => self.execute_ai_providers_test(prepared, None),
                        Err(reject) => reject,
                    }
                } else {
                    http_json(405, failure("仅支持 POST 请求", None))
                });
            }
            if rest == "cleanup-legacy" {
                return Some(if method == "POST" {
                    self.handle_ai_providers_cleanup_legacy(body)
                } else {
                    http_json(405, failure("仅支持 POST 请求", None))
                });
            }
            if rest == "model-catalog" {
                return Some(if method == "GET" {
                    self.handle_ai_model_catalog_get()
                } else {
                    http_json(405, failure("仅支持 GET 请求", None))
                });
            }
            if rest == "model-catalog/settings" {
                return Some(if method == "PUT" {
                    self.handle_ai_model_catalog_settings_put(body)
                } else {
                    http_json(405, failure("仅支持 PUT 请求", None))
                });
            }
            if rest == "model-catalog/sync" {
                return Some(if method == "POST" {
                    match self.prepare_ai_model_catalog_sync(body, ctx) {
                        Ok(prepared) => self.execute_ai_model_catalog_sync(prepared, None),
                        Err(reject) => reject,
                    }
                } else {
                    http_json(405, failure("仅支持 POST 请求", None))
                });
            }
            if let Some(provider_id) = rest.strip_suffix("/models/refresh") {
                return Some(if method == "POST" {
                    match self.prepare_ai_provider_models_refresh(provider_id, body, ctx) {
                        Ok(prepared) => self.execute_ai_provider_models_refresh(prepared, None),
                        Err(reject) => reject,
                    }
                } else {
                    http_json(405, failure("仅支持 POST 请求", None))
                });
            }
            if let Some(provider_id) = rest.strip_suffix("/key/reveal") {
                return Some(if method == "POST" {
                    self.handle_ai_provider_key_reveal(provider_id)
                } else {
                    http_json(405, failure("仅支持 POST 请求", None))
                });
            }
            if let Some((provider_id, encoded_model_id)) = rest.split_once("/models/") {
                return Some(match method {
                    "PUT" => {
                        self.handle_ai_provider_model_upsert(provider_id, encoded_model_id, body)
                    }
                    "DELETE" => {
                        self.handle_ai_provider_model_delete(provider_id, encoded_model_id, body)
                    }
                    _ => http_json(405, failure("仅支持 PUT / DELETE 请求", None)),
                });
            }
            if !rest.contains('/') {
                return Some(match method {
                    "PUT" => self.handle_ai_providers_update(rest, body),
                    "DELETE" => self.handle_ai_providers_delete(rest, body),
                    _ => http_json(405, failure("仅支持 PUT / DELETE 请求", None)),
                });
            }
            return Some(http_json(404, failure("未找到供应商账本子路由", None)));
        }

        if let Some(slot_raw) = route.strip_prefix("/api/ai/slots/") {
            if let Some(denied) = self.require_ai_provider_desktop_only(ctx) {
                return Some(denied);
            }
            if let Some(slot) = slot_raw.strip_suffix("/test") {
                if slot.is_empty() || slot.contains('/') {
                    return Some(http_json(404, failure("未找到槽位测试路由", None)));
                }
                return Some(if method == "POST" {
                    match self.prepare_ai_slot_test(slot, body, ctx) {
                        Ok(prepared) => self.execute_ai_slot_test(prepared, None),
                        Err(reject) => reject,
                    }
                } else {
                    http_json(405, failure("仅支持 POST /api/ai/slots/{slot}/test", None))
                });
            }
            return Some(if method == "PUT" && !slot_raw.contains('/') {
                self.handle_ai_slot_put(slot_raw, body)
            } else {
                http_json(405, failure("仅支持 PUT /api/ai/slots/{slot}", None))
            });
        }

        None
    }
}
