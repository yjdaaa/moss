use crate::{ActiveJobs, LaunchReservations, SendLauncher, failure, http_json};

mod action_resume;
mod action_send;
mod actions;
mod cleanup;
mod draft;
mod memory_store;
mod preflight;
mod recent;
mod store;

pub(crate) use cleanup::{preview_workflow_id_conflict, validate_replaceable_draft};
pub(crate) use draft::{
    DraftOptions, PendingMaterializationCommit, PreviewCommitContext, commit_preview_record,
    ensure_workflow_display_name, parse_draft_options, parse_draw_name,
};
pub(crate) use preflight::{
    apply_sending_state, build_send_preflight, workflow_send_blocked_reason,
};
pub(crate) use recent::{
    DRY_RUN_REQUIRED_BLOCKED_CODE, DRY_RUN_REQUIRED_BLOCKED_MSG, DRY_RUN_RESUME_BLOCKED_CODE,
    DRY_RUN_RESUME_BLOCKED_MSG, apply_dry_run_resume_visibility,
    apply_dry_run_resume_visibility_to_send_result,
};
pub use store::record_transition_guard;
pub(crate) use store::{finalize_workflow_record, record_transition_guard_for};

pub(crate) type MachineBindingVerifier<'a> = &'a dyn Fn(
    &serde_json::Value,
    &laser_device::ConnectionSpec,
) -> Result<(), (u16, serde_json::Value)>;

pub(crate) struct WorkflowStoreRequestContext<'a> {
    pub(crate) send_roots: &'a [std::path::PathBuf],
    pub(crate) generated_root: Option<&'a std::path::Path>,
    pub(crate) upload_root: Option<&'a std::path::Path>,
    pub(crate) jobs: &'a ActiveJobs,
    pub(crate) reservations: &'a LaunchReservations,
    pub(crate) materializer: &'a crate::gcode_materializer::GcodeMaterializer,
    pub(crate) twin_bundle_cache: &'a crate::twin_bundle_cache::TwinBundleCache,
    pub(crate) requested_spec: &'a Result<laser_device::ConnectionSpec, (u16, serde_json::Value)>,
    pub(crate) launch: SendLauncher<'a>,
    pub(crate) verify_machine_binding: MachineBindingVerifier<'a>,
    pub(crate) draft_opts: &'a DraftOptions,
    pub(crate) pending_commit: Option<PendingMaterializationCommit<'a>>,
    pub(crate) dry_run_active: bool,
    pub(crate) launch_view: Option<serde_json::Value>,
}

pub(crate) fn handle_workflow_store_request(
    store: &dyn laser_runtime::RuntimeStore,
    route: &str,
    object: &serde_json::Map<String, serde_json::Value>,
    ctx: WorkflowStoreRequestContext<'_>,
) -> Vec<u8> {
    let action = if route == "/api/text-task/generate" {
        "preview"
    } else if route == "/api/text-task/send" {
        "confirm_send"
    } else {
        object
            .get("action")
            .and_then(|value| value.as_str())
            .unwrap_or("status")
    };
    let requested_id = object
        .get("workflow_id")
        .and_then(|value| value.as_str())
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned);
    if action == "recent" || (action == "status" && requested_id.is_none()) {
        return actions::handle_recent_or_list_status(store, action, object, ctx);
    }
    match action {
        "preview" | "plan" | "create" => {
            actions::handle_preview_action(store, route, object, requested_id, ctx)
        }
        "status" => actions::handle_status_action(store, requested_id, ctx),
        "cancel" => actions::handle_cancel_action(store, requested_id, ctx),
        "resume" => action_resume::handle_resume_action(store, object, requested_id, ctx),
        "confirm_send" | "send" => {
            action_send::handle_confirm_send_action(store, object, requested_id, ctx)
        }
        _ => http_json(400, failure("未知 workflow action", None)),
    }
}
