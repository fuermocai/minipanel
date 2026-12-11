mod auth;
use axum::{
    extract::State,
    http::{header, StatusCode},
    middleware,
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Response,
    },
    routing::get,
    Json, Router,
};
use chrono::{DateTime, Utc};
use rust_embed::RustEmbed;
use serde::{Deserialize, Serialize};
use sqlx::{
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
    SqlitePool,
};
use std::{convert::Infallible, net::SocketAddr, path::PathBuf, sync::Arc, time::Duration};
use tokio::sync::{watch, RwLock};
use tower_http::trace::TraceLayer;

#[derive(RustEmbed)]
#[folder = "web/dist/"]
struct WebAssets;

#[derive(Clone)]
struct AppState {
    db: SqlitePool,
    latest: watch::Receiver<MetricsSnapshot>,
    config: Arc<RwLock<AlertConfig>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct MetricsSnapshot {
    timestamp: DateTime<Utc>,
    hostname: String,
    kernel: String,
    uptime_seconds: u64,
    load: [f64; 3],
    cpu_percent: f64,
    memory_total: u64,
    memory_used: u64,
    psi_cpu: f64,
    psi_memory: f64,
    psi_io: f64,
    disks: Vec<DiskMetric>,
    networks: Vec<NetworkMetric>,
    disk_read_bytes: u64,
    disk_write_bytes: u64,
    #[serde(skip)]
    cpu_raw: String,
    #[serde(skip)]
    io_read_raw: u64,
    #[serde(skip)]
    io_write_raw: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct DiskMetric {
    mount: String,
    filesystem: String,
    total_bytes: u64,
    used_bytes: u64,
    available_bytes: u64,
    used_percent: f64,
    inode_total: u64,
    inode_used: u64,
    inode_used_percent: f64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct NetworkMetric {
    name: String,
    rx_bytes: u64,
    tx_bytes: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct AlertConfig {
    enabled: bool,
    disk_warning_percent: f64,
    disk_critical_percent: f64,
    #[serde(default = "default_inode_threshold")]
    inode_critical_percent: f64,
    #[serde(default = "default_free_space_gb")]
    free_space_critical_gb: f64,
    interval_seconds: u64,
    cooldown_minutes: u64,
    smtp_host: String,
    smtp_port: u16,
    smtp_username: String,
    smtp_password: String,
    mail_from: String,
    mail_to: String,
    notify_recovery: bool,
}
fn default_inode_threshold() -> f64 {
    90.0
}
fn default_free_space_gb() -> f64 {
    5.0
}
impl Default for AlertConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            disk_warning_percent: 80.0,
            disk_critical_percent: 90.0,
            inode_critical_percent: 90.0,
            free_space_critical_gb: 5.0,
            interval_seconds: 60,
            cooldown_minutes: 60,
            smtp_host: String::new(),
            smtp_port: 587,
            smtp_username: String::new(),
            smtp_password: String::new(),
            mail_from: String::new(),
            mail_to: String::new(),
            notify_recovery: true,
        }
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            std::env::var("RUST_LOG").unwrap_or_else(|_| "mini_panel=info,tower_http=info".into()),
        )
        .init();
    let data = std::env::var_os("MINIPANEL_DATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("data"));
    tokio::fs::create_dir_all(&data).await?;
    let options = SqliteConnectOptions::new()
        .filename(data.join("panel.db"))
        .create_if_missing(true)
        .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal)
        .foreign_keys(true);
    let db = SqlitePoolOptions::new()
        .max_connections(5)
        .connect_with(options)
        .await?;
    initialize(&db).await?;
    let config = Arc::new(RwLock::new(load_config(&db).await?));
    let initial = collect_metrics(None);
    let (tx, rx) = watch::channel(initial.clone());
    let state = AppState {
        db: db.clone(),
        latest: rx,
        config: config.clone(),
    };
    tokio::spawn(collector(tx, db.clone(), config));
    let secure_cookie = std::env::var("MINIPANEL_COOKIE_SECURE")
        .map(|v| v == "true")
        .unwrap_or(false);
    let auth_state = auth::AuthState::new(db, secure_cookie).await?;
    let protected = Router::new()
        .route("/api/metrics/current", get(current_metrics))
        .route("/api/metrics/history", get(history))
        .route("/api/metrics/stream", get(metrics_stream))
        .route("/api/alerts/config", get(get_config).put(put_config))
        .route("/api/alerts/events", get(events))
        .with_state(state)
        .route_layer(middleware::from_fn_with_state(
            auth_state.clone(),
            auth::require_auth,
        ));
    let app = Router::new()
        .route(
            "/api/health",
            get(|| async { Json(serde_json::json!({"status":"ok"})) }),
        )
        .merge(auth::router(auth_state))
        .merge(protected)
        .fallback(static_files)
        .layer(TraceLayer::new_for_http());
    let addr: SocketAddr = std::env::var("MINIPANEL_ADDR")
        .unwrap_or_else(|_| "127.0.0.1:8080".into())
        .parse()?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!(%addr, "MiniPanel listening");
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}

async fn initialize(db: &SqlitePool) -> anyhow::Result<()> {
    sqlx::query("CREATE TABLE IF NOT EXISTS metric_snapshots (id INTEGER PRIMARY KEY, ts TEXT NOT NULL, payload TEXT NOT NULL)").execute(db).await?;
    sqlx::query("CREATE INDEX IF NOT EXISTS idx_metrics_ts ON metric_snapshots(ts)")
        .execute(db)
        .await?;
    sqlx::query("CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL)")
        .execute(db)
        .await?;
    sqlx::query("CREATE TABLE IF NOT EXISTS alert_events (id INTEGER PRIMARY KEY, ts TEXT NOT NULL, mount TEXT NOT NULL, level TEXT NOT NULL, message TEXT NOT NULL)").execute(db).await?;
    sqlx::query("CREATE TABLE IF NOT EXISTS alert_states (mount TEXT PRIMARY KEY, level TEXT NOT NULL, updated_at TEXT NOT NULL, last_notified_at TEXT)").execute(db).await?;
    Ok(())
}
async fn load_config(db: &SqlitePool) -> anyhow::Result<AlertConfig> {
    if let Some(row) =
        sqlx::query_scalar::<_, String>("SELECT value FROM settings WHERE key='alert_config'")
            .fetch_optional(db)
            .await?
    {
        Ok(serde_json::from_str(&row)?)
    } else {
        Ok(AlertConfig::default())
    }
}
async fn current_metrics(State(s): State<AppState>) -> Json<MetricsSnapshot> {
    Json(s.latest.borrow().clone())
}
async fn metrics_stream(
    State(s): State<AppState>,
) -> Sse<impl futures_util::Stream<Item = Result<Event, Infallible>>> {
    let mut rx = s.latest.clone();
    let stream = async_stream::stream! {
        loop { if rx.changed().await.is_err() { break; } let snapshot = rx.borrow_and_update().clone();
            let event = Event::default().event("metrics").json_data(snapshot).unwrap_or_else(|_| Event::default().comment("serialization error"));
            yield Ok(event);
        }
    };
    Sse::new(stream).keep_alive(KeepAlive::default())
}
async fn history(State(s): State<AppState>) -> Result<Json<Vec<MetricsSnapshot>>, ApiError> {
    let rows = sqlx::query_scalar::<_, String>(
        "SELECT payload FROM metric_snapshots ORDER BY id DESC LIMIT 288",
    )
    .fetch_all(&s.db)
    .await?;
    Ok(Json(
        rows.into_iter()
            .rev()
            .filter_map(|v| serde_json::from_str(&v).ok())
            .collect(),
    ))
}
async fn get_config(State(s): State<AppState>) -> Json<AlertConfig> {
    Json(s.config.read().await.clone())
}
async fn put_config(
    State(s): State<AppState>,
    Json(c): Json<AlertConfig>,
) -> Result<Json<AlertConfig>, ApiError> {
    if c.disk_warning_percent < 0.0
        || c.disk_warning_percent >= 100.0
        || c.disk_critical_percent <= 0.0
        || c.disk_critical_percent > 100.0
        || c.inode_critical_percent <= 0.0
        || c.inode_critical_percent > 100.0
        || c.free_space_critical_gb < 0.0
        || c.disk_warning_percent >= c.disk_critical_percent
        || !(5..=3600).contains(&c.interval_seconds)
    {
        return Err(ApiError(anyhow::anyhow!("invalid threshold or interval")));
    }
    let value = serde_json::to_string(&c)?;
    sqlx::query("INSERT INTO settings(key,value) VALUES('alert_config',?) ON CONFLICT(key) DO UPDATE SET value=excluded.value").bind(value).execute(&s.db).await?;
    *s.config.write().await = c.clone();
    Ok(Json(c))
}
#[derive(Serialize)]
struct AlertEvent {
    id: i64,
    ts: String,
    mount: String,
    level: String,
    message: String,
}
async fn events(State(s): State<AppState>) -> Result<Json<Vec<AlertEvent>>, ApiError> {
    let rows = sqlx::query_as::<_, (i64, String, String, String, String)>(
        "SELECT id,ts,mount,level,message FROM alert_events ORDER BY id DESC LIMIT 100",
    )
    .fetch_all(&s.db)
    .await?;
    Ok(Json(
        rows.into_iter()
            .map(|(id, ts, mount, level, message)| AlertEvent {
                id,
                ts,
                mount,
                level,
                message,
            })
            .collect(),
    ))
}
async fn collector(
    tx: watch::Sender<MetricsSnapshot>,
    db: SqlitePool,
    config: Arc<RwLock<AlertConfig>>,
) {
    let mut previous = None;
    let mut last_alert = std::collections::HashMap::<String, DateTime<Utc>>::new();
    let mut active = std::collections::HashMap::<String, String>::new();
    if let Ok(rows) = sqlx::query_as::<_, (String, String, String, Option<String>)>(
        "SELECT mount,level,updated_at,last_notified_at FROM alert_states",
    )
    .fetch_all(&db)
    .await
    {
        for (mount, level, _, last) in rows {
            active.insert(mount.clone(), level);
            if let Some(ts) = last
                .and_then(|v| DateTime::parse_from_rfc3339(&v).ok())
                .map(|v| v.with_timezone(&Utc))
            {
                last_alert.insert(mount, ts);
            }
        }
    }
    let mut last_check = tokio::time::Instant::now() - Duration::from_secs(3600);
    let mut last_cleanup = tokio::time::Instant::now();
    let mut interval = tokio::time::interval(Duration::from_secs(5));
    loop {
        interval.tick().await;
        let snap = tokio::task::spawn_blocking({
            let prev = previous.clone();
            move || collect_metrics(prev)
        })
        .await
        .unwrap_or_else(|_| collect_metrics(None));
        previous = Some(snap.clone());
        let _ = tx.send(snap.clone());
        if let Ok(payload) = serde_json::to_string(&snap) {
            let _ = sqlx::query("INSERT INTO metric_snapshots(ts,payload) VALUES(?,?)")
                .bind(snap.timestamp.to_rfc3339())
                .bind(payload)
                .execute(&db)
                .await;
        }
        let cfg = config.read().await.clone();
        if cfg.enabled && last_check.elapsed() >= Duration::from_secs(cfg.interval_seconds) {
            last_check = tokio::time::Instant::now();
            let mut seen = std::collections::HashSet::new();
            for disk in &snap.disks {
                let key = disk.mount.clone();
                seen.insert(key.clone());
                let (level, reason) = if disk.used_percent >= cfg.disk_critical_percent {
                    (
                        Some("critical"),
                        format!("disk usage {:.1}%", disk.used_percent),
                    )
                } else if (disk.available_bytes as f64)
                    < cfg.free_space_critical_gb * 1024.0 * 1024.0 * 1024.0
                {
                    (
                        Some("critical"),
                        format!(
                            "free space {:.2} GiB",
                            disk.available_bytes as f64 / 1024.0 / 1024.0 / 1024.0
                        ),
                    )
                } else if disk.inode_used_percent >= cfg.inode_critical_percent {
                    (
                        Some("critical"),
                        format!("inode usage {:.1}%", disk.inode_used_percent),
                    )
                } else if disk.used_percent >= cfg.disk_warning_percent {
                    (
                        Some("warning"),
                        format!("disk usage {:.1}%", disk.used_percent),
                    )
                } else {
                    (None, String::new())
                };
                if let Some(level) = level {
                    let changed = active.get(&key).map(|v| v != level).unwrap_or(true);
                    let due = last_alert
                        .get(&key)
                        .map(|t| {
                            Utc::now().signed_duration_since(*t).num_minutes()
                                >= cfg.cooldown_minutes as i64
                        })
                        .unwrap_or(true);
                    if changed || due {
                        let message = format!("{}: {}", key, reason);
                        record_event(&db, &key, level, &message).await;
                        send_mail(
                            cfg.clone(),
                            format!("MiniPanel {level}: {key}"),
                            message.clone(),
                        )
                        .await;
                        last_alert.insert(key.clone(), Utc::now());
                    }
                    active.insert(key, level.to_string());
                    let _=sqlx::query("INSERT INTO alert_states(mount,level,updated_at,last_notified_at) VALUES(?,?,?,?) ON CONFLICT(mount) DO UPDATE SET level=excluded.level,updated_at=excluded.updated_at,last_notified_at=excluded.last_notified_at").bind(&disk.mount).bind(level).bind(Utc::now().to_rfc3339()).bind(last_alert.get(&disk.mount).map(|t|t.to_rfc3339())).execute(&db).await;
                } else if let Some(old) = active.remove(&key) {
                    let _ = sqlx::query("DELETE FROM alert_states WHERE mount=?")
                        .bind(&key)
                        .execute(&db)
                        .await;
                    if cfg.notify_recovery {
                        let message = format!("{} recovered (previous level: {})", key, old);
                        record_event(&db, &key, "recovery", &message).await;
                        send_mail(cfg.clone(), format!("MiniPanel recovered: {key}"), message)
                            .await;
                    }
                }
            }
            let vanished: Vec<String> = active
                .keys()
                .filter(|k| !seen.contains(*k))
                .cloned()
                .collect();
            for key in vanished {
                let old = active.remove(&key).unwrap_or_default();
                let _ = sqlx::query("DELETE FROM alert_states WHERE mount=?")
                    .bind(&key)
                    .execute(&db)
                    .await;
                if cfg.notify_recovery {
                    let message = format!(
                        "{} mount is no longer present (previous level: {})",
                        key, old
                    );
                    record_event(&db, &key, "recovery", &message).await;
                    send_mail(cfg.clone(), format!("MiniPanel recovered: {key}"), message).await;
                }
            }
        }
        if last_cleanup.elapsed() >= Duration::from_secs(3600) {
            let _=sqlx::query("DELETE FROM metric_snapshots WHERE id NOT IN (SELECT id FROM metric_snapshots ORDER BY id DESC LIMIT 20000)").execute(&db).await;
            let _ = sqlx::query("DELETE FROM alert_events WHERE ts < ?")
                .bind((Utc::now() - chrono::Duration::days(90)).to_rfc3339())
                .execute(&db)
                .await;
            last_cleanup = tokio::time::Instant::now();
        }
    }
}

async fn record_event(db: &SqlitePool, mount: &str, level: &str, message: &str) {
    let _ = sqlx::query("INSERT INTO alert_events(ts,mount,level,message) VALUES(?,?,?,?)")
        .bind(Utc::now().to_rfc3339())
        .bind(mount)
        .bind(level)
        .bind(message)
        .execute(db)
        .await;
}
async fn send_mail(config: AlertConfig, subject: String, body: String) {
    if config.smtp_host.is_empty() || config.mail_from.is_empty() || config.mail_to.is_empty() {
        return;
    }
    tokio::spawn(async move {
        let result = tokio::task::spawn_blocking(move || {
            use lettre::{
                transport::smtp::authentication::Credentials, Message, SmtpTransport, Transport,
            };
            let email = Message::builder()
                .from(config.mail_from.parse()?)
                .to(config.mail_to.parse()?)
                .subject(subject)
                .body(body)?;
            let mailer = SmtpTransport::relay(&config.smtp_host)?
                .port(config.smtp_port)
                .timeout(Some(Duration::from_secs(20)))
                .credentials(Credentials::new(config.smtp_username, config.smtp_password))
                .build();
            mailer.send(&email)?;
            anyhow::Ok(())
        })
        .await;
        match result {
            Ok(Ok(())) => tracing::info!("alert email sent"),
            Ok(Err(e)) => tracing::warn!(error=%e,"failed to send alert email"),
            Err(e) => tracing::warn!(error=%e,"email worker failed"),
        }
    });
}

fn collect_metrics(previous: Option<MetricsSnapshot>) -> MetricsSnapshot {
    let read = |p: &str| std::fs::read_to_string(p).unwrap_or_default();
    let load: Vec<f64> = read("/proc/loadavg")
        .split_whitespace()
        .take(3)
        .filter_map(|v| v.parse().ok())
        .collect();
    let mem = read("/proc/meminfo");
    let memval = |key: &str| {
        mem.lines()
            .find(|l| l.starts_with(key))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0)
            * 1024
    };
    let total = memval("MemTotal:");
    let available = memval("MemAvailable:");
    let stat = read("/proc/stat");
    let cpu = stat.lines().find(|l| l.starts_with("cpu ")).unwrap_or("");
    let nums: Vec<u64> = cpu
        .split_whitespace()
        .skip(1)
        .filter_map(|v| v.parse().ok())
        .collect();
    let idle = nums.get(3).copied().unwrap_or(0) + nums.get(4).copied().unwrap_or(0);
    let total_cpu: u64 = nums.iter().sum();
    let cpu_percent = previous
        .as_ref()
        .and_then(|p| {
            let old: Vec<u64> = p
                .cpu_raw
                .split(',')
                .filter_map(|x| x.parse().ok())
                .collect();
            let oi = old.get(3).copied().unwrap_or(0) + old.get(4).copied().unwrap_or(0);
            let ot: u64 = old.iter().sum();
            let dt = total_cpu.saturating_sub(ot);
            (dt > 0).then(|| {
                (100.0 * (dt - idle.saturating_sub(oi)) as f64 / dt as f64).clamp(0., 100.)
            })
        })
        .unwrap_or(0.);
    let networks = read("/proc/net/dev")
        .lines()
        .skip(2)
        .filter_map(|l| {
            let (n, d) = l.split_once(':')?;
            let v: Vec<u64> = d
                .split_whitespace()
                .filter_map(|x| x.parse().ok())
                .collect();
            Some(NetworkMetric {
                name: n.trim().into(),
                rx_bytes: *v.first()?,
                tx_bytes: *v.get(8)?,
            })
        })
        .collect();
    let uptime = read("/proc/uptime")
        .split_whitespace()
        .next()
        .and_then(|x| x.parse::<f64>().ok())
        .unwrap_or(0.) as u64;
    let io = read("/proc/diskstats");
    let (read_sectors, write_sectors) = io
        .lines()
        .filter_map(|l| {
            let p: Vec<u64> = l
                .split_whitespace()
                .skip(3)
                .filter_map(|v| v.parse().ok())
                .collect();
            Some((*p.get(2)?, *p.get(6)?))
        })
        .fold((0u64, 0u64), |(r, w), (a, b)| {
            (r.saturating_add(a), w.saturating_add(b))
        });
    let io_read_raw = read_sectors.saturating_mul(512);
    let io_write_raw = write_sectors.saturating_mul(512);
    let (disk_read_bytes, disk_write_bytes) = previous
        .as_ref()
        .map(|p| {
            (
                io_read_raw.saturating_sub(p.io_read_raw) / 5,
                io_write_raw.saturating_sub(p.io_write_raw) / 5,
            )
        })
        .unwrap_or_default();
    let psi = |path: &str| {
        read(path)
            .lines()
            .find(|l| l.starts_with("some "))
            .and_then(|l| {
                l.split_whitespace()
                    .find_map(|v| v.strip_prefix("avg10=")?.parse::<f64>().ok())
            })
            .unwrap_or(0.)
    };
    let disks = collect_disks();
    let hostname = read("/etc/hostname").trim().to_string();
    let kernel = read("/proc/sys/kernel/osrelease").trim().to_string();
    MetricsSnapshot {
        timestamp: Utc::now(),
        hostname,
        kernel,
        uptime_seconds: uptime,
        load: [
            *load.first().unwrap_or(&0.),
            *load.get(1).unwrap_or(&0.),
            *load.get(2).unwrap_or(&0.),
        ],
        cpu_percent,
        memory_total: total,
        memory_used: total.saturating_sub(available),
        psi_cpu: psi("/proc/pressure/cpu"),
        psi_memory: psi("/proc/pressure/memory"),
        psi_io: psi("/proc/pressure/io"),
        disks,
        networks,
        disk_read_bytes,
        disk_write_bytes,
        cpu_raw: nums
            .iter()
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .join(","),
        io_read_raw,
        io_write_raw,
    }
}

