mod connection;
mod diagnose;
mod discovery;
mod dry_run;
mod preflight;
mod probe;
mod protocol;
mod transport;
mod upload;

pub use connection::{
    CancellationToken, DeviceConnection, DeviceState, JobProgress, JobWorker,
    POST_RESET_BANNER_WAIT_BUDGET, POST_RESET_MIN_HOLD, PostResetBannerOutcome,
    await_transport_post_reset_banner, rescale_gcode_line_s,
};
pub use diagnose::diagnose_device_message;
pub use discovery::{
    ControllerIdentity, DeviceIdentity, DiscoveredController, discover_controllers,
    discover_controllers_with, identify_controller, identify_grbl, local_lan_ipv4,
    parse_device_identity_line, scan_hosts_port, scan_hosts_port_with, scan_subnet_port,
    scan_subnet_port_with, subnet_hosts,
};
pub use dry_run::{
    DRY_RUN_DEFAULT_MAX_FEED_MM_MIN, DRY_RUN_FEED_OVERRIDE_DIVISOR, DRY_RUN_MAX_FEED_MM_MIN,
    DRY_RUN_MIN_FEED_MM_MIN, DRY_RUN_TTL_SECS, DryRunBlockHandler, DryRunBlockedCommand,
    DryRunBlockedKind, DryRunPolicy, DryRunSavePoint, DryRunSnapshot, DryRunState, DryRunTransport,
    DryRunWritePermit, check_gcode_lines_for_dry_run, detect_dry_run_blocked_line,
    detect_dry_run_blocked_line_for_transport, rewrite_gcode_line_for_dry_run,
    rewrite_gcode_lines_for_dry_run, validate_dry_run_max_feed,
};
pub use laser_contracts::{AirAssistCapability, AirAssistCommand};
pub use preflight::{SendPreflight, authorize_send};
pub use probe::{
    CONTROLLER_CONNECTION_LIMIT_CODE, CONTROLLER_CONNECTION_LIMIT_SUMMARY, DEFAULT_WORK_AREA_MM,
    EffectiveAxisTravel, MachineCapabilities, ProbeReport, RealtimePollOutcome,
    SessionProbeOutcome, TravelSource, available_serial_ports, build_machine_capabilities,
    complete_deferred_handshake, probe_device, probe_opened_device, probe_opened_session_device,
    query_realtime_status_once,
};
pub use protocol::{
    AxisHoming, MAX_GCODE_LINE_BYTES, MachineActivity, MachineFeatures, MachineLimits,
    PreparedGcode, SdProgress, StatusReport, block_delete_or_percent_reason,
    extract_device_explanation, is_reset_banner, laser_off_on_alarm_warning, parse_fluidnc_yaml,
    parse_grbl_laser_mode, parse_grbl_settings_limits, parse_grbl_spindle_max, parse_status_report,
    prepare_gcode_lines, strip_gcode_comments, validate_gcode_line,
};
pub use transport::{
    ConnectionSpec, DEFAULT_TCP_CONNECT_TIMEOUT, DeviceTransport, FLUIDNC_CHANNEL_RX_WINDOW,
    FLUIDNC_LINE_QUEUE_LIMIT, FakeGrbl, FakeWireEvent, GRBL_CLASSIC_RX_WINDOW, LineReader,
    MAX_RX_WINDOW, RealtimeCommand, SerialGrbl, TcpGrbl, canonicalize_target_key,
    normalize_serial_port, open_transport, targets_match_canonical,
};
pub use upload::upload_gcode_to_fluidnc_sd;
