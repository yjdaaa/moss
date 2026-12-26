fn main() {
    println!("cargo:rerun-if-changed=icons/icon.ico");
    println!("cargo:rerun-if-changed=icons/icon.png");
    println!("cargo:rerun-if-changed=tauri.conf.json");

    // 前端通过 invoke 调用的命令都必须登记在此，并在 capabilities/default.json 授权（见 lib.rs 测试）。
    let app_manifest = tauri_build::AppManifest::new().commands(&[
        "get_backend_origin",
        "get_desktop_session",
        "save_export_file",
        "get_export_settings",
        "pick_export_dir",
        "reset_export_dir",
        "set_export_ask_each_time",
        "open_export_dir",
        "reveal_exported_file",
        "pick_process_trace_dir",
        "reset_process_trace_dir",
        "open_process_trace_dir",
        "report_frontend_error",
        "open_app_log_dir",
        "minimize_to_tray",
        "exit_application",
        // 应用内更新（2026-11-07）：命令内只认受信任主窗口
        "app_update_status",
        "app_update_install",
        // 系统通知（融合技术书 r89，2026-12-05）：只显示、不执行；命令内只认受信任主窗口
        "desktop_notify",
        // 语音中心（技术书 §9.4.6，仅桌面端可用；移动端命令直接返回错误）
        "voice_status",
        "voice_save_settings",
        "voice_mode_changes",
        "voice_set_mode",
        "voice_strict_set",
        // 内置语音服务（内置语音技术书 NV1）
        "voice_builtin_status",
        "voice_builtin_start",
        "voice_builtin_stop",
        // n68 导出语音诊断包（与状态读取同权限，命令内固定主窗口）
        "voice_diagnostics_export",
        "voice_colab_export_notebook",
        "voice_device_set_status",
        "voice_device_rename",
        "voice_device_remove",
        "voice_device_request",
        "voice_music_pick_directory",
        "voice_music_status",
        "voice_music_save",
        "voice_home_status",
        "voice_home_save",
        "voice_home_backup_export",
        "voice_home_backup_audit",
        "voice_home_backup_restore",
        "voice_home_token_save",
        "voice_home_voice_consent",
        "voice_home_approvals",
        "voice_home_approval_cancel",
        "voice_home_control_consent",
        "voice_home_approval_approve",
        "voice_home_discover",
        "voice_agent_status",
        "voice_agent_save",
        "voice_agent_stop",
        "voice_vision_status",
        "voice_vision_save",
        "voice_vision_test",
        "voice_camera_devices",
        "voice_camera_request_permission",
        "voice_camera_test",
        "voice_debug_camera_view_grant",
        "voice_plugins_status",
        "voice_plugins_save",
        // NV19 长期记忆、资料目录与恢复摘要（n67 起在经来源校验的本机主窗口操作）
        "voice_context_manage",
        "voice_context_pick_folder",
        "voice_speaker_manage",
        "voice_firmware_status",
        "voice_firmware_import",
        "voice_firmware_manage",
        "voice_wakeword_status",
        "voice_wakeword_import_base",
        "voice_wakeword_manage",
        "voice_usb_provision",
        // VB1/VB2 识别（ASR）录音语料采集与标注（仅受信任主窗口，voice-private-main.json）
        "voice_asr_corpus_manage",
        // 导出对话记录（2026-12-05）：后端弹“另存为”框并流式写文件，仅受信任主窗口（voice-private-main.json）
        "voice_chat_log_export",
        // VD2 整体测试真人录音语料管理（仅受信任主窗口，voice-private-main.json）
        "voice_bench_recordings_manage",
        // 内置语音服务的模型配置（NV5）
        "voice_builtin_models_test",
        "voice_managed_clone",
        "voice_builtin_models_list",
        // 内置语音服务的本地模型（NV6）
        "voice_local_save",
        "voice_local_model_download",
        "voice_local_model_cancel",
        "voice_local_model_delete",
        "voice_local_laya_setup",
        "voice_mcp_status",
        "voice_mcp_save",
        "voice_mcp_delete",
        "voice_mcp_reconnect",
    ]);
    let attributes = tauri_build::Attributes::new().app_manifest(app_manifest);

    tauri_build::try_build(attributes).expect("failed to build MOSS desktop application")
}
