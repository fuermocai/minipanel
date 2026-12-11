# MiniPanel

MiniPanel is a lightweight Rust and Vue 3 Linux monitoring panel. Axum serves the API and embedded frontend; Tokio runs collection and alert jobs; SQLite stores snapshots, settings, and alert events.

## Implemented

- CPU, memory, load average, mount capacity and inode usage, network byte counters, disk read/write throughput, uptime, and kernel version.
- PSI CPU, memory, and I/O pressure when the kernel exposes `/proc/pressure`.
- SQLite history with a bounded retention count and a live snapshot feed at `/api/metrics/stream` (SSE).
- Disk usage, minimum free space (5 GiB default), and inode threshold alerts; configurable check interval and cooldown; persisted active alert state; recovery events; and SMTP email delivery over STARTTLS.
- REST endpoints: `/api/health`, `/api/metrics/current`, `/api/metrics/history`, `/api/metrics/stream`, `/api/alerts/config`, `/api/alerts/events`.
- Vue pages for monitoring and alert settings. Vite build output is embedded in the Rust binary. Historical snapshots are pruned hourly to a maximum of 20,000 rows; alert events are retained for 90 days.
- Argon2 administrator password, first-run setup, login/logout, and 12-hour opaque sessions stored as token hashes. Dashboard APIs require a session; `/api/health` and authentication endpoints remain public.

## Development

Requirements: Rust stable, Node.js/npm, and Linux for live `/proc` and `statvfs` metrics.

```sh
cd web
npm install
npm run dev
```

In a second terminal:

```sh
cargo run
```

Vite proxies `/api` to `localhost:8080`. The default database is `data/panel.db`. Configure the bind address and data directory with `MINIPANEL_ADDR` and `MINIPANEL_DATA`.

On first visit, set an administrator password of at least 12 characters. There is no built-in default password. Set `MINIPANEL_COOKIE_SECURE=true` when serving through HTTPS; leave it false only for trusted local HTTP access.

Production build:

```sh
cd web && npm run build
cd .. && cargo build --release
```

Build on or for the target Linux architecture and verify libc compatibility. The executable embeds the frontend; SQLite remains in the external data directory.

## Deployment

Build the release executable for the target Linux architecture. From the repository root, install it and the systemd unit as root (or with `sudo`):

```sh
sudo deploy/install.sh --bin target/release/mini-panel
sudo systemctl status mini-panel
```

The installer creates the system `minipanel` account if needed, installs the executable at `/usr/local/bin/mini-panel`, the unit at `/etc/systemd/system/mini-panel.service`, and the optional systemd environment file at `/etc/mini-panel/mini-panel.env`. SQLite data is stored in `/var/lib/mini-panel`, owned by the service account with mode `0700`. The service binds to `127.0.0.1:8080` by default. Edit the environment file to set `MINIPANEL_ADDR`, then run `sudo systemctl restart mini-panel`. The data path is fixed in the unit so systemd can restrict writes to the designated data directory.

Uninstall the service and executable while retaining configuration and data:

```sh
sudo deploy/uninstall.sh
```

To also permanently delete `/var/lib/mini-panel`, pass the explicit `--purge-data` option. The installer and uninstaller do not remove the `minipanel` system account or `/etc/mini-panel` configuration.

SMTP credentials are stored as JSON in the local SQLite database and are not encrypted at rest. The login API does not yet implement rate limiting; keep the service bound to localhost or behind a trusted HTTPS proxy.
