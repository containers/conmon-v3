# NAME

conmon - OCI container monitor used by Podman and CRI-O

# SYNOPSIS

**conmon** [OPTIONS] -c _CID_ --runtime _PATH_

Create/run, exec into, or restore a container while handling logging, exit status reporting, and lifecycle integration for higher-level tools.

# DESCRIPTION

**conmon** is a small, feature-focused OCI container monitor used primarily by
Podman and CRI-O. It launches an OCI runtime (such as **runc**), keeps track of
the container process, manages attach sockets, handles stdio, writes exit
status files, and forwards container logs to a pluggable logging backend.

The same command-line interface supports multiple logical modes:

- **Create / run (default)**: start a container using an OCI bundle.
- **Exec**: execute an additional process in an existing container.
- **Restore**: restore a container from a checkpoint.
- **Version**: print the conmon version and exit.

The mode is selected using flags such as **--exec**, **--restore**, and
**--version**, not by subcommands.

# OPTIONS

Unless stated otherwise, boolean options are disabled by default and become
enabled when specified. Options marked "(multiple)" may be given more than
once.

## General options

**--version**

: Print the conmon version and exit.

**--api-version**=_INT_

: Conmon API version to use. If omitted, defaults to 0. API version affects
  exec/attach behavior: attaching to an exec session (**--exec-attach**) is
  only allowed when **--api-version** is at least 1.

**-c**, **--cid**=_STRING_

: Container ID. This uniquely identifies the container instance and is
  required for all modes other than **--version**. If missing, conmon fails
  with "Container ID not provided. Use --cid".

**-u**, **--cuuid**=_STRING_

: Container UUID. Required for create/run and restore, and for exec with
  non-legacy API versions. It may be omitted only for legacy exec mode when
  **--api-version** is less than 1 and **--exec** is used. Otherwise conmon
  fails with "Container UUID not provided. Use --cuuid".

**-n**, **--name**=_STRING_

: Human-readable container name. This is used in logging metadata and may
  appear in log records depending on the configured log driver.

**-b**, **--bundle**=_PATH_

: Location of the OCI bundle directory. If not specified, conmon defaults to
  the current working directory. The bundle is also used as the default
  location for the conmon debug log file (see **ENVIRONMENT**).

**-r**, **--runtime**=_PATH_

: Path to the OCI runtime binary used to manage the container (for example,
  **/usr/bin/runc**). This option is required for all modes other than
  **--version**. The path must refer to an executable file; otherwise conmon
  fails with "Runtime path ... is not valid".

**--runtime-arg**=_ARG_ (multiple)

: Additional argument to pass to the runtime for all operations. Can be
  specified multiple times. Values may begin with **-**.

**--runtime-opt**=_ARG_ (multiple)

: Additional options passed to the runtime for restore or exec operations.
  Can be specified multiple times. Values may begin with **-**.

**--persist-dir**=_PATH_

: Persistent directory for the container. conmon writes exit status files here
  so higher-level tools can detect container exit using inotify or directory
  polling.

**--socket-dir-path**=_PATH_

: Directory where attach sockets for the container are created. If not
  specified, defaults to **/var/run/crio**.

**--full-attach**

: Use the full path to the attach socket instead of truncating it based on
  **--socket-dir-path**. When specified, conmon ignores **--socket-dir-path**
  for the attach socket path computation.

**--sdnotify-socket**=_PATH_

: Path to the host's systemd sd-notify socket. When set, conmon relays
  sd-notify messages from the container to this socket.

**--timeout**, **-T**=_SECONDS_

: Kill the container after the specified timeout in seconds. If unset or **0**,
  conmon does not impose a timeout on the container. Negative values are
  rejected.

**--sync**

: Keep the main conmon process as the direct parent of the container by only
  forking once. This is mainly useful for debugging or special integration
  scenarios.

**--syslog**

