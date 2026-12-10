use crate::Cid;
use crate::error::{ConmonError, ConmonResult};
use crate::locale_string::validate_log_tag;
use crate::logging::non_blocking::{DeliveryMode, parse_delivery_mode};
use crate::logging::plugin::{LogDriverKind, LogPluginCfg, normalize_log_driver_name};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::path::PathBuf;

use clap::{ArgAction, Parser};
use log::warn;

/// Accept any string for --log-path (including empty) so we can reject empty with "log-path must not be empty" in determine_log_plugin.
fn parse_log_path_any(s: &str) -> Result<PathBuf, String> {
    Ok(PathBuf::from(s))
}

/// Parse `--log-driver-opt KEY=VALUE`.
fn parse_log_driver_opt(s: &str) -> Result<(String, String), String> {
    let (key, value) = s
        .split_once('=')
        .ok_or_else(|| format!("invalid --log-driver-opt '{s}': expected KEY=VALUE"))?;
    let key = key.trim();
    if key.is_empty() {
        return Err(format!("invalid --log-driver-opt '{s}': empty key"));
    }
    Ok((key.to_string(), value.to_string()))
}

#[derive(Parser)]
#[command(
    name = "conmon",
    about = "OCI container runtime monitor",
    long_about = "An OCI container runtime monitor (conmon v3). Monitors containers and handles logging, attach, and lifecycle.",
    override_usage = "conmon [OPTIONS] -c <CID> --runtime <PATH>",
    disable_version_flag = true
)]
#[derive(Default, Debug)]
pub struct Opts {
    /// Conmon API version to use
    #[arg(long = "api-version", value_parser = clap::value_parser!(i32))]
    pub api_version: Option<i32>,

    /// Location of the OCI Bundle path
    #[arg(long = "bundle", short = 'b')]
    pub bundle: Option<PathBuf>,

    /// Identification of Container
    #[arg(long = "cid", short = 'c')]
    pub cid: Option<String>,

    /// PID file for the conmon process
    #[arg(long = "conmon-pidfile", short = 'P')]
    pub conmon_pidfile: Option<PathBuf>,

    /// PID file for the initial pid inside of container
    #[arg(long = "container-pidfile", short = 'p')]
    pub container_pidfile: Option<PathBuf>,

    /// Container UUID
    #[arg(long = "cuuid", short = 'u')]
    pub cuuid: Option<String>,

    /// Exec a command into a running container
    #[arg(long = "exec", short = 'e', action = ArgAction::SetTrue)]
    pub exec: bool,

    /// Attach to an exec session
    #[arg(long = "exec-attach", action = ArgAction::SetTrue)]
    pub attach: bool,

    /// Path to the process spec for execution
    #[arg(long = "exec-process-spec")]
    pub exec_process_spec: Option<PathBuf>,

    /// Path to the program to execute when the container terminates
    #[arg(long = "exit-command")]
    pub exit_command: Option<PathBuf>,

    /// Additional arg to pass to the exit command. Can be specified multiple times
    #[arg(long = "exit-command-arg", allow_hyphen_values = true)]
    pub exit_args: Vec<String>,

    /// Delay before invoking the exit command (in seconds)
    #[arg(long = "exit-delay", value_parser = clap::value_parser!(u64))]
    pub exit_delay: Option<u64>,

    /// Path to the directory where exit files are written
    #[arg(long = "exit-dir")]
    pub exit_dir: Option<PathBuf>,

    /// Leave stdin open when attached client disconnects
    #[arg(long = "leave-stdin-open", action = ArgAction::SetTrue)]
    pub leave_stdin_open: bool,

    /// Print debug logs based on log level
    #[arg(long = "log-level")]
    pub log_level: Option<String>,

    /// (DEPRECATED: use --log-driver) Log file path / legacy driver:path spec (multiple).
    /// Empty string is accepted here and rejected later with a clear error.
    #[arg(long = "log-path", short = 'l', value_parser = clap::builder::ValueParser::new(parse_log_path_any))]
    pub log_path: Vec<PathBuf>,

    /// Container log driver (can be specified multiple times). Prefer this over --log-path.
    #[arg(long = "log-driver")]
    pub log_driver: Vec<String>,

    /// Driver-specific option KEY=VALUE (can be specified multiple times).
    #[arg(long = "log-driver-opt", value_parser = parse_log_driver_opt)]
    pub log_driver_opts: Vec<(String, String)>,

