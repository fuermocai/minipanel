#!/usr/bin/env bash
set -Eeuo pipefail

readonly SERVICE_NAME="mini-panel"
readonly BIN_DEST="/usr/local/bin/mini-panel"
readonly CONFIG_DIR="/etc/mini-panel"
readonly CONFIG_FILE="${CONFIG_DIR}/mini-panel.env"
readonly DATA_DIR="/var/lib/mini-panel"
readonly UNIT_FILE="/etc/systemd/system/${SERVICE_NAME}.service"
SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)"

usage() {
    cat <<'EOF'
Usage: sudo deploy/install.sh [--bin PATH]

Install a previously built Linux executable and systemd unit.
Defaults: binary /usr/local/bin/mini-panel, config /etc/mini-panel/mini-panel.env,
          writable application data /var/lib/mini-panel.
EOF
}

die() { printf 'install.sh: %s\n' "$*" >&2; exit 1; }

source_bin=""
while (($#)); do
    case "$1" in
        --bin)
            (($# >= 2)) || die "--bin requires a path"
            source_bin="$2"
            shift 2
            ;;
        -h|--help) usage; exit 0 ;;
        *) die "unknown option: $1 (use --help)" ;;
    esac
done

(( EUID == 0 )) || die "run with sudo or as root"
[[ -n "$source_bin" ]] || die "provide the built executable with --bin PATH"
[[ -f "$source_bin" && -x "$source_bin" ]] || die "not an executable file: $source_bin"
[[ -f "${SCRIPT_DIR}/${SERVICE_NAME}.service" ]] || die "service unit is missing"
command -v systemctl >/dev/null || die "systemctl is required"

if ! getent passwd minipanel >/dev/null; then
    useradd --system --home-dir "$DATA_DIR" --no-create-home --shell /usr/sbin/nologin minipanel
fi
getent group minipanel >/dev/null || groupadd --system minipanel
usermod --gid minipanel minipanel

install -d -o root -g root -m 0755 "$(dirname -- "$BIN_DEST")" "$CONFIG_DIR"
install -d -o minipanel -g minipanel -m 0700 "$DATA_DIR"
install -o root -g root -m 0755 "$source_bin" "${BIN_DEST}.new"
mv -f -- "${BIN_DEST}.new" "$BIN_DEST"
install -o root -g root -m 0644 "${SCRIPT_DIR}/${SERVICE_NAME}.service" "$UNIT_FILE"

if [[ ! -e "$CONFIG_FILE" ]]; then
    cat >"$CONFIG_FILE" <<EOF
# systemd EnvironmentFile syntax. Uncomment and edit as needed.
# MINIPANEL_ADDR=127.0.0.1:8080
EOF
fi
chmod 0600 "$CONFIG_FILE"
chown root:root "$CONFIG_FILE"

systemctl daemon-reload
systemctl enable --now "$SERVICE_NAME"
printf 'Installed %s. Check status with: systemctl status %s\n' "$BIN_DEST" "$SERVICE_NAME"
