# PT Events operational justfile
# Standard single-box deployment behind Cloudflare Tunnel (systemd + Rust + SQLite)
#
# Quick reference:
#   First-time setup on a fresh Linux box:  just deploy
#   Pull, backup DB, rebuild & restart:     just update
#   Tail service logs:                      just logs

set shell := ["bash", "-euo", "pipefail", "-c"]

service_name := env_var_or_default("PT_EVENTS_SERVICE", "pt-events")
branch := env_var_or_default("PT_EVENTS_BRANCH", "master")
repo_dir := justfile_directory()

# Show available commands
default:
    @just --list

# First-time setup on a box: generate config + master key, build release binary, install & start systemd service
deploy: _check-deps _init-dirs _init-config build-release _install-service health
    #!/usr/bin/env bash
    set -euo pipefail
    bind_addr=$(awk -F'=' '/^[[:space:]]*bind_addr[[:space:]]*=/{sub(/#.*/,"",$2); gsub(/["[:space:]]/,"",$2); print $2; exit}' config.toml)
    port=$(awk -F'=' '/^[[:space:]]*port[[:space:]]*=/{sub(/#.*/,"",$2); gsub(/[^0-9]/,"",$2); print $2; exit}' config.toml)
    echo ""
    echo "================================================================"
    echo " PT Events deployed and running!"
    echo " Local origin (for Cloudflare Tunnel): http://${bind_addr:-127.0.0.1}:${port:-8085}"
    echo " Config file (chmod 600):              {{repo_dir}}/config.toml"
    echo " Service status / logs:                just status | just logs"
    echo " Future updates:                       just update"
    echo "================================================================"

# Pull latest code, safely back up SQLite DB, build release binary while live, atomically swap & restart
update: _check-deps
    #!/usr/bin/env bash
    set -euo pipefail
    echo "==> Fetching latest {{branch}}..."
    git fetch origin "{{branch}}"
    git pull --ff-only origin "{{branch}}"
    just backup
    just build-release
    echo "==> Restarting {{service_name}}..."
    sudo systemctl restart "{{service_name}}"
    just health
    echo "==> Update complete!"

# Build release binary and atomically install to bin/pt-events (safe while service is running)
build-release: _init-dirs
    #!/usr/bin/env bash
    set -euo pipefail
    echo "==> Building release binary (this keeps the running service uninterrupted)..."
    cargo build --release
    install -m 755 target/release/pt-events bin/pt-events.new
    mv -f bin/pt-events.new bin/pt-events
    echo "==> Installed bin/pt-events"

# Safe online SQLite backup into data/backups/ (keeps the 14 most recent backups)
backup: _init-dirs
    #!/usr/bin/env bash
    set -euo pipefail
    db_path=$(awk -F'=' '/^[[:space:]]*database_path[[:space:]]*=/{sub(/#.*/,"",$2); gsub(/["[:space:]]/,"",$2); print $2; exit}' config.toml 2>/dev/null || echo "./data/pt-events.db")
    if [ ! -f "$db_path" ]; then
        echo "==> No database found at $db_path yet; skipping backup."
        exit 0
    fi
    ts=$(date -u +"%Y%m%dT%H%M%SZ")
    out="data/backups/pt-events-${ts}.db"
    if command -v sqlite3 >/dev/null 2>&1; then
        sqlite3 "$db_path" ".timeout 5000" ".backup '$out'"
    else
        cp "$db_path" "$out"
    fi
    chmod 600 "$out"
    echo "==> SQLite backup saved to $out"
    ls -1t data/backups/pt-events-*.db 2>/dev/null | tail -n +15 | xargs -r rm -f

