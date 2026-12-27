/// 无持久化 `RuntimeStore` 时的内存兼容适配器，将 `workflows` / `calibrations` 内存表统一纳入
/// `RuntimeStore` 契约，使单套 `handle_workflow_store_request` 覆盖持久化与纯内存两种运行态。
pub(super) struct LegacyMapStore<'a> {
    pub(super) workflows:
        &'a std::sync::Mutex<std::collections::BTreeMap<String, serde_json::Value>>,
    pub(super) calibrations:
        &'a std::sync::Mutex<std::collections::BTreeMap<String, serde_json::Value>>,
}

impl<'a> LegacyMapStore<'a> {
    fn map_for(
        &self,
        kind: laser_runtime::RecordKind,
    ) -> &'a std::sync::Mutex<std::collections::BTreeMap<String, serde_json::Value>> {
        match kind {
            laser_runtime::RecordKind::Workflow => self.workflows,
            laser_runtime::RecordKind::Calibration => self.calibrations,
        }
    }
}

impl laser_runtime::RuntimeStore for LegacyMapStore<'_> {
    fn get(
        &self,
        kind: laser_runtime::RecordKind,
        id: &str,
    ) -> Result<Option<laser_runtime::StoredRecord>, laser_runtime::SchemaError> {
        let guard = self
            .map_for(kind)
            .lock()
            .map_err(|_| laser_runtime::SchemaError::Busy)?;
        let Some(payload) = guard.get(id).cloned() else {
            return Ok(None);
        };
        let status = payload
            .get("status")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        Ok(Some(laser_runtime::StoredRecord {
            kind,
            id: id.to_owned(),
            status,
            payload,
        }))
    }

    fn put(&self, record: &laser_runtime::StoredRecord) -> Result<(), laser_runtime::SchemaError> {
        let mut guard = self
            .map_for(record.kind)
            .lock()
            .map_err(|_| laser_runtime::SchemaError::Busy)?;
        let mut payload = record.payload.clone();
        if let Some(status) = record.status.as_deref()
            && let Some(obj) = payload.as_object_mut()
        {
            obj.insert(
                "status".into(),
                serde_json::Value::String(status.to_owned()),
            );
        }
        if record.kind == laser_runtime::RecordKind::Workflow
            && !payload["feedback_history"].is_array()
            && let Some(history) = guard
                .get(&record.id)
                .and_then(|prev| prev.get("feedback_history"))
                .filter(|v| v.is_array())
        {
            payload["feedback_history"] = history.clone();
        }
        guard.insert(record.id.clone(), payload);
        Ok(())
    }

    fn set_status(
        &self,
        kind: laser_runtime::RecordKind,
        id: &str,
        status: &str,
        now: f64,
    ) -> Result<bool, laser_runtime::SchemaError> {
        let mut guard = self
            .map_for(kind)
            .lock()
            .map_err(|_| laser_runtime::SchemaError::Busy)?;
        let Some(record) = guard.get_mut(id) else {
            return Ok(false);
        };
        record["status"] = serde_json::Value::String(status.to_owned());
        record["updated_at"] = serde_json::json!(now as u64);
        Ok(true)
    }

    fn list_recent(
        &self,
        kind: laser_runtime::RecordKind,
        limit: usize,
    ) -> Result<Vec<laser_runtime::StoredRecord>, laser_runtime::SchemaError> {
        let guard = self
            .map_for(kind)
            .lock()
            .map_err(|_| laser_runtime::SchemaError::Busy)?;
        let mut records: Vec<laser_runtime::StoredRecord> = guard
            .iter()
            .map(|(id, payload)| {
                let status = payload
                    .get("status")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned);
                laser_runtime::StoredRecord {
                    kind,
                    id: id.clone(),
                    status,
                    payload: payload.clone(),
                }
            })
            .collect();
        let ts = |v: &serde_json::Value| {
            v.get("updated_at")
                .and_then(serde_json::Value::as_f64)
                .or_else(|| v.get("created_at").and_then(serde_json::Value::as_f64))
                .unwrap_or(0.0)
        };
        records.sort_by(|a, b| {
            ts(&b.payload)
                .total_cmp(&ts(&a.payload))
                .then_with(|| a.id.cmp(&b.id))
        });
        records.truncate(limit);
        Ok(records)
    }

    fn save_feedback(
        &self,
        workflow_id: &str,
        feedback: &serde_json::Value,
    ) -> Result<bool, laser_runtime::SchemaError> {
        let mut guard = self
            .workflows
            .lock()
            .map_err(|_| laser_runtime::SchemaError::Busy)?;
        let Some(payload) = guard.get_mut(workflow_id) else {
            return Ok(false);
        };
        laser_runtime::store::merge_feedback(payload, feedback);
        Ok(true)
    }

    fn adopt_feedback(
        &self,
        workflow_id: &str,
        feedback: &serde_json::Value,
        preview: &laser_runtime::StoredRecord,
    ) -> Result<bool, laser_runtime::SchemaError> {
        let mut guard = self
            .workflows
            .lock()
            .map_err(|_| laser_runtime::SchemaError::Busy)?;
        let Some(payload) = guard.get_mut(workflow_id) else {
            return Ok(false);
        };
        if !laser_runtime::store::feedback_adoptable(payload, feedback) {
            return Ok(false);
        }
        laser_runtime::store::merge_feedback(payload, feedback);
        guard.insert(preview.id.clone(), preview.payload.clone());
        Ok(true)
    }

    fn list_workflows(
        &self,
        query: &laser_runtime::store::WorkflowQuery,
    ) -> Result<Vec<laser_runtime::StoredRecord>, laser_runtime::SchemaError> {
        let guard = self
            .workflows
            .lock()
            .map_err(|_| laser_runtime::SchemaError::Busy)?;
        let mut records: Vec<laser_runtime::StoredRecord> = guard
            .iter()
            .filter_map(|(id, payload)| {
                let status = payload
                    .get("status")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned);
                let rec = laser_runtime::StoredRecord {
                    kind: laser_runtime::RecordKind::Workflow,
                    id: id.clone(),
                    status,
                    payload: payload.clone(),
                };
                laser_runtime::store::matches_workflow_query(&rec, query).then_some(rec)
            })
            .collect();
        let ts = |v: &serde_json::Value| {
            v.get("updated_at")
                .and_then(serde_json::Value::as_f64)
                .or_else(|| v.get("created_at").and_then(serde_json::Value::as_f64))
                .unwrap_or(0.0)
        };
        records.sort_by(|a, b| {
            ts(&b.payload)
                .total_cmp(&ts(&a.payload))
                .then_with(|| a.id.cmp(&b.id))
        });
        records.truncate(query.limit);
        Ok(records)
    }

    fn replace_draft(
        &self,
        old_id: &str,
        new_record: &laser_runtime::StoredRecord,
    ) -> Result<laser_runtime::store::ReplaceDraftOutcome, laser_runtime::SchemaError> {
        let mut guard = self
            .workflows
            .lock()
            .map_err(|_| laser_runtime::SchemaError::Busy)?;
        let Some(existing) = guard.get(old_id) else {
            return Ok(laser_runtime::store::ReplaceDraftOutcome::NotFound);
        };
        let status = existing
            .get("status")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .to_owned();
        let is_draft = laser_runtime::store::is_workflow_draft(existing);
        if status != "preview_ready" || !is_draft {
            return Ok(laser_runtime::store::ReplaceDraftOutcome::NotReplaceable {
                status,
                is_draft,
            });
        }
        let old_payload = guard.remove(old_id).expect("existing draft checked above");
        let mut new_payload = new_record.payload.clone();
        if let Some(st) = new_record.status.as_deref()
            && let Some(obj) = new_payload.as_object_mut()
        {
            obj.insert("status".into(), serde_json::Value::String(st.to_owned()));
        }
        guard.insert(new_record.id.clone(), new_payload);
        Ok(laser_runtime::store::ReplaceDraftOutcome::Replaced(
            laser_runtime::StoredRecord {
                kind: laser_runtime::RecordKind::Workflow,
                id: old_id.to_owned(),
                status: Some(status),
                payload: old_payload,
            },
        ))
    }

    fn delete_draft_if_eligible(
        &self,
        draft_id: &str,
        max_updated_at: Option<f64>,
    ) -> Result<Option<laser_runtime::StoredRecord>, laser_runtime::SchemaError> {
        let mut guard = self
            .workflows
            .lock()
            .map_err(|_| laser_runtime::SchemaError::Busy)?;
        let ts = |v: &serde_json::Value| {
            v.get("updated_at")
                .and_then(serde_json::Value::as_f64)
                .or_else(|| v.get("created_at").and_then(serde_json::Value::as_f64))
                .unwrap_or(0.0)
        };
        let eligible = guard.get(draft_id).is_some_and(|payload| {
            let status = payload
                .get("status")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            laser_runtime::store::is_prunable_unsent_draft(status, payload)
                && max_updated_at.is_none_or(|cutoff| ts(payload) < cutoff)
        });
        if !eligible {
            return Ok(None);
        }
        let old_payload = guard
            .remove(draft_id)
            .expect("eligible draft checked above");
        let old_status = old_payload
            .get("status")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        Ok(Some(laser_runtime::StoredRecord {
            kind: laser_runtime::RecordKind::Workflow,
            id: draft_id.to_owned(),
            status: old_status,
            payload: old_payload,
        }))
    }

    fn list_prunable_draft_ids(
        &self,
        cutoff_unix: f64,
        max_keep: usize,
        exclude_ids: &[String],
    ) -> Result<Vec<String>, laser_runtime::SchemaError> {
        let guard = self
            .workflows
            .lock()
            .map_err(|_| laser_runtime::SchemaError::Busy)?;
        let ts = |v: &serde_json::Value| {
            v.get("updated_at")
                .and_then(serde_json::Value::as_f64)
                .or_else(|| v.get("created_at").and_then(serde_json::Value::as_f64))
                .unwrap_or(0.0)
        };
        let mut drafts: Vec<(f64, String)> = guard
            .iter()
            .filter(|(id, payload)| {
                let status = payload
                    .get("status")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("");
                !exclude_ids.iter().any(|ex| ex == *id)
                    && laser_runtime::store::is_prunable_unsent_draft(status, payload)
            })
            .map(|(id, payload)| (ts(payload), id.clone()))
            .collect();
        drafts.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let mut out = Vec::new();
        let mut kept_fresh = 0usize;
        for (ts_val, id) in drafts {
            if ts_val < cutoff_unix {
                out.push(id);
            } else if kept_fresh < max_keep {
                kept_fresh += 1;
            } else {
                out.push(id);
            }
        }
        Ok(out)
    }

    fn has_expired_drafts(&self, cutoff_unix: f64) -> Result<bool, laser_runtime::SchemaError> {
        let guard = self
            .workflows
            .lock()
            .map_err(|_| laser_runtime::SchemaError::Busy)?;
        let ts = |v: &serde_json::Value| {
            v.get("updated_at")
                .and_then(serde_json::Value::as_f64)
                .or_else(|| v.get("created_at").and_then(serde_json::Value::as_f64))
                .unwrap_or(0.0)
        };
        Ok(guard.values().any(|payload| {
            let status = payload
                .get("status")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            laser_runtime::store::is_prunable_unsent_draft(status, payload)
                && ts(payload) < cutoff_unix
        }))
    }

    fn count_prunable_drafts(&self) -> Result<usize, laser_runtime::SchemaError> {
        let guard = self
            .workflows
            .lock()
            .map_err(|_| laser_runtime::SchemaError::Busy)?;
        Ok(guard
            .values()
            .filter(|payload| {
                let status = payload
                    .get("status")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("");
                laser_runtime::store::is_prunable_unsent_draft(status, payload)
            })
            .count())
    }

    fn claim_draft_prune_window(&self, _now_unix: u64, _interval_secs: u64) -> bool {
        true
    }

    fn find_referenced_artifact_names(
        &self,
        candidates: &[String],
    ) -> Result<std::collections::HashSet<String>, laser_runtime::SchemaError> {
        if candidates.is_empty() {
            return Ok(std::collections::HashSet::new());
        }
        let candidate_set: std::collections::HashSet<&str> =
            candidates.iter().map(String::as_str).collect();
        let mut found = std::collections::HashSet::new();
        {
            let guard = self
                .workflows
                .lock()
                .map_err(|_| laser_runtime::SchemaError::Busy)?;
            for payload in guard.values() {
                laser_runtime::store::collect_matching_artifact_refs(
                    payload,
                    &candidate_set,
                    &mut found,
                );
                if found.len() == candidate_set.len() {
                    return Ok(found);
                }
            }
        }
        {
            let guard = self
                .calibrations
                .lock()
                .map_err(|_| laser_runtime::SchemaError::Busy)?;
            for payload in guard.values() {
                laser_runtime::store::collect_matching_artifact_refs(
                    payload,
                    &candidate_set,
                    &mut found,
                );
                if found.len() == candidate_set.len() {
                    return Ok(found);
                }
            }
        }
        Ok(found)
    }
}
