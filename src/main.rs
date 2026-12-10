#![allow(clippy::collapsible_if)]
use ::log::LevelFilter;
use ::log::debug;
use ::log::error;
use ::log::info;
use clap::Parser;
use conmon::Cid;
use conmon::cli::{
    Cmd, Opts, determine_cmd, log_delivery_mode, resolve_log_plugins, validate_log_tag_locale,
};
use conmon::commands::create::Create;
use conmon::commands::exec::Exec;
use conmon::commands::restore::Restore;
use conmon::commands::version::Version;
use conmon::error::{ConmonError, ConmonResult};
use conmon::exit::install_teardown_exit_on_lifecycle_signals;
use conmon::exit::run_exit_command;
use conmon::exit::snapshot_open_fds;
use conmon::exit::unblock_lifecycle_signals;
use conmon::exit::write_exit_files;
use conmon::log;
use conmon::logging::plugin::initialize_log_plugins;
use conmon::runtime::process::exit_command_allowed;
use conmon::runtime::stdio::read_pipe;
use nix::fcntl::{FcntlArg, FdFlag, fcntl};
use std::fs;
use std::os::fd::FromRawFd;
use std::os::fd::OwnedFd;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::path::PathBuf;
use std::process::ExitCode;

/// Largest `--log-driver-secret-fd` payload. Matches the man page.
const LOG_DRIVER_SECRET_MAX_BYTES: usize = 64 * 1024;

/// Check whether the path refers to an executable file (used for pre-validation only).
fn is_executable(p: &Path) -> bool {
    if let Ok(md) = fs::metadata(p) {
        let mode = md.permissions().mode();
        return (mode & 0o111) != 0;
    }
    false
}

/// Runs the conmon and returns the exit code.
///
/// # Arguments
///
/// * `opts` - The parsed command line options.
///
/// # Returns
///
/// * Exit code the conmon executable should exit with.
fn run_conmon(opts: Opts) -> ConmonResult<i32> {
    // Snapshot the open file descriptors.
    // Podman injects multiple fds into conmon when executing it. It uses these
    // fds to detect whether conmon still runs. We need to close these fds on
    // exit, but we do not want to close any other fd too early, otherwise we
    // could for example kill our own logging fd and stop logging completely
    // too early.
    // We therefore keep the track of fds opened on conmon start before we open
    // anything else.
    // `mut` is used when the log-driver secret pipe is removed from the snapshot.
    let mut open_files = snapshot_open_fds();

    // Read the secret pipe before any logger is built and before debug
    // logging, then close it. Take the inherited descriptor the same way as
    // an OCI pipe, then read it with `read_pipe` until the writer closes.
    // `--version` does not read the pipe.
    let log_driver_secret = match opts.log_driver_secret_fd {
        Some(fd) if !opts.version_flag => {
            // SAFETY: the flag names a descriptor inherited from the parent.
            // Nothing else has taken ownership of it yet.
            let owned = unsafe { OwnedFd::from_raw_fd(fd) };
            open_files.remove(fd);
            fcntl(&owned, FcntlArg::F_SETFD(FdFlag::FD_CLOEXEC)).map_err(|_| {
                ConmonError::new("unable to set close-on-exec on the log-driver secret fd", 1)
            })?;
            let mut payload = Vec::new();
            let mut buf = [0u8; 8192];
            loop {
                let n = read_pipe(&owned, &mut buf)?;
                if n == 0 {
                    break;
                }
                if payload.len().saturating_add(n) > LOG_DRIVER_SECRET_MAX_BYTES {
                    return Err(ConmonError::new(
                        format!("log-driver secret exceeds {LOG_DRIVER_SECRET_MAX_BYTES} bytes"),
                        1,
                    ));
                }
                payload.extend_from_slice(&buf[..n]);
            }
            Some(payload)
        }
        _ => None,
    };

    // Start logging.
    let log_path = PathBuf::new();
    log::init_logging(
        "CONMON_LOG_PATH",
        log_path,
        "CONMON_LOG_LEVEL",
        LevelFilter::Debug,
    )?;

    // Show the basic information about conmon in the logs.
    let git_commit = option_env!("GIT_COMMIT").unwrap_or("unknown");
    info!("Starting conmon version {git_commit}");
    debug!("Command line options: {opts:?}");

    // Handle the `--version` flag here, because we want to show the output
    // even if the log_plugin cannot be initialized for whatever reason.
    if opts.version_flag {
        return Version {}.exec();
    }

    // Pre-validate core arguments so errors match conmon v2 order (e.g. cid before log-path).
    opts.cid
        .as_ref()
        .ok_or_else(|| ConmonError::new("Container ID not provided. Use --cid", 1))?;
    if let Some(ref cid) = opts.cid {
        Cid::parse(cid)?;
    }
    let api_version = opts.api_version.unwrap_or(0);
    let cuuid_required = !opts.exec || api_version >= 1;
    if cuuid_required && opts.cuuid.is_none() {
        return Err(ConmonError::new(
            "Container UUID not provided. Use --cuuid",
            1,
        ));
    }
    let runtime = opts
        .runtime
        .as_ref()
        .ok_or_else(|| ConmonError::new("Runtime path not provided. Use --runtime", 1))?;
    if !is_executable(runtime) {
        return Err(ConmonError::new(
            format!("Runtime path {} is not valid", runtime.display()),
            1,
        ));
    }

    // Parse the log plugin(s) to use and initialize them.
    let plugin_entries = resolve_log_plugins(&opts)?;
    let plugin_names: Vec<&str> = plugin_entries.iter().map(|(n, _)| n.as_str()).collect();
    info!("Using log plugin(s): {:?}", plugin_names);
    let delivery = log_delivery_mode(&opts)?;
    let mut log_plugin =
        initialize_log_plugins(&plugin_entries, delivery, log_driver_secret.as_deref())?;

    // logging_passthrough: only true when the sole plugin is passthrough.
    let logging_passthrough = plugin_entries.len() == 1 && plugin_entries[0].0 == "passthrough";

    // Determine the conmon subcommand to run and execute it.
    let result = match determine_cmd(opts, logging_passthrough) {
        Ok(cmd) => match cmd {
            Cmd::Create(cfg) => Create::new(cfg).exec(log_plugin.as_mut(), &open_files),
            Cmd::Exec(cfg) => Exec::new(cfg).exec(log_plugin.as_mut(), &open_files),
            Cmd::Restore(cfg) => Restore::new(cfg).exec(log_plugin.as_mut(), &open_files),
            Cmd::Version => Version {}.exec(),
        },
        Err(e) => Err(e),
    };

    // Always call write with empty buffer to trigger write of any cached
    // log lines into logs. Without that, we could loose some log messages.
    let no_data: &[u8] = &[];
    if let Err(e) = log_plugin.write(true, no_data) {
        error!("failed to drain stdout log: {e}");
    }
    if let Err(e) = log_plugin.write(false, no_data) {
        error!("failed to drain stderr log: {e}");
    }
    // Non-blocking mode drains the queue and joins the worker. Blocking mode
    // is a no-op. Drop is not the shutdown path.
    if let Err(e) = log_plugin.shutdown() {
        error!("failed to shut down log delivery: {e}");
    }

    // Return the exit code from subcommand execution.
    result
}