    /// Inherited pipe read end carrying a log-driver secret.
    ///
    /// The argument is a descriptor number, not the secret.
    #[arg(
        long = "log-driver-secret-fd",
        value_name = "FD",
        value_parser = clap::value_parser!(i32).range(3..)
    )]
    pub log_driver_secret_fd: Option<i32>,

    /// Delivery mode for every configured log driver: `blocking` or `non-blocking`.
    ///
    /// `blocking` (the default) writes on the stdio thread. `non-blocking`
    /// queues chunks for one worker shared by all drivers.
    #[arg(long = "log-mode", value_name = "MODE", overrides_with = "log_mode")]
    pub log_mode: Option<String>,

    /// Queued payload limit for `--log-mode non-blocking` (default `1m`).
    #[arg(
        long = "log-max-buffer-size",
        value_name = "SIZE",
        overrides_with = "log_max_buffer_size"
    )]
    pub log_max_buffer_size: Option<String>,

    /// Maximum size of log file
    #[arg(long = "log-size-max", value_parser = clap::value_parser!(i64), allow_negative_numbers = true)]
    pub log_size_max: Option<i64>,

    /// Maximum size of all log files
    #[arg(long = "log-global-size-max", value_parser = clap::value_parser!(i64), allow_negative_numbers = true)]
    pub log_global_size_max: Option<i64>,

    /// Additional tag to use for logging
    #[arg(long = "log-tag")]
    pub log_tag: Option<String>,

    /// Additional label to include in logs. Can be specified multiple times
    #[arg(long = "log-label")]
    pub log_labels: Vec<String>,

    /// Do not set CONTAINER_PARTIAL_MESSAGE=true for partial lines (journald driver only)
    #[arg(long = "no-container-partial-message", action = ArgAction::SetTrue)]
    pub no_container_partial_message: bool,

    /// Container name
    #[arg(long = "name", short = 'n')]
    pub name: Option<String>,

    /// Do not create a new session keyring
    #[arg(long = "no-new-keyring", action = ArgAction::SetTrue)]
    pub no_new_keyring: bool,

    /// Do not use pivot_root
    #[arg(long = "no-pivot", action = ArgAction::SetTrue)]
    pub no_pivot: bool,

    /// Do not manually call sync on logs after container shutdown
    #[arg(long = "no-sync-log", action = ArgAction::SetTrue)]
    pub no_sync_log: bool,

    /// Persistent directory for a container
    #[arg(long = "persist-dir", short = '0')]
    pub persist_dir: Option<PathBuf>,

    /// (DEPRECATED) PID file
    #[arg(long = "pidfile", hide = true)]
    pub deprecated_pidfile: Option<PathBuf>,

    /// Replace listen pid if set for oci-runtime pid
    #[arg(long = "replace-listen-pid", action = ArgAction::SetTrue)]
    pub replace_listen_pid: bool,

    /// Restore a container from a checkpoint
    #[arg(long = "restore")]
    pub restore: Option<PathBuf>,

    /// Additional arg to pass to the restore command. (DEPRECATED)
    #[arg(long = "restore-arg", hide = true, allow_hyphen_values = true)]
    pub restore_args: Vec<String>,

    /// Path to store runtime data for the container
    #[arg(long = "runtime", short = 'r')]
    pub runtime: Option<PathBuf>,

    /// Additional arg to pass to the runtime. Can be specified multiple times
    #[arg(long = "runtime-arg", allow_hyphen_values = true)]
    pub runtime_args: Vec<String>,

    /// Additional opts to pass to the restore or exec command. Can be specified multiple times
    #[arg(long = "runtime-opt", allow_hyphen_values = true)]
    pub runtime_opts: Vec<String>,

    /// Path to the host's sd-notify socket to relay messages to
    #[arg(long = "sdnotify-socket")]
    pub sdnotify_socket: Option<PathBuf>,

    /// Location of container attach sockets
    #[arg(long = "socket-dir-path")]
    pub socket_dir_path: Option<PathBuf>,

    /// Open up a pipe to pass stdin to the container
    #[arg(long = "stdin", short = 'i', action = ArgAction::SetTrue)]
    pub stdin: bool,

    /// Keep the main conmon process as its child by only forking once
    #[arg(long = "sync", action = ArgAction::SetTrue)]
    pub sync_flag: bool,

    /// Log to syslog (use with cgroupfs cgroup manager)
    #[arg(long = "syslog", action = ArgAction::SetTrue)]
    pub syslog: bool,

    /// Enable systemd cgroup manager, rather than cgroupfs
    #[arg(long = "systemd-cgroup", short = 's', action = ArgAction::SetTrue)]
    pub systemd_cgroup: bool,

    /// Allocate a pseudo-TTY. The default is false
    #[arg(long = "terminal", short = 't', action = ArgAction::SetTrue)]
    pub terminal: bool,

    /// Kill container after specified timeout in seconds
    #[arg(long = "timeout", short = 'T', value_parser = clap::value_parser!(u64))]
    pub timeout: Option<u64>,

    /// Print the version and exit (matches C behavior; not clap's -V)
    #[arg(long = "version", action = ArgAction::SetTrue)]
    pub version_flag: bool,

    /// Don't truncate path to the attach socket (ignore --socket-dir-path)
    #[arg(long = "full-attach", action = ArgAction::SetTrue)]
    pub full_attach: bool,

    /// Enable log rotation instead of truncation when log-size-max is reached
    #[arg(long = "log-rotate", action = ArgAction::SetTrue, default_value_t = false)]
    pub log_rotate: bool,

    /// Number of backup log files to keep (default: 1)
    #[arg(long = "log-max-files", value_parser = clap::value_parser!(i64), allow_negative_numbers = true, default_value_t = 1)]
    pub log_max_files: i64,

    /// Allowed log directory (can be specified multiple times)
    #[arg(long = "log-allowlist-dir")]
    pub log_allowlist_dir: Vec<PathBuf>,
}

#[derive(Debug)]
pub enum Cmd {
    Version,
    Create(CreateCfg),
    Exec(ExecCfg),
    Restore(RestoreCfg),
}