fn collect_disks() -> Vec<DiskMetric> {
    std::fs::read_to_string("/proc/self/mounts")
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let p: Vec<&str> = l.split_whitespace().collect();
            if p.len() < 3
                || !p[1].starts_with('/')
                || [
                    "proc", "sysfs", "devtmpfs", "tmpfs", "cgroup", "cgroup2", "overlay",
                    "squashfs",
                ]
                .contains(&p[2])
            {
                return None;
            }
            let path = std::ffi::CString::new(p[1]).ok()?;
            let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
            if unsafe { libc::statvfs(path.as_ptr(), &mut st) } != 0 {
                return None;
            }
            let unit = st.f_frsize as u64;
            let total = st.f_blocks as u64 * unit;
            let avail = st.f_bavail as u64 * unit;
            let used = total.saturating_sub(st.f_bfree as u64 * unit);
            let inode_total = st.f_files as u64;
            let inode_used = inode_total.saturating_sub(st.f_ffree as u64);
            Some(DiskMetric {
                mount: p[1].into(),
                filesystem: p[2].into(),
                total_bytes: total,
                used_bytes: used,
                available_bytes: avail,
                used_percent: if total > 0 {
                    used as f64 * 100. / total as f64
                } else {
                    0.
                },
                inode_total,
                inode_used,
                inode_used_percent: if inode_total > 0 {
                    inode_used as f64 * 100. / inode_total as f64
                } else {
                    0.
                },
            })
        })
        .collect()
}

async fn static_files(uri: axum::http::Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };
    if let Some(file) = WebAssets::get(path) {
        let mime = match path.rsplit('.').next().unwrap_or("") {
            "html" => "text/html",
            "js" => "text/javascript",
            "css" => "text/css",
            "svg" => "image/svg+xml",
            "json" => "application/json",
            _ => "application/octet-stream",
        };
        ([(header::CONTENT_TYPE, mime)], file.data).into_response()
    } else if let Some(file) = WebAssets::get("index.html") {
        (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/html")],
            file.data,
        )
            .into_response()
    } else {
        (
            StatusCode::NOT_FOUND,
            "Build the Vue app with `npm run build` in web/ first",
        )
            .into_response()
    }
}
#[derive(Debug)]
struct ApiError(anyhow::Error);
impl From<sqlx::Error> for ApiError {
    fn from(e: sqlx::Error) -> Self {
        Self(e.into())
    }
}
impl From<serde_json::Error> for ApiError {
    fn from(e: serde_json::Error) -> Self {
        Self(e.into())
    }
}
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"error":self.0.to_string()})),
        )
            .into_response()
    }
}