: Log to syslog. This is intended for use with the cgroupfs cgroup manager.
  It controls how conmon itself logs; it is distinct from the container log
  driver configured via **--log-driver** / **--log-path**.

**-s**, **--systemd-cgroup**

: Enable systemd-based cgroup management instead of cgroupfs when launching
  or restoring a container. This is passed through as part of the runtime
  configuration.

**--no-new-keyring**

: Do not create a new session keyring for the container.

**--no-pivot**

: Disable **pivot_root(2)** and use alternative root switching mechanisms.

**--replace-listen-pid**

: Replace an existing listen PID with the OCI runtime PID, when set. This is
  used by some higher-level integrations for PID tracking.

**--stdin**, **-i**

: Open a pipe to pass standard input to the container.

**--terminal**, **-t**

: Allocate a pseudo-TTY for the container's stdin/stdout/stderr.

## PID files and exit handling

**--conmon-pidfile**, **-P**=_PATH_

: Write the PID of the conmon monitor process to the given file.

**--container-pidfile**, **-p**=_PATH_

: Write the PID of the initial process inside the container to the given
  file. If this option is not provided, conmon defaults to a file named
  **pidfile-**_CID_ in the current working directory.

**--pidfile**=_PATH_ (deprecated)

: Deprecated PID file option kept for backward compatibility. Hidden from the
  built-in help output; prefer **--conmon-pidfile** or **--container-pidfile**
  instead.

**--exit-dir**=_PATH_

: Path to the directory where exit files are written. These files allow
  higher-level tools such as Podman or CRI-O to detect container exit and
  read exit status.

**--exit-command**=_PATH_

: Path to an external program to execute when the container terminates. The
  exit command receives arguments from **--exit-command-arg** and runs after
  exit files are written.

**--exit-command-arg**=_ARG_ (multiple)

: Additional argument to pass to the program specified by **--exit-command**.
  May be specified multiple times. Values may begin with **-**.

**--exit-delay**=_SECONDS_

: Delay, in seconds, before invoking the exit command after container exit.
  The value must be greater than or equal to **0**.

## Logging options

**--log-level**=_LEVEL_

: Set the minimum log level for conmon's own debug logging (separate from
  container logs). The supported values follow the typical logging levels
  (for example, **debug**, **info**, **warn**, **error**); invalid values are
  treated according to the internal logger defaults.

**--log-driver**=_NAME_ (multiple)

: Select the container log driver. Preferred over the deprecated
  **--log-path**. Can be specified multiple times. Dashes in the name are
  normalized to underscores (for example, `k8s-file` becomes `k8s_file`).
  Supported drivers:

  * `file` / `k8s_file` - File logging. Path is taken from
    **--log-driver-opt** `path=...` (**k8s_file** requires a path).
  * `journald` - Write container output to the systemd journal.
  * `syslog` - Write container output to syslog. Without **--log-driver-opt**
    `syslog-address`, messages go through **openlog(3)**/**syslog(3)**
    (process-global; only one such driver may be active). With
    `syslog-address`, messages are sent to a remote endpoint (see below).
  * `splunk` - POST each container line to a Splunk HTTP Event Collector
    endpoint. See **Splunk HEC** and **Splunk token** below.
  * `none` - Discard container output.
  * `passthrough` - Do not capture container output. The container inherits
    conmon's standard streams, and conmon does not create an attach socket.
    Cannot be combined with other drivers.

  Cannot be combined with **--log-path**. If neither **--log-driver** nor
  **--log-path** is provided, conmon exits with an error.

**--log-driver-opt**=_KEY=VALUE_ (multiple)

: Driver-specific option for **--log-driver**. Can be specified multiple
  times. For **file** / **k8s_file**, use `path=/path/to/logfile`.
  For **syslog**:

  * `syslog-address` - Remote destination. Supported forms:
    `tcp://HOST[:PORT]`, `udp://HOST[:PORT]` (default port **514**),
    `unix:///PATH`, `unixgram:///PATH`. Omit the option for local
    **openlog(3)**/**syslog(3)**; an empty value is an error.
  * `syslog-facility` - Facility name or number (for example `daemon`,
    `user`, `local0`, or `3`). Defaults to **user** for local delivery and
    **daemon** for remote. Only facilities present on the portable syslog
    facility set are accepted.

  TCP and UDP messages use RFC 5424. TCP prefixes each message with its
  octet count (RFC 6587). `unix://` and `unixgram://` follow Docker's
  traditional local layout: `<PRI>`, Go's `time.Stamp`, the tag, and the
  pid, then the line and a trailing newline. Those sockets have no
  octet-count prefix.