#[derive(Debug, Clone)]
pub struct CommonCfg {
    pub api_version: i32,
    pub cid: Cid,
    pub cuuid: Option<String>,
    pub runtime: PathBuf,
    pub runtime_args: Vec<String>,
    pub runtime_opts: Vec<String>,
    pub no_pivot: bool,
    pub no_new_keyring: bool,
    pub conmon_pidfile: Option<PathBuf>,
    pub container_pidfile: PathBuf,
    pub bundle: PathBuf,
    pub full_attach: bool,
    pub socket_dir_path: PathBuf,
    pub stdin: bool,
    pub leave_stdin_open: bool,
    pub terminal: bool,
    /// Container kill timeout in seconds. `None` means no timeout.
    pub timeout: Option<u64>,
    pub replace_listen_pid: bool,
    pub persist_dir: Option<PathBuf>,
    pub exit_dir: Option<PathBuf>,
    pub name: Option<String>,
    pub no_sync_log: bool,
    pub logging_passthrough: bool,
    pub sync_flag: bool,
    pub sdnotify_socket: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct CreateCfg {
    pub common: CommonCfg,
    pub systemd_cgroup: bool,
}

#[derive(Debug, Clone)]
pub struct ExecCfg {
    pub common: CommonCfg,
    pub exec_process_spec: PathBuf,
    pub attach: bool,
}

#[derive(Debug, Clone)]
pub struct RestoreCfg {
    pub common: CommonCfg,
    pub restore_path: PathBuf,
    pub systemd_cgroup: bool,
}

/// Baseline [`CommonCfg`] for unit tests. Callers must pass an explicit `cid`.
#[cfg(test)]
pub fn test_common_cfg(cid: &str) -> CommonCfg {
    CommonCfg {
        api_version: 0,
        cid: Cid::parse(cid).expect("test cid must be valid"),
        cuuid: None,
        runtime: PathBuf::new(),
        runtime_args: Vec::new(),
        runtime_opts: Vec::new(),
        no_pivot: false,
        no_new_keyring: false,
        conmon_pidfile: None,
        container_pidfile: PathBuf::new(),
        bundle: PathBuf::new(),
        full_attach: false,
        socket_dir_path: PathBuf::new(),
        stdin: false,
        leave_stdin_open: false,
        terminal: false,
        timeout: None,
        replace_listen_pid: false,
        persist_dir: None,
        exit_dir: None,
        name: None,
        no_sync_log: false,
        logging_passthrough: false,
        sync_flag: false,
        sdnotify_socket: None,
    }
}

/// Try to detect "executable" bit.
fn is_executable(p: &Path) -> bool {
    if let Ok(md) = fs::metadata(p) {
        let mode = md.permissions().mode();
        return (mode & 0o111) != 0;
    }
    false
}

/// Convert a CLI log-size value to an internal limit.
///
/// Negatives (including `-1`, the historical CRI-O / conmon-v2 default) and
/// `0` mean unlimited (`None`). Positive values use a checked conversion to
/// `usize`.
fn log_size_limit(name: &str, value: Option<i64>) -> ConmonResult<Option<usize>> {
    match value {
        None | Some(0) => Ok(None),
        Some(v) if v < 0 => Ok(None),
        Some(v) => usize::try_from(v)
            .map(Some)
            .map_err(|_| ConmonError::new(format!("{name} out of range"), 1)),
    }
}

pub fn determine_cmd(mut opts: Opts, logging_passthrough: bool) -> ConmonResult<Cmd> {
    let api_version = opts.api_version.unwrap_or(0);

    if opts.version_flag {
        return Ok(Cmd::Version);
    }

    // basic presence validation
    let cid = opts
        .cid
        .take()
        .ok_or_else(|| ConmonError::new("Container ID not provided. Use --cid", 1))?;
    let cid = Cid::try_from(cid)?;
    let runtime = opts
        .runtime
        .take()
        .ok_or_else(|| ConmonError::new("Runtime path not provided. Use --runtime", 1))?;

    // mutual exclusions and dependencies
    if opts.restore.is_some() && opts.exec {
        return Err(ConmonError::new(
            "Cannot use 'exec' and 'restore' at the same time",
            1,
        ));
    }
    if !opts.exec && opts.attach {
        return Err(ConmonError::new(
            "Attach can only be specified with exec",
            1,
        ));
    }
    if api_version < 1 && opts.attach {
        return Err(ConmonError::new(
            "Attach can only be specified for a non-legacy exec session",
            1,
        ));
    }

    // cuuid rule: required unless legacy exec API (<1) with --exec
    if opts.cuuid.is_none() && (!opts.exec || api_version >= 1) {
        return Err(ConmonError::new(
            "Container UUID not provided. Use --cuuid",
            1,
        ));
    }

    // runtime must be executable
    if !is_executable(&runtime) {
        return Err(ConmonError::new(
            format!("Runtime path {} is not valid", runtime.display()),
            1,
        ));
    }

    // `--timeout 0` disables the timeout (matches conmon-v2). Negatives are rejected by clap (u64).
    let timeout = opts.timeout.filter(|&secs| secs > 0);

    let cwd = std::env::current_dir()
        .map_err(|e| ConmonError::new(format!("Failed to get working directory: {e}"), 1))?;

    // container-pidfile defaults to "$cwd/pidfile-$cid" if none provided
    let container_pidfile = opts
        .container_pidfile
        .take()
        .unwrap_or_else(|| cwd.join(format!("pidfile-{}", cid)));

    // bundle defaults to "$cwd" if none provided
    let bundle = opts.bundle.take().unwrap_or_else(|| cwd.clone());

    let socket_dir_path = opts
        .socket_dir_path
        .take()
        .unwrap_or_else(|| PathBuf::from("/var/run/crio"));

    let common = CommonCfg {
        api_version,
        cid,
        cuuid: opts.cuuid.take(),
        runtime,
        runtime_args: opts.runtime_args,
        runtime_opts: opts.runtime_opts,
        no_pivot: opts.no_pivot,
        no_new_keyring: opts.no_new_keyring,
        conmon_pidfile: opts.conmon_pidfile,
        container_pidfile,
        bundle,
        full_attach: opts.full_attach,
        socket_dir_path,
        stdin: opts.stdin,
        leave_stdin_open: opts.leave_stdin_open,
        terminal: opts.terminal,
        timeout,
        replace_listen_pid: opts.replace_listen_pid,
        persist_dir: opts.persist_dir,
        exit_dir: opts.exit_dir,
        name: opts.name,
        no_sync_log: opts.no_sync_log,
        logging_passthrough,
        sync_flag: opts.sync_flag,
        sdnotify_socket: opts.sdnotify_socket,
    };

    // decide which subcommand this flag combination means
    if let Some(restore_path) = opts.restore.take() {
        Ok(Cmd::Restore(RestoreCfg {
            common,
            restore_path,
            systemd_cgroup: opts.systemd_cgroup,
        }))
    } else if opts.exec {
        let exec_process_spec = opts.exec_process_spec.take().ok_or_else(|| {
            ConmonError::new(
                "Exec process spec path not provided. Use --exec-process-spec",
                1,
            )
        })?;
        Ok(Cmd::Exec(ExecCfg {
            common,
            exec_process_spec,
            attach: opts.attach,
        }))
    } else {
        Ok(Cmd::Create(CreateCfg {
            common,
            systemd_cgroup: opts.systemd_cgroup,
        }))
    }
}

/// Reject a `--log-tag` that cannot be converted under the process locale.
///
/// Matches conmon-v2: GLib option parsing converts every `G_OPTION_ARG_STRING`
/// (including `--log-tag`) before log-driver selection, and fails immediately
/// with this error and `exit(1)` before any exit-command / sync-pipe setup.
pub fn validate_log_tag_locale(opts: &Opts) -> ConmonResult<()> {
    if let Some(ref tag) = opts.log_tag {
        validate_log_tag(tag)?;
    }
    Ok(())
}

/// `--log-mode` and `--log-max-buffer-size` apply once, to every driver.
///
/// The values themselves are parsed by [`parse_delivery_mode`].
pub fn log_delivery_mode(opts: &Opts) -> ConmonResult<DeliveryMode> {
    parse_delivery_mode(
        opts.log_mode.as_deref(),
        opts.log_max_buffer_size.as_deref(),
    )
}

/// Select log plugins from either `--log-driver` or legacy `--log-path`.
///
/// When `--log-driver` is set, [`determine_log_driver`] is used and `--log-path`
/// must not appear. Otherwise the deprecated [`determine_log_plugin`] path is used.
pub fn resolve_log_plugins(opts: &Opts) -> ConmonResult<Vec<(String, LogPluginCfg)>> {
    let entries = if !opts.log_driver.is_empty() {
        if !opts.log_path.is_empty() {
            return Err(ConmonError::new(
                "cannot combine --log-driver with deprecated --log-path",
                1,
            ));
        }
        determine_log_driver(opts)?
    } else {
        determine_log_plugin(opts)?
    };

    reject_delivery_opts_on_drivers(&opts.log_driver_opts)?;

    if opts.no_container_partial_message && !entries.iter().any(|(name, _)| name == "journald") {
        let msg = "--no-container-partial-message has no effect without journald log driver";
        warn!("{msg}");
        eprintln!("{msg}");
    }

    Ok(entries)
}

impl LogPluginCfg {
    /// Build the shared logging fields from global CLI options.
    fn new(opts: &Opts) -> ConmonResult<Self> {
        let raw_max_files = opts.log_max_files;
        if raw_max_files < 0 {
            return Err(ConmonError::new("log-max-files must be non-negative", 1));
        }
        if opts.log_rotate && raw_max_files == 0 {
            return Err(ConmonError::new(
                "log-max-files must be at least 1 when log-rotate is enabled",
                1,
            ));
        }
        if raw_max_files > i32::MAX as i64 {
            return Err(ConmonError::new("log-max-files out of range", 1));
        }
        let max_files = raw_max_files as i32;

        let max_size = log_size_limit("log-size-max", opts.log_size_max)?;
        let global_max_size = log_size_limit("log-global-size-max", opts.log_global_size_max)?;

        Ok(Self {
            path: PathBuf::new(),
            cid: opts.cid.clone(),
            cuuid: opts.cuuid.clone(),
            log_tag: opts.log_tag.clone(),
            log_labels: opts.log_labels.clone(),
            no_container_partial_message: opts.no_container_partial_message,
            name: opts.name.clone(),
            no_sync: opts.no_sync_log,
            max_size,
            global_max_size,
            max_files,
            allowlist_dirs: if opts.log_allowlist_dir.is_empty() {
                None
            } else {
                Some(opts.log_allowlist_dir.clone())
            },
            rotate: opts.log_rotate,
            log_driver_opts: opts.log_driver_opts.clone(),
        })
    }
}

/// `mode` and `max-buffer-size` are process-wide flags, not driver options.
fn reject_delivery_opts_on_drivers(log_driver_opts: &[(String, String)]) -> ConmonResult<()> {
    for (key, _) in log_driver_opts {
        let flag = match key.as_str() {
            "mode" => "--log-mode",
            "max-buffer-size" => "--log-max-buffer-size",
            _ => continue,
        };
        return Err(ConmonError::new(
            format!("--log-driver-opt {key}= is not a driver option; use {flag}"),
            1,
        ));
    }
    Ok(())
}

/// Cross-driver validation shared by `--log-path` and `--log-driver` parsers.
fn validate_log_plugin_entries(entries: &[(String, LogPluginCfg)]) -> ConmonResult<()> {
    for (name, cfg) in entries {
        if name == "k8s_file" && cfg.path.as_os_str().is_empty() {
            return Err(ConmonError::new("k8s-file requires a filename", 1));
        }
    }

    let passthrough_count = entries
        .iter()
        .filter(|(name, _)| name == "passthrough")
        .count();
    if passthrough_count > 0 && entries.len() > 1 {
        return Err(ConmonError::new(
            "passthrough log driver cannot be combined with other log drivers",
            1,
        ));
    }

    Ok(())
}

/// Parse `--log-driver` / `--log-driver-opt` into driver entries.
///
/// Names are parsed by [`LogDriverKind::parse`]. File drivers take their path
/// from `--log-driver-opt path=...`.
pub fn determine_log_driver(opts: &Opts) -> ConmonResult<Vec<(String, LogPluginCfg)>> {
    if opts.log_driver.is_empty() {
        return Err(ConmonError::new(
            "Log driver not provided. Use --log-driver",
            1,
        ));
    }

    let base_cfg = LogPluginCfg::new(opts)?;
    let path_opt = opts
        .log_driver_opts
        .iter()
        .find(|(k, _)| k == "path")
        .map(|(_, v)| PathBuf::from(v));

    let mut entries: Vec<(String, LogPluginCfg)> = Vec::with_capacity(opts.log_driver.len());
    for raw in &opts.log_driver {
        let name = normalize_log_driver_name(raw);
        if name.is_empty() {
            return Err(ConmonError::new("log-driver must not be empty", 1));
        }
        let kind = LogDriverKind::parse(&name)?;

        let mut cfg = base_cfg.clone();
        if kind == LogDriverKind::File {
            if let Some(ref path) = path_opt {
                cfg.path = path.clone();
            }
        }
        entries.push((name, cfg));
    }

    validate_log_plugin_entries(&entries)?;
    Ok(entries)
}

/// Legacy `--log-path` parser (deprecated). Prefer [`determine_log_driver`].
pub fn determine_log_plugin(opts: &Opts) -> ConmonResult<Vec<(String, LogPluginCfg)>> {
    if opts.log_path.is_empty() {
        return Err(ConmonError::new(
            "Log driver not provided. Use --log-driver (or deprecated --log-path)",
            1,
        ));
    }

    let base_cfg = LogPluginCfg::new(opts)?;
    let mut entries: Vec<(String, LogPluginCfg)> = Vec::with_capacity(opts.log_path.len());

    for p in &opts.log_path {
        let s = p.to_string_lossy();
        if s.is_empty() || s == ":" {
            return Err(ConmonError::new("log-path must not be empty", 1));
        }
        if s == "k8s-file" {
            return Err(ConmonError::new("k8s-file requires a filename", 1));
        }

        let mut plugin: String = "file".into();
        let mut path = PathBuf::new();

        if let Some((plug, path_str)) = s.split_once(':') {
            let path_str = path_str.trim();
            if !path_str.is_empty() {
                path = path_str.into();
            }
            let plug = normalize_log_driver_name(plug);
            if !plug.is_empty() {
                plugin = plug;
            }
        } else if matches!(
            s.as_ref(),
            "journald" | "passthrough" | "none" | "null" | "off"
        ) {
            // Bare driver names (no ':') must not be treated as file paths.
            // Matches conmon-v2: `--log-path none` disables logging.
            plugin = s.to_string();
        } else if !s.is_empty() {
            path = s.to_string().into();
        }

        // `null` and `off` are legacy spellings of `none` on `--log-path` only.
        if plugin == "null" || plugin == "off" {
            plugin = "none".to_string();
        }

        let mut cfg = base_cfg.clone();
        cfg.path = path;
        entries.push((plugin, cfg));
    }

    validate_log_plugin_entries(&entries)?;
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::NamedTempFile;

    /// Create a temp file with the given mode.
    fn make_temp_file_with_mode(mode: u32) -> NamedTempFile {
        let f = NamedTempFile::new().expect("tmp file");
        let p = f.path().to_path_buf();
        let mut perms = std::fs::metadata(&p).unwrap().permissions();
        perms.set_mode(mode);
        std::fs::set_permissions(&p, perms).unwrap();
        f
    }

    #[test]
    fn version_flag_returns_version_cmd() -> ConmonResult<()> {
        let o = Opts {
            version_flag: true,
            ..Default::default()
        };
        // Even if other required fields are missing, version should short-circuit
        let cmd = determine_cmd(o, false).expect("ok");
        match cmd {
            Cmd::Version => {}
            _ => panic!("expected Version"),
        }
        Ok(())
    }

    #[test]
    fn log_tag_locale_rejected_under_c_for_any_driver() {
        use crate::locale_string::{LOCALE_CONVERSION_ERROR, LocaleEnvGuard};

        let _env = LocaleEnvGuard::set(Some("C"));

        for log_path in [
            PathBuf::from("journald"),
            PathBuf::from("/tmp/log"),
            PathBuf::from("k8s-file:/tmp/log"),
        ] {
            let opts = Opts {
                log_path: vec![log_path],
                log_tag: Some("äöüß".into()),
                ..Default::default()
            };
            let err = validate_log_tag_locale(&opts).expect_err("must reject non-ASCII under C");
            assert_eq!(err.code, 1);
            assert_eq!(err.msg, LOCALE_CONVERSION_ERROR);
        }
    }

    #[test]
    fn log_tag_locale_accepts_ascii_under_c() {
        use crate::locale_string::LocaleEnvGuard;

        let _env = LocaleEnvGuard::set(Some("C"));
        let opts = Opts {
            log_path: vec![PathBuf::from("/tmp/log")],
            log_tag: Some("ascii".into()),
            ..Default::default()
        };
        validate_log_tag_locale(&opts).expect("ASCII under C must succeed");
    }

    #[test]
    fn log_tag_locale_accepts_non_ascii_under_utf8() {
        use crate::locale_string::LocaleEnvGuard;

        let _env = LocaleEnvGuard::set_utf8();
        let opts = Opts {
            log_path: vec![PathBuf::from("/tmp/log")],
            log_tag: Some("äöüß".into()),
            ..Default::default()
        };
        validate_log_tag_locale(&opts).expect("UTF-8 locale must accept non-ASCII");
    }

    #[test]
    fn missing_cid_errors() -> ConmonResult<()> {
        let o = Opts {
            ..Default::default()
        };
        let err = determine_cmd(o, false).unwrap_err();
        assert!(err.to_string().contains("Container ID not provided"));
        Ok(())
    }

    #[test]
    fn missing_runtime_errors() -> ConmonResult<()> {
        let o = Opts {
            cid: Some("abc".into()),
            ..Default::default()
        };
        let err = determine_cmd(o, false).unwrap_err();
        assert!(err.to_string().contains("Runtime path not provided"));
        Ok(())
    }

    #[test]
    fn attach_without_exec_errors() -> ConmonResult<()> {
        let runtime = make_temp_file_with_mode(0o700);
        let o = Opts {
            attach: true,
            cid: Some("abc".into()),
            runtime: Some(runtime.path().to_path_buf()),
            ..Default::default()
        };
        let err = determine_cmd(o, false).unwrap_err();
        assert!(
            err.to_string()
                .contains("Attach can only be specified with exec")
        );
        Ok(())
    }

    #[test]
    fn attach_legacy_api_errors_even_with_exec() -> ConmonResult<()> {
        let runtime = make_temp_file_with_mode(0o700);
        let o = Opts {
            api_version: Some(0),
            exec: true,
            attach: true,
            cid: Some("abc".into()),
            runtime: Some(runtime.path().to_path_buf()),
            ..Default::default()
        };
        let err = determine_cmd(o, false).unwrap_err();
        assert!(err.to_string().contains("non-legacy exec session"));
        Ok(())
    }

    #[test]
    fn missing_cuuid_for_run_errors() -> ConmonResult<()> {
        let runtime = make_temp_file_with_mode(0o700);
        let o = Opts {
            cid: Some("abc".into()),
            runtime: Some(runtime.path().to_path_buf()),
            ..Default::default()
        };
        // run path (no exec/restore) requires cuuid
        let err = determine_cmd(o, false).unwrap_err();
        assert!(err.to_string().contains("Container UUID not provided"));
        Ok(())
    }

    #[test]
    fn cannot_mix_exec_and_restore() -> ConmonResult<()> {
        let runtime = make_temp_file_with_mode(0o700);
        let o = Opts {
            exec: true,
            restore: Some(PathBuf::from("checkpoint")),
            cid: Some("abc".into()),
            cuuid: Some("u1".into()),
            runtime: Some(runtime.path().to_path_buf()),
            ..Default::default()
        };
        let err = determine_cmd(o, false).unwrap_err();
        assert!(err.to_string().contains("Cannot use 'exec' and 'restore'"));
        Ok(())
    }

    #[test]
    fn runtime_must_be_executable() -> ConmonResult<()> {
        let runtime = make_temp_file_with_mode(0o600);
        let o = Opts {
            cid: Some("abc".into()),
            cuuid: Some("u1".into()),
            runtime: Some(runtime.path().to_path_buf()),
            ..Default::default()
        };
        let err = determine_cmd(o, false).unwrap_err();
        assert!(err.to_string().contains("is not valid"));
        Ok(())
    }

    #[test]
    fn exec_success_with_spec_and_attach_new_api() -> ConmonResult<()> {
        let runtime = make_temp_file_with_mode(0o700);
        let o = Opts {
            api_version: Some(1),
            exec: true,
            attach: true,
            cid: Some("abc".into()),
            cuuid: Some("u1".into()),
            runtime: Some(runtime.path().to_path_buf()),
            exec_process_spec: Some(PathBuf::from("proc.json")),
            ..Default::default()
        };
        let cmd = determine_cmd(o, false).expect("ok");
        match cmd {
            Cmd::Exec(cfg) => {
                assert_eq!(cfg.common.api_version, 1);
                assert_eq!(cfg.common.cid.as_str(), "abc");
                assert!(cfg.attach);
                assert_eq!(cfg.exec_process_spec, PathBuf::from("proc.json"));
            }
            _ => panic!("expected Exec"),
        }
        Ok(())
    }

    #[test]
    fn exec_missing_spec_errors() -> ConmonResult<()> {
        let runtime = make_temp_file_with_mode(0o700);
        let o = Opts {
            api_version: Some(1),
            exec: true,
            cid: Some("abc".into()),
            cuuid: Some("u1".into()),
            runtime: Some(runtime.path().to_path_buf()),
            ..Default::default()
        };
        let err = determine_cmd(o, false).unwrap_err();
        assert!(
            err.to_string()
                .contains("Exec process spec path not provided")
        );
        Ok(())
    }

    #[test]
    fn restore_success() -> ConmonResult<()> {
        let runtime = make_temp_file_with_mode(0o700);
        let o = Opts {
            cid: Some("abc".into()),
            cuuid: Some("u1".into()),
            runtime: Some(runtime.path().to_path_buf()),
            restore: Some(PathBuf::from("checkpoint")),
            ..Default::default()
        };
        let cmd = determine_cmd(o, false).expect("ok");
        match cmd {
            Cmd::Restore(cfg) => {
                assert_eq!(cfg.common.cid.as_str(), "abc");
                assert_eq!(cfg.restore_path, PathBuf::from("checkpoint"));
            }
            _ => panic!("expected Restore"),
        }
        Ok(())
    }

    #[test]
    fn run_defaults_success() -> ConmonResult<()> {
        let runtime = make_temp_file_with_mode(0o700);
        let o = Opts {
            cid: Some("abc".into()),
            cuuid: Some("u1".into()),
            runtime: Some(runtime.path().to_path_buf()),
            ..Default::default()
        };
        // no bundle/container_pidfile specified -> defaults should kick in
        let cwd = std::env::current_dir()?;
        let cmd = determine_cmd(o, false).expect("ok");
        match cmd {
            Cmd::Create(cfg) => {
                // bundle defaults to cwd
                assert_eq!(cfg.common.bundle, cwd);
                // container-pidfile defaults to "$cwd/pidfile-$cid"
                assert_eq!(cfg.common.container_pidfile, cwd.join("pidfile-abc"));
            }
            _ => panic!("expected Run"),
        }
        Ok(())
    }

    #[test]
    fn is_executable_behaves_as_expected() -> ConmonResult<()> {
        let exec = make_temp_file_with_mode(0o700);
        assert!(is_executable(exec.path()));

        let nonexec = make_temp_file_with_mode(0o600);
        assert!(!is_executable(nonexec.path()));
        Ok(())
    }

    #[test]
    fn plain_path_without_plugin_prefix() -> ConmonResult<()> {
        let o = Opts {
            log_path: vec![PathBuf::from("/var/log/my.log")],
            ..Default::default()
        };

        let entries = determine_log_plugin(&o)?;
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].0, "file");
        assert_eq!(entries[0].1.path, PathBuf::from("/var/log/my.log"));
        Ok(())
    }

    #[test]
    fn plugin_and_path_with_whitespace_are_trimmed() -> ConmonResult<()> {
        let o = Opts {
            log_path: vec![PathBuf::from("  file  :  /var/log/app.log  ")],
            ..Default::default()
        };

        let entries = determine_log_plugin(&o)?;
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].0, "file");
        assert_eq!(entries[0].1.path, PathBuf::from("/var/log/app.log"));
        Ok(())
    }

    #[test]
    fn bare_none_null_off_are_drivers_not_paths() -> ConmonResult<()> {
        for name in ["none", "null", "off"] {
            let o = Opts {
                log_path: vec![PathBuf::from(name)],
                ..Default::default()
            };
            let entries = determine_log_plugin(&o)?;
            assert_eq!(entries.len(), 1);
            // `null` and `off` are legacy spellings of `none`.
            assert_eq!(entries[0].0, "none");
            assert!(entries[0].1.path.as_os_str().is_empty());
        }
        Ok(())
    }

    #[test]
    fn bare_journald_is_driver_not_path() -> ConmonResult<()> {
        let o = Opts {
            log_path: vec![PathBuf::from("journald")],
            cid: Some("0123456789abcdef".into()),
            ..Default::default()
        };
        let entries = determine_log_plugin(&o)?;
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].0, "journald");
        assert!(entries[0].1.path.as_os_str().is_empty());
        Ok(())
    }

    #[cfg(feature = "splunk")]
    #[test]
    fn log_driver_splunk_is_accepted() -> ConmonResult<()> {
        let o = Opts {
            log_driver: vec!["splunk".into()],
            log_driver_opts: vec![
                (
                    "splunk-url".into(),
                    "https://splunk.example:8088/services/collector/event".into(),
                ),
                ("splunk-token".into(), "command-line-token".into()),
            ],
            ..Default::default()
        };
        let entries = determine_log_driver(&o)?;
        assert_eq!(entries[0].0, "splunk");
        assert_eq!(entries[0].1.log_driver_opts.len(), 2);
        crate::logging::splunk_logger::SplunkLogger::new(&entries[0].1, None)?;
        Ok(())
    }

    #[test]
    fn log_driver_syslog_is_accepted() -> ConmonResult<()> {
        let o = Opts {
            log_driver: vec!["syslog".into()],
            ..Default::default()
        };
        let entries = determine_log_driver(&o)?;
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].0, "syslog");
        Ok(())
    }

    #[test]
    fn log_driver_syslog_carries_remote_opts() -> ConmonResult<()> {
        let o = Opts {
            log_driver: vec!["syslog".into()],
            log_driver_opts: vec![
                ("syslog-address".into(), "tcp://localhost:1514".into()),
                ("syslog-facility".into(), "local0".into()),
            ],
            ..Default::default()
        };
        let entries = determine_log_driver(&o)?;
        assert_eq!(entries[0].0, "syslog");
        assert_eq!(entries[0].1.log_driver_opts.len(), 2);
        assert!(
            entries[0]
                .1
                .log_driver_opts
                .iter()
                .any(|(k, v)| k == "syslog-address" && v == "tcp://localhost:1514")
        );
        assert!(
            entries[0]
                .1
                .log_driver_opts
                .iter()
                .any(|(k, v)| k == "syslog-facility" && v == "local0")
        );
        Ok(())
    }

    #[test]
    fn log_driver_file_uses_path_opt() -> ConmonResult<()> {
        let o = Opts {
            log_driver: vec!["k8s-file".into()],
            log_driver_opts: vec![("path".into(), "/var/log/k8s.log".into())],
            ..Default::default()
        };
        let entries = determine_log_driver(&o)?;
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].0, "k8s_file");
        assert_eq!(entries[0].1.path, PathBuf::from("/var/log/k8s.log"));
        assert_eq!(entries[0].1.log_driver_opts.len(), 1);
        Ok(())
    }

    #[test]
    fn resolve_prefers_log_driver_and_rejects_mix() {
        let mixed = Opts {
            log_driver: vec!["journald".into()],
            log_path: vec![PathBuf::from("/tmp/a.log")],
            cid: Some("0123456789abcdef".into()),
            ..Default::default()
        };
        let err = resolve_log_plugins(&mixed).unwrap_err();
        assert!(err.to_string().contains("cannot combine --log-driver"));

        let driver_only = Opts {
            log_driver: vec!["none".into()],
            ..Default::default()
        };
        let entries = resolve_log_plugins(&driver_only).unwrap();
        assert_eq!(entries[0].0, "none");
    }

    #[test]
    fn parse_log_driver_opt_splits_on_first_equals() {
        assert_eq!(
            parse_log_driver_opt("path=/var/log/a=b.log").unwrap(),
            ("path".into(), "/var/log/a=b.log".into())
        );
        assert!(parse_log_driver_opt("nosplit").is_err());
    }

    #[test]
    fn delivery_flags_are_not_log_driver_opts() {
        for key in ["mode", "max-buffer-size"] {
            let o = Opts {
                log_driver: vec!["none".into()],
                log_driver_opts: vec![(key.into(), "non-blocking".into())],
                ..Default::default()
            };
            let err = resolve_log_plugins(&o).unwrap_err();
            assert!(err.msg.contains("not a driver option"), "{key}: {err}");
        }
    }

    #[test]
    fn repeated_log_delivery_flags_keep_the_last_value() {
        let opts = Opts::try_parse_from([
            "conmon",
            "--log-mode",
            "blocking",
            "--log-mode",
            "non-blocking",
            "--log-max-buffer-size",
            "1m",
            "--log-max-buffer-size",
            "2m",
        ])
        .expect("a repeated log flag replaces the earlier value");
        assert_eq!(opts.log_mode.as_deref(), Some("non-blocking"));
        assert_eq!(opts.log_max_buffer_size.as_deref(), Some("2m"));
        match log_delivery_mode(&opts).unwrap() {
            DeliveryMode::NonBlocking { max_buffer_size } => {
                assert_eq!(max_buffer_size, 2_000_000);
            }
            DeliveryMode::Blocking => panic!("last --log-mode must win"),
        }
    }

    #[test]
    fn null_plugin_alias_is_parsed() -> ConmonResult<()> {
        let o = Opts {
            log_path: vec![PathBuf::from("null:/var/log/null.log")],
            ..Default::default()
        };

        let entries = determine_log_plugin(&o)?;
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].0, "none");
        assert_eq!(entries[0].1.path, PathBuf::from("/var/log/null.log"));
        Ok(())
    }

    #[test]
    fn off_plugin_alias_is_parsed() -> ConmonResult<()> {
        let o = Opts {
            log_path: vec![PathBuf::from("off:/var/log/off.log")],
            ..Default::default()
        };

        let entries = determine_log_plugin(&o)?;
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].0, "none");
        assert_eq!(entries[0].1.path, PathBuf::from("/var/log/off.log"));
        Ok(())
    }

    #[test]
    fn plugin_dash_is_normalized_to_underscore() -> ConmonResult<()> {
        let o = Opts {
            log_path: vec![PathBuf::from("k8s-file:/var/log/k8s.log")],
            ..Default::default()
        };

        let entries = determine_log_plugin(&o)?;
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].0, "k8s_file");
        assert_eq!(entries[0].1.path, PathBuf::from("/var/log/k8s.log"));
        Ok(())
    }

    #[test]
    fn empty_plugin_part_does_not_change_plugin_but_sets_path() -> ConmonResult<()> {
        // Starts with default "file" plugin, but entry has empty plugin name.
        // Should still set the path from the right side of the colon.
        let o = Opts {
            log_path: vec![PathBuf::from(":/tmp/only-path.log")],
            ..Default::default()
        };

        let entries = determine_log_plugin(&o)?;
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].0, "file"); // unchanged
        assert_eq!(entries[0].1.path, PathBuf::from("/tmp/only-path.log"));
        Ok(())
    }

    #[test]
    fn log_max_files_negative_is_rejected() {
        let o = Opts {
            log_path: vec![PathBuf::from("/var/log/my.log")],
            log_max_files: -1,
            ..Default::default()
        };

        let err = determine_log_plugin(&o).unwrap_err();
        assert!(
            err.to_string()
                .contains("log-max-files must be non-negative")
        );
    }

    #[test]
    fn log_size_max_negative_means_unlimited() -> ConmonResult<()> {
        let o = Opts {
            log_path: vec![PathBuf::from("/var/log/my.log")],
            log_size_max: Some(-1),
            log_global_size_max: Some(-5),
            ..Default::default()
        };
        let entries = determine_log_plugin(&o)?;
        assert_eq!(entries[0].1.max_size, None);
        assert_eq!(entries[0].1.global_max_size, None);
        Ok(())
    }

    #[test]
    fn clap_accepts_space_separated_negative_log_sizes() {
        // Podman/CRI-O pass forms like `--log-size-max -1`; allow_negative_numbers
        // must accept these without treating `-1` as an unknown flag.
        let opts = Opts::try_parse_from([
            "conmon",
            "--log-size-max",
            "-1",
            "--log-global-size-max",
            "-1",
            "--log-max-files",
            "-1",
        ])
        .expect("clap should accept space-separated negative log sizes");
        assert_eq!(opts.log_size_max, Some(-1));
        assert_eq!(opts.log_global_size_max, Some(-1));
        assert_eq!(opts.log_max_files, -1);
    }

    #[test]
    fn clap_rejects_negative_timeout_and_exit_delay() {
        // Parsed as u64, so negatives are not accepted values.
        for args in [
            ["conmon", "--timeout", "-1"].as_slice(),
            ["conmon", "--exit-delay", "-1"].as_slice(),
            ["conmon", "--timeout=-1"].as_slice(),
            ["conmon", "--exit-delay=-1"].as_slice(),
        ] {
            let err =
                Opts::try_parse_from(args).expect_err("negative seconds must fail clap parse");
            let msg = err.to_string();
            assert!(
                msg.contains("unexpected argument") || msg.contains("invalid value"),
                "unexpected error for {args:?}: {msg}"
            );
        }
    }

    #[test]
    fn log_size_max_zero_and_positive_are_preserved() -> ConmonResult<()> {
        let o = Opts {
            log_path: vec![PathBuf::from("/var/log/my.log")],
            log_size_max: Some(0),
            log_global_size_max: Some(4096),
            ..Default::default()
        };
        let entries = determine_log_plugin(&o)?;
        assert_eq!(entries[0].1.max_size, None);
        assert_eq!(entries[0].1.global_max_size, Some(4096));
        Ok(())
    }

    #[test]
    fn log_size_limit_checked_conversion_boundaries() -> ConmonResult<()> {
        assert_eq!(log_size_limit("log-size-max", None)?, None);
        assert_eq!(log_size_limit("log-size-max", Some(-1))?, None);
        assert_eq!(log_size_limit("log-size-max", Some(i64::MIN))?, None);
        assert_eq!(log_size_limit("log-size-max", Some(0))?, None);
        assert_eq!(log_size_limit("log-size-max", Some(1))?, Some(1));
        // i64::MAX always fits in usize on 64-bit; on 32-bit it must error.
        match log_size_limit("log-size-max", Some(i64::MAX)) {
            Ok(v) => assert_eq!(v, Some(usize::try_from(i64::MAX).unwrap())),
            Err(err) => assert!(err.to_string().contains("out of range")),
        }
        Ok(())
    }

    #[test]
    fn timeout_zero_means_disabled() -> ConmonResult<()> {
        let runtime = make_temp_file_with_mode(0o700);
        let o = Opts {
            cid: Some("abc".into()),
            cuuid: Some("u1".into()),
            runtime: Some(runtime.path().to_path_buf()),
            timeout: Some(0),
            ..Default::default()
        };
        let cmd = determine_cmd(o, false)?;
        match cmd {
            Cmd::Create(cfg) => assert_eq!(cfg.common.timeout, None),
            other => panic!("expected Create, got {other:?}"),
        }
        Ok(())
    }

    #[test]
    fn timeout_positive_is_preserved() -> ConmonResult<()> {
        let runtime = make_temp_file_with_mode(0o700);
        let o = Opts {
            cid: Some("abc".into()),
            cuuid: Some("u1".into()),
            runtime: Some(runtime.path().to_path_buf()),
            timeout: Some(30),
            ..Default::default()
        };
        let cmd = determine_cmd(o, false)?;
        match cmd {
            Cmd::Create(cfg) => assert_eq!(cfg.common.timeout, Some(30)),
            other => panic!("expected Create, got {other:?}"),
        }
        Ok(())
    }

    #[test]
    fn log_max_files_zero_with_rotate_is_rejected() {
        let o = Opts {
            log_path: vec![PathBuf::from("/var/log/my.log")],
            log_rotate: true,
            log_max_files: 0,
            ..Default::default()
        };

        let err = determine_log_plugin(&o).unwrap_err();
        assert!(err.to_string().contains("log-max-files must be at least 1"));
    }

    #[test]
    fn allowlist_dirs_is_none_when_not_specified() -> ConmonResult<()> {
        let o = Opts {
            log_path: vec![PathBuf::from("/var/log/my.log")],
            ..Default::default()
        };

        let entries = determine_log_plugin(&o)?;
        assert_eq!(entries.len(), 1);
        assert!(entries[0].1.allowlist_dirs.is_none());
        Ok(())
    }

    #[test]
    fn multiple_log_paths_produce_multiple_entries() -> ConmonResult<()> {
        let o = Opts {
            log_path: vec![
                PathBuf::from("file:/var/log/a.log"),
                PathBuf::from("journald"),
            ],
            cid: Some("cid1234567890".into()),
            cuuid: Some("cuuid".into()),
            ..Default::default()
        };

        let entries = determine_log_plugin(&o)?;
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].0, "file");
        assert_eq!(entries[0].1.path, PathBuf::from("/var/log/a.log"));
        assert_eq!(entries[1].0, "journald");
        assert_eq!(entries[1].1.path, PathBuf::new());
        Ok(())
    }

    #[test]
    fn passthrough_combined_with_other_plugin_is_rejected() {
        let o = Opts {
            log_path: vec![
                PathBuf::from("passthrough"),
                PathBuf::from("/var/log/other.log"),
            ],
            ..Default::default()
        };

        let err = determine_log_plugin(&o).unwrap_err();
        assert!(
            err.to_string()
                .contains("passthrough log driver cannot be combined")
        );
    }

    #[test]
    fn log_driver_unknown_is_rejected() {
        let o = Opts {
            log_driver: vec!["notadriver".into()],
            ..Default::default()
        };
        let err = determine_log_driver(&o).unwrap_err();
        assert!(err.to_string().contains("No such log driver notadriver"));
    }

    #[test]
    fn log_driver_rejects_legacy_null_and_off_aliases() {
        for name in ["null", "off"] {
            let o = Opts {
                log_driver: vec![name.into()],
                ..Default::default()
            };
            let err = determine_log_driver(&o).unwrap_err();
            assert!(
                err.to_string()
                    .contains(&format!("No such log driver {name}")),
                "{name}: {err}"
            );
        }
    }
}