fn main() -> ExitCode {
    // Parse the command line arguments and clone the ones we need
    // for the exit handling.
    let opts = Opts::parse();

    // Match conmon-v2 GLib option parsing: invalid locale conversion of --log-tag
    // exits immediately with status 1 and does not run the Podman exit-command
    // (running cleanup while still alive can deadlock with the parent Wait).
    if let Err(e) = validate_log_tag_locale(&opts) {
        eprintln!("conmon: {}", e.msg);
        return ExitCode::from(e.code);
    }

    let exit_command = opts.exit_command.clone();
    let exit_command_args = opts.exit_args.clone();
    let exit_command_delay = opts.exit_delay;
    let exit_dir = opts.exit_dir.clone();
    let persist_dir = opts.persist_dir.clone();
    let cid: Option<Cid> = match &opts.cid {
        None => None,
        Some(s) => match Cid::parse(s) {
            Ok(cid) => Some(cid),
            Err(e) => {
                error!("{}", e.msg);
                None
            }
        },
    };

    // Run the conmon.
    let raw_code = match run_conmon(opts) {
        Ok(code) => code,
        Err(e) => {
            error!("Exiting with error message: {}", e.msg);
            eprintln!("conmon: {}", e.msg);
            info!("Exiting with status {}", e.code);
            // The exit command must not run in the original process. Podman
            // may be blocked in Wait() on it while holding the container lock,
            // and the exit command takes that lock. Return the error status
            // and skip the exit files and the exit command.
            //
            // Once the command is allowed, fall through. That is the surviving
            // child after the double-fork, or this process when --sync skips
            // the fork. Permission does not mean the original parent has
            // already exited or released its lock.
            if !exit_command_allowed() {
                return ExitCode::from(e.code);
            }
            e.code as i32
        }
    };

    // Write exit files while lifecycle signals are still blocked so a pending
    // SIGTERM from systemctl stop cannot interrupt the inotify-visible status.
    write_exit_files(
        raw_code,
        persist_dir.as_ref(),
        exit_dir.as_ref(),
        cid.as_ref(),
    );

    // Unblock so systemd can SIGTERM us during --exit-command (pod stop -t0 →
    // removePodCgroup). Handlers exit with raw_code so Type=notify units keep
    // Result=exit-code (failed when non-zero) instead of a death by KillSignal
    // (ActiveState=inactive).
    install_teardown_exit_on_lifecycle_signals(raw_code as u8);
    unblock_lifecycle_signals();

    // Run the exit command if defined by podman. We do not care about the exit
    // code here.
    let _ = run_exit_command(exit_command, exit_command_args, exit_command_delay);

    // Return the exit code from the run_conmon function.
    info!("Exiting with status {}", raw_code);
    ExitCode::from(raw_code as u8)
}