**--log-driver-secret-fd**=_FD_

: Inherited read end of a pipe that carries one log-driver secret.
  The argument is the descriptor number, not the secret. conmon reads
  that payload once and passes the same bytes to every configured
  driver. It does not carry a separate secret for each driver. Only
  the Splunk driver uses the bytes today, as the HEC token. Other
  drivers ignore them. See **Splunk token** below.

**--log-mode**=_MODE_

: How container output is delivered to every configured driver.
  `blocking` (the default) waits for each driver, so a slow or stuck driver
  can stall the container. `non-blocking` lets the container keep running
  and holds output in memory, up to **--log-max-buffer-size**. Once that
  buffer is full, further output is dropped and delivery is not guaranteed.
  conmon warns when output is dropped. The drivers share one buffer, so a
  slow driver can delay the others. Output already accepted is sent before
  conmon exits. A driver error does not stop the container.

**--log-max-buffer-size**=_SIZE_

: Queue limit for **--log-mode** `non-blocking`. Default **1m**
  (1,000,000 bytes). `k`/`m`/`g` are decimal; `KiB`/`MiB`/`GiB` are binary.
  Valid only together with **--log-mode** `non-blocking`.

  Example:

      conmon ... --log-driver syslog \
          --log-mode non-blocking \
          --log-max-buffer-size 4m \
          --log-driver-opt syslog-address=tcp://logs.example:514

      conmon ... --log-driver splunk \
          --log-mode non-blocking \
          --log-max-buffer-size 4m \
          --log-driver-secret-fd 7 \
          --log-driver-opt splunk-url=https://splunk.example:8088/services/collector/event

**Splunk HEC**

: Available when built with Cargo feature `splunk` (default). Sends one
  JSON event per container line to `splunk-url` (full `http(s)://` HEC
  event URL). Dialing starts on the first line.
  Required: `splunk-url` and the HEC token. Pass the token with
  **--log-driver-opt** `splunk-token=`, or through **--log-driver-secret-fd**
  (see **Splunk token**).
  Optional **--log-driver-opt** values: `splunk-source`, `splunk-sourcetype`,
  `splunk-index`, `splunk-insecureskipverify` (`true`/`1` skips TLS verify).

  Each complete line is posted as one JSON object. The `time` is seconds
  since the Unix epoch. The `event.source` is `stdout` or `stderr`.
  The `event.tag` is **--log-tag** when that option is set. Otherwise it is
  the container name, the first 12 characters of the container id, or
  `conmon`. When set, `splunk-source`, `splunk-sourcetype`, and `splunk-index`
  are added as top-level fields.

      {
        "time": 1710000000.0,
        "event": {
          "line": "hello",
          "source": "stdout",
          "tag": "myctr"
        }
      }

  Example:

      conmon --cid ID --cuuid ID --runtime /usr/bin/crun \
          --log-driver splunk \
          --log-driver-secret-fd 7 \
          --log-driver-opt splunk-url=https://splunk.example:8088/services/collector/event \
          --log-driver-opt splunk-index=main \
          --log-tag myctr ...

## Splunk token

**--log-driver-secret-fd** names the inherited read end of a pipe.
The engine keeps the write end. The only secret defined today is the
Splunk HEC token: raw UTF-8, then EOF, not trimmed. conmon reads until
the write end closes. The same bytes go to every configured driver;
only Splunk uses them.