# Verify the running server responds OK on /health
health:
    #!/usr/bin/env bash
    set -euo pipefail
    bind_addr=$(awk -F'=' '/^[[:space:]]*bind_addr[[:space:]]*=/{sub(/#.*/,"",$2); gsub(/["[:space:]]/,"",$2); print $2; exit}' config.toml 2>/dev/null || echo "127.0.0.1")
    port=$(awk -F'=' '/^[[:space:]]*port[[:space:]]*=/{sub(/#.*/,"",$2); gsub(/[^0-9]/,"",$2); print $2; exit}' config.toml 2>/dev/null || echo "8085")
    [ "$bind_addr" = "0.0.0.0" ] && bind_addr="127.0.0.1"
    url="http://${bind_addr}:${port}/health"
    echo "==> Checking health at $url ..."
    for i in $(seq 1 15); do
        if curl -fsS --max-time 2 "$url" >/dev/null 2>&1; then
            echo "==> Health check PASSED ($url)"
            exit 0
        fi
        sleep 1
    done
    echo "ERROR: Health check failed at $url. Recent logs:" >&2
    sudo journalctl -u "{{service_name}}" -n 40 --no-pager >&2 || true
    exit 1

# Show systemd status and health
status:
    sudo systemctl status "{{service_name}}" --no-pager || true
    @just health

# Follow live systemd logs
logs:
    sudo journalctl -u "{{service_name}}" -f

# Restart the systemd service
restart:
    sudo systemctl restart "{{service_name}}"
    @just health

# Stop the systemd service
stop:
    sudo systemctl stop "{{service_name}}"

# Run locally in foreground for development
dev: _init-dirs _init-config
    RUST_LOG=info,pt_events=debug,sqlx=warn cargo run

# Run full Rust unit + integration test suite
test:
    cargo test

# Remove systemd service (preserves data/ and config.toml)
uninstall:
    sudo systemctl disable --now "{{service_name}}" || true
    sudo rm -f "/etc/systemd/system/{{service_name}}.service"
    sudo systemctl daemon-reload
    echo "==> Removed systemd service '{{service_name}}'. Your data/ and config.toml were preserved."

# --- Internal helpers ---

_check-deps:
    #!/usr/bin/env bash
    set -euo pipefail
    for cmd in cargo rustc git openssl curl; do
        if ! command -v "$cmd" >/dev/null 2>&1; then
            echo "ERROR: Required tool '$cmd' is not installed on PATH." >&2
            exit 1
        fi
    done

_init-dirs:
    mkdir -p data/uploads data/backups bin

_init-config:
    #!/usr/bin/env bash
    set -euo pipefail
    if [ ! -f config.toml ]; then
        cp config.example.toml config.toml
        key=$(openssl rand -hex 32)
        sed -i "s|master_key_hex = \"0000000000000000000000000000000000000000000000000000000000000000\"|master_key_hex = \"${key}\"|" config.toml
        chmod 600 config.toml
        echo "==> Created config.toml with a freshly generated 32-byte AES-256-GCM master key (chmod 600)."
        echo "    Review server.port, bootstrap.admin_torn_ids, and bootstrap.allowed_faction_ids in config.toml"
        echo "    (and run 'just restart' after editing config.toml)."
    else
        chmod 600 config.toml
        echo "==> Using existing config.toml"
    fi

_install-service:
    #!/usr/bin/env bash
    set -euo pipefail
    user_name=$(id -un)
    group_name=$(id -gn)
    tmp_unit=$(mktemp)
    sed -e "s|__USER__|${user_name}|g" \
        -e "s|__GROUP__|${group_name}|g" \
        -e "s|__WORKDIR__|{{repo_dir}}|g" \
        deploy/pt-events.service.tmpl > "$tmp_unit"
    sudo install -m 644 "$tmp_unit" "/etc/systemd/system/{{service_name}}.service"
    rm -f "$tmp_unit"
    sudo systemctl daemon-reload
    sudo systemctl enable "{{service_name}}"
    sudo systemctl restart "{{service_name}}"
    echo "==> Installed and started /etc/systemd/system/{{service_name}}.service"
