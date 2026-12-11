#!/usr/bin/env bash
set -Eeuo pipefail

readonly SERVICE_NAME="mini-panel"
readonly BIN_DEST="/usr/local/bin/mini-panel"
readonly CONFIG_DIR="/etc/mini-panel"
readonly DATA_DIR="/var/lib/mini-panel"
readonly UNIT_FILE="/etc/systemd/system/${SERVICE_NAME}.service"

usage() {
    cat <<'EOF'
Usage: sudo deploy/uninstall.sh [--purge-data]

Remove the MiniPanel systemd unit and executable. Configuration in
/etc/mini-panel and user data in /var/lib/mini-panel are retained by default.
--purge-data explicitly deletes /var/lib/mini-panel and all contents.
EOF
}

die() { printf 'uninstall.sh: %s\n' "$*" >&2; exit 1; }

purge_data=false
while (($#)); do
    case "$1" in
        --purge-data) purge_data=true; shift ;;
        -h|--help) usage; exit 0 ;;
        *) die "unknown option: $1 (use --help)" ;;
    esac
done

(( EUID == 0 )) || die "run with sudo or as root"
command -v systemctl >/dev/null || die "systemctl is required"

systemctl disable --now "$SERVICE_NAME" 2>/dev/null || true
rm -f -- "$UNIT_FILE" "$BIN_DEST"
systemctl daemon-reload
systemctl reset-failed "$SERVICE_NAME" 2>/dev/null || true

if [[ "$purge_data" == true && -e "$DATA_DIR" ]]; then
    [[ ! -L "$DATA_DIR" ]] || die "refusing to purge symlinked data directory: $DATA_DIR"
    resolved_data="$(realpath -e -- "$DATA_DIR")"
    [[ "$resolved_data" == "$DATA_DIR" ]] || die "refusing unexpected data path: $resolved_data"
    rm -rf -- "$DATA_DIR"
fi

printf 'Removed service and executable. Configuration and data were retained%s.\n' \
    "$( [[ "$purge_data" == true ]] && printf ' (data purge requested)' || true )"
