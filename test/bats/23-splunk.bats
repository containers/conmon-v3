#!/usr/bin/env bats
#
# Splunk HEC log-driver coverage. A local Python server stands in for Splunk.

load test_helper

setup() {
    check_conmon_binary
    check_runtime_binary
    if ! command -v python3 >/dev/null 2>&1; then
        skip "python3 not available"
    fi
    HEC_PID=""
    HEC_PORT=""
    HEC_LOG=""
}

teardown() {
    if [[ -n "${HEC_PID:-}" ]]; then
        kill "$HEC_PID" 2>/dev/null || true
        wait "$HEC_PID" 2>/dev/null || true
    fi
    cleanup_test_env
}

start_hec() {
    local mode="$1"
    HEC_LOG="$TEST_TMPDIR/hec.log"
    : >"$HEC_LOG"
    HEC_PORT=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1]); s.close()')
    python3 - "$HEC_PORT" "$HEC_LOG" "$mode" <<'PY' &
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

port = int(sys.argv[1])
log_path = sys.argv[2]
mode = sys.argv[3]

class Handler(BaseHTTPRequestHandler):
    def do_POST(self):
        length = int(self.headers.get("Content-Length", "0"))
        body = self.rfile.read(length)
        with open(log_path, "a", encoding="utf-8") as fh:
            auth = self.headers.get("Authorization", "")
            fh.write(f"Authorization: {auth}\n")
            fh.write(body.decode("utf-8", "replace") + "\n")
        if mode == "fail":
            payload = b'{"text":"Error","code":8}'
            status = 500
        else:
            payload = b'{"text":"Success","code":0}'
            status = 200
        self.send_response(status)
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)

    def log_message(self, fmt, *args):
        return

ThreadingHTTPServer(("127.0.0.1", port), Handler).serve_forever()
PY
    HEC_PID=$!
    for _ in $(seq 1 50); do
        python3 -c 'import socket,sys; s=socket.create_connection(("127.0.0.1", int(sys.argv[1])), 0.2); s.close()' "$HEC_PORT" && return
        sleep 0.05
    done
    die "HEC test server did not accept connections on $HEC_PORT"
}

@test "splunk: missing token is rejected before the container starts" {
    setup_container_env "echo should-not-run"
    run_conmon_expecting_failure \
        --log-driver splunk \
        --log-driver-opt splunk-url=http://127.0.0.1:9/services/collector/event
    assert_output_contains "missing splunk-token"
}

@test "splunk: stdout and stderr are delivered to the HEC endpoint" {
    setup_container_env "echo splunk-out; echo splunk-err >&2"
    start_hec ok
    use_splunk_token test-token
    run_conmon_with_default_args \
        --log-driver splunk \
        --log-driver-opt "splunk-url=http://127.0.0.1:${HEC_PORT}/services/collector/event" \
        --log-driver-opt splunk-source=conmon-test \
        --log-driver-opt splunk-sourcetype=conmon:line \
        --log-driver-opt splunk-index=main \
        --log-tag splunk-tag

    local log
    log=$(cat "$HEC_LOG")
    [[ "$log" == *"Authorization: Splunk test-token"* ]]
    [[ "$log" == *'"line":"splunk-out"'* ]]
    [[ "$log" == *'"source":"stdout"'* ]]
    [[ "$log" == *'"line":"splunk-err"'* ]]
    [[ "$log" == *'"source":"stderr"'* ]]
    [[ "$log" == *'"tag":"splunk-tag"'* ]]
    [[ "$log" == *'"source":"conmon-test"'* ]]
    [[ "$log" == *'"sourcetype":"conmon:line"'* ]]
    [[ "$log" == *'"index":"main"'* ]]
}

@test "splunk: a down collector does not stop the container" {
    setup_container_env "echo still-ran"
    local port
    port=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1]); s.close()')
    use_splunk_token test-token
    run_conmon_with_default_args \
        --log-driver splunk \
        --log-driver-opt "splunk-url=http://127.0.0.1:${port}/services/collector/event"
}

@test "splunk: non-blocking mode still delivers to the HEC endpoint" {
    setup_container_env "echo splunk-nb"
    start_hec ok
    use_splunk_token test-token
    run_conmon_with_default_args \
        --log-driver splunk \
        --log-mode non-blocking \
        --log-max-buffer-size 1m \
        --log-driver-opt "splunk-url=http://127.0.0.1:${HEC_PORT}/services/collector/event"

    local log
    log=$(cat "$HEC_LOG")
    [[ "$log" == *'"line":"splunk-nb"'* ]]
}

@test "splunk: HTTP 500 does not stop the container" {
    setup_container_env "echo still-ran"
    start_hec fail
    use_splunk_token test-token
    run_conmon_with_default_args \
        --log-driver splunk \
        --log-driver-opt "splunk-url=http://127.0.0.1:${HEC_PORT}/services/collector/event"
}

@test "splunk: token fd delivers the token and keeps it off procfs" {
    local token="hec-${RANDOM}-$$-procfs"
    setup_container_env "echo splunk-secret-line; sleep 30"
    start_hec ok
    export CONMON_LOG_PATH="$TEST_TMPDIR/conmon-secret.log"
    use_splunk_token "$token"
    start_conmon_with_default_args \
        --log-driver splunk \
        --log-driver-opt "splunk-url=http://127.0.0.1:${HEC_PORT}/services/collector/event"
    unset CONMON_LOG_PATH

    local log=""
    local _
    for _ in $(seq 1 50); do
        log=$(cat "$HEC_LOG" 2>/dev/null || true)
        [[ "$log" == *'"line":"splunk-secret-line"'* ]] && break
        sleep 0.05
    done
    [[ "$log" == *"Authorization: Splunk ${token}"* ]]
    [[ "$log" == *'"line":"splunk-secret-line"'* ]]

    if [[ ! -r /proc/self/cmdline ]]; then
        skip "procfs is not available"
    fi
    kill -0 "$CONMON_PID" || die "conmon $CONMON_PID exited before process inspection"

    python3 - "$CONMON_PID" "$token" "$CONTAINER_PIDFILE" "$TEST_TMPDIR/conmon-secret.log" <<'PY'
from pathlib import Path
import sys

conmon = int(sys.argv[1])
token = sys.argv[2].encode()
pidfile = Path(sys.argv[3])
debug_log = Path(sys.argv[4])

def assert_clean(pid):
    proc = Path(f"/proc/{pid}")
    cmdline = (proc / "cmdline").read_bytes()
    environ = (proc / "environ").read_bytes()
    if not cmdline:
        raise SystemExit(f"empty command line for pid {pid}")
    if token in cmdline or token in environ:
        raise SystemExit(f"credential exposed by pid {pid}")

assert_clean(conmon)
assert_clean(int(pidfile.read_text().strip()))
log = debug_log.read_bytes()
if not log:
    raise SystemExit("empty conmon debug log")
if token in log:
    raise SystemExit("credential exposed in debug log")
PY
}