Spawn conmon with the read end, write the token, and close the write
end before waiting on `_OCI_SYNCPIPE` or `_OCI_ATTACHPIPE`. Waiting
for readiness before writing the token deadlocks.

**--log-driver-opt** `splunk-token=` also supplies the token. That value
is visible on the command line. If both are set, conmon warns and uses
the pipe. The inherited pipe keeps the token off
the command line, out of the environment, and out of diagnostic output.
`conmon --help` lists this option when the transport exists; that does
not mean the Splunk driver was built. `conmon --version` prints only
the version and commit.

**-l**, **--log-path**=_SPEC_ (multiple)

: **Deprecated.** Use **--log-driver** (and **--log-driver-opt**) instead.
  Legacy container logging destination. Can be specified multiple
  times. Each value has one of the following forms:

  * `driver:path` - Use the given driver and log to *path*.
    Dashes in the driver name are normalized to underscores (for example,
    `k8s-file` becomes `k8s_file`).
  * `journald` - Use the **journald** driver.
  * `passthrough` - Use the **passthrough** driver (no additional file path).
  * `none` - Discard container output. **null** and **off** are accepted as
    legacy spellings of **none**.
  * `path` - Any other non-empty value is treated as a file path for the
    default **file** driver.

  Use **--log-driver syslog** for the syslog driver (not **--log-path**).
  Cannot be combined with **--log-driver**.

**--log-size-max**=_BYTES_

: Maximum size in bytes of a single container log file before rotation or
  truncation is considered. If unset or **0**, there is no size-based limit.
  Negative values (including **-1**, the historical CRI-O default) also mean
  unlimited.

**--log-global-size-max**=_BYTES_

: Maximum total size in bytes of all log files managed by the log driver. If
  unset or **0**, there is no global size limit. Negative values (including
  **-1**) also mean unlimited.

**--log-tag**=_STRING_

: Additional tag to include in log records.

**--log-label**=_STRING_ (multiple)

: Additional label to include in log records. Can be specified multiple times.

**--log-allowlist-dir**=_PATH_ (multiple)

: Allowed log directory. Can be specified multiple times. When set, the log
  driver restricts log writes to the given directories. If omitted, no
  allowlist restriction is applied.

**--no-container-partial-message**

: Do not set **CONTAINER_PARTIAL_MESSAGE=true** for partial log lines when
  using the **journald** log driver. If specified with a non-**journald**
  driver, conmon logs a warning and the option has no effect.

**--no-sync-log**

: Do not manually call sync on logs after container shutdown. This can
  improve performance at the cost of potentially losing log records in the
  event of a sudden system failure.

**--log-rotate**

: Enable log rotation instead of truncation when **--log-size-max** is
  reached. Rotation requires **--log-max-files** to be at least 1.

**--log-max-files**=_N_

: Number of backup log files to keep when rotation is enabled. The default is
  1. The value must be non-negative; values greater than **INT32_MAX** are
  rejected. If **--log-rotate** is specified and **--log-max-files** is 0,
  conmon exits with "log-max-files must be at least 1 when log-rotate is
  enabled".

## Exec and restore options

These options select and configure the exec and restore modes. They cannot be
combined arbitrarily.

**-e**, **--exec**

: Exec a command into a running container, instead of creating a new
  container. When **--exec** is set:

  * **--exec-process-spec** is required.
  * **--cuuid** is required unless **--api-version** is less than 1 (legacy
    exec API).
  * **--restore** must not be set.

**--exec-process-spec**=_PATH_

: Path to the OCI process specification (typically a JSON file) describing the
  process to execute inside the container. Required when **--exec** is used.
  If missing, conmon exits with "Exec process spec path not provided. Use
  --exec-process-spec".

**--exec-attach**

: Attach to an exec session. This option is only valid when **--exec** is
  also specified, and when **--api-version** is at least 1. If used without
  **--exec**, conmon fails with "Attach can only be specified with exec". If
  used with **--api-version** less than 1, conmon fails with "Attach can only
  be specified for a non-legacy exec session".

**--restore**=_PATH_

: Restore a container from a previously created checkpoint at the specified
  path. When **--restore** is used:

  * **--exec** must not be set (conmon rejects configurations that use both).
  * **--cid**, **--cuuid**, and **--runtime** are still required.

**--restore-arg**=_ARG_ (deprecated, multiple)

: Additional argument to pass to the restore command. Deprecated and hidden
  from the built-in help, but still parsed for backward compatibility. Values
  may begin with **-**.

## Attach and I/O behavior

**--leave-stdin-open**

: Leave standard input open when the attached client disconnects, instead of
  closing the container's stdin.

## Mode selection summary

conmon selects its internal command mode based on the provided options:

- **Version mode**
  * Selected when **--version** is specified.
  * Prints version information and exits immediately.

- **Restore mode**
  * Selected when **--restore** is provided (and **--exec** is not).
  * Restores a container from the specified checkpoint path.

- **Exec mode**
  * Selected when **--exec** is set (and **--restore** is not).
  * Runs an additional process in an existing container using
    **--exec-process-spec**, optionally with **--exec-attach**.

- **Create / run mode**
  * Default when neither **--exec** nor **--restore** nor **--version** is
    set.
  * Creates and runs a new container using the OCI bundle at **--bundle** (or
    the current working directory by default).

# ENVIRONMENT

The following environment variables affect conmon's own debug logging. They do
not control the container log driver, which is configured via **--log-driver**
(or deprecated **--log-path**) and related CLI options.

**CONMON_LOG_PATH**

: Path to the debug log file for conmon itself. If not set, and **--bundle**
  is provided, conmon defaults to writing its debug log to
  _BUNDLE_/**conmon-debug.log**. If neither **CONMON_LOG_PATH** nor
  **--bundle** is set, no debug log file path is configured.

**CONMON_LOG_LEVEL**

: Minimum log level for conmon's internal debug logging. If not set or set to
  an invalid value, conmon defaults to a debug-level log filter.

# EXIT STATUS

On success, conmon exits with the exit status of the container or exec
process, depending on the active mode. On internal errors (invalid arguments,
runtime failures, logging misconfiguration, and similar), conmon prints an
error message of the form:

> conmon: _MESSAGE_

and exits with an appropriate non-zero status code.

In all normal cases, conmon:

- Writes exit files into the directory specified by **--persist-dir** and/or
  **--exit-dir**, so higher-level tools can detect container exit and read the
  exit status.
- Flushes any buffered container log output in the configured log driver
  before exiting.
- Optionally runs the program specified by **--exit-command**, passing any
  **--exit-command-arg** values, after an optional **--exit-delay**.

# EXAMPLES

Create and run a container using an OCI bundle in the current directory,
logging to a file:

    conmon \
      --cid mycid \
      --cuuid 123e4567-e89b-12d3-a456-426655440000 \
      --runtime /usr/bin/runc \
      --log-path /var/log/containers/mycid.log

Exec a process in a running container with attach, using API version 1 and a
process spec:

    conmon \
      --cid mycid \
      --cuuid 123e4567-e89b-12d3-a456-426655440000 \
      --runtime /usr/bin/runc \
      --api-version 1 \
      --exec \
      --exec-process-spec /run/mycid/exec-spec.json \
      --exec-attach \
      --log-path passthrough

Restore a container from a checkpoint with systemd cgroups enabled:

    conmon \
      --cid mycid \
      --cuuid 123e4567-e89b-12d3-a456-426655440000 \
      --runtime /usr/bin/runc \
      --restore /var/lib/checkpoints/mycid \
      --systemd-cgroup \
      --log-path file:/var/log/containers/mycid.log

# SEE ALSO

**runc(8)**, **podman(1)**, **crio(8)**

