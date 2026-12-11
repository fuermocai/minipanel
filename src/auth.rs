//! Standalone administrator authentication for MiniPanel.
//!
//! Integration: `mod auth;` then merge `auth::router(auth_state)` into the
//! application router. Call `AuthState::new(pool, secure_cookie).await?` during
//! startup. Set `secure_cookie` to true when served over HTTPS. The first
//! administrator must be created through POST /api/auth/setup; there is no
//! built-in password. Setup is accepted only while no administrator exists.
//!
//! This module requires direct Cargo dependencies `argon2`, `rand`, and `sha2`.

use argon2::{
    password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use axum::{
    extract::State,
    http::{header, HeaderMap, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use rand::{rngs::OsRng as TokenRng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use std::{
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const COOKIE: &str = "minipanel_session";
const SESSION_SECONDS: i64 = 12 * 60 * 60;

#[derive(Clone)]
pub struct AuthState(Arc<AuthInner>);
struct AuthInner {
    db: SqlitePool,
    secure_cookie: bool,
}

impl AuthState {
    pub async fn new(db: SqlitePool, secure_cookie: bool) -> Result<Self, sqlx::Error> {
        sqlx::query("CREATE TABLE IF NOT EXISTS auth_admin (id INTEGER PRIMARY KEY CHECK(id=1), password_hash TEXT NOT NULL)").execute(&db).await?;
        sqlx::query("CREATE TABLE IF NOT EXISTS auth_sessions (token_hash TEXT PRIMARY KEY, expires_at INTEGER NOT NULL)").execute(&db).await?;
        Ok(Self(Arc::new(AuthInner { db, secure_cookie })))
    }
    pub fn database(&self) -> &SqlitePool {
        &self.0.db
    }
}

/// Authentication endpoints. Merge this router into the application's router.
pub fn router(state: AuthState) -> Router<()> {
    Router::new()
        .route("/api/auth/setup", post(setup))
        .route("/api/auth/login", post(login))
        .route("/api/auth/logout", post(logout))
        .route("/api/auth/session", get(session_status))
        .with_state(state)
}

#[derive(Deserialize)]
struct Credentials {
    password: String,
}
#[derive(Serialize)]
struct Status {
    authenticated: bool,
    setup_required: bool,
}

async fn setup(
    State(s): State<AuthState>,
    Json(input): Json<Credentials>,
) -> Result<Response, AuthError> {
    validate_password(&input.password)?;
    let salt = SaltString::generate(&mut OsRng);
    let hash = Argon2::default()
        .hash_password(input.password.as_bytes(), &salt)
        .map_err(|_| AuthError::Internal)?
        .to_string();
    let result = sqlx::query("INSERT OR IGNORE INTO auth_admin(id,password_hash) VALUES(1,?)")
        .bind(hash)
        .execute(&s.0.db)
        .await?;
    if result.rows_affected() == 0 {
        return Err(AuthError::Conflict);
    }
    issue_session(&s).await
}

async fn login(
    State(s): State<AuthState>,
    Json(input): Json<Credentials>,
) -> Result<Response, AuthError> {
    let hash: Option<String> =
        sqlx::query_scalar("SELECT password_hash FROM auth_admin WHERE id=1")
            .fetch_optional(&s.0.db)
            .await?;
    let Some(hash) = hash else {
        return Err(AuthError::SetupRequired);
    };
    let parsed = PasswordHash::new(&hash).map_err(|_| AuthError::Internal)?;
    if Argon2::default()
        .verify_password(input.password.as_bytes(), &parsed)
        .is_err()
    {
        return Err(AuthError::Unauthorized);
    }
    issue_session(&s).await
}

async fn logout(State(s): State<AuthState>, headers: HeaderMap) -> Result<Response, AuthError> {
    if let Some(token) = cookie_token(&headers) {
        sqlx::query("DELETE FROM auth_sessions WHERE token_hash=?")
            .bind(token_hash(&token))
            .execute(&s.0.db)
            .await?;
    }
    let mut response = Json(Status {
        authenticated: false,
        setup_required: false,
    })
    .into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        HeaderValue::from_str(&cookie_value("", &s, true)).map_err(|_| AuthError::Internal)?,
    );
    Ok(response)
}

async fn session_status(
    State(s): State<AuthState>,
    headers: HeaderMap,
) -> Result<Json<Status>, AuthError> {
    let setup_required = !sqlx::query_scalar::<_, i64>("SELECT 1 FROM auth_admin WHERE id=1")
        .fetch_optional(&s.0.db)
        .await?
        .is_some();
    Ok(Json(Status {
        authenticated: validate_headers(&s, &headers).await?,
        setup_required,
    }))
}

/// Axum middleware for protected routes: `.route_layer(middleware::from_fn_with_state(state.clone(), auth::require_auth))`.
pub async fn require_auth(
    State(s): State<AuthState>,
    request: axum::extract::Request,
    next: Next,
) -> Response {
    match validate_headers(&s, request.headers()).await {
        Ok(true) => next.run(request).await,
        _ => (StatusCode::UNAUTHORIZED, "authentication required").into_response(),
    }
}

/// Validate the session cookie for handlers that prefer an explicit check.
pub async fn is_authenticated(state: &AuthState, headers: &HeaderMap) -> Result<bool, sqlx::Error> {
    validate_headers(state, headers)
        .await
        .map_err(|_| sqlx::Error::Protocol("session validation failed".into()))
}

async fn validate_headers(s: &AuthState, headers: &HeaderMap) -> Result<bool, AuthError> {
    let Some(token) = cookie_token(headers) else {
        return Ok(false);
    };
    let now = unix_now();
    let result = sqlx::query("SELECT 1 FROM auth_sessions WHERE token_hash=? AND expires_at>? ")
        .bind(token_hash(&token))
        .bind(now)
        .fetch_optional(&s.0.db)
        .await?
        .is_some();
    if !result {
        sqlx::query("DELETE FROM auth_sessions WHERE expires_at<=?")
            .bind(now)
            .execute(&s.0.db)
            .await?;
    }
    Ok(result)
}

async fn issue_session(s: &AuthState) -> Result<Response, AuthError> {
    let mut bytes = [0u8; 32];
    TokenRng.fill_bytes(&mut bytes);
    let token = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let expires = unix_now().saturating_add(SESSION_SECONDS);
    sqlx::query("DELETE FROM auth_sessions WHERE expires_at<=?")
        .bind(unix_now())
        .execute(&s.0.db)
        .await?;
    sqlx::query("INSERT INTO auth_sessions(token_hash,expires_at) VALUES(?,?)")
        .bind(token_hash(&token))
        .bind(expires)
        .execute(&s.0.db)
        .await?;
    let mut response = Json(Status {
        authenticated: true,
        setup_required: false,
    })
    .into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        HeaderValue::from_str(&cookie_value(&token, s, false)).map_err(|_| AuthError::Internal)?,
    );
    Ok(response)
}

fn cookie_value(token: &str, s: &AuthState, clear: bool) -> String {
    let base = format!(
        "{COOKIE}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={}",
        if clear { 0 } else { SESSION_SECONDS }
    );
    if s.0.secure_cookie {
        format!("{base}; Secure")
    } else {
        base
    }
}
fn cookie_token(headers: &HeaderMap) -> Option<String> {
    headers
        .get(header::COOKIE)?
        .to_str()
        .ok()?
        .split(';')
        .find_map(|c| {
            let (name, value) = c.trim().split_once('=')?;
            (name == COOKIE && value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()))
                .then(|| value.to_owned())
        })
}
fn token_hash(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}
fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs()
        .min(i64::MAX as u64) as i64
}
fn validate_password(password: &str) -> Result<(), AuthError> {
    if !(12..=1024).contains(&password.len()) {
        return Err(AuthError::BadRequest);
    }
    Ok(())
}

enum AuthError {
    BadRequest,
    Conflict,
    SetupRequired,
    Unauthorized,
    Internal,
    Sql(sqlx::Error),
}
impl From<sqlx::Error> for AuthError {
    fn from(e: sqlx::Error) -> Self {
        Self::Sql(e)
    }
}
impl IntoResponse for AuthError {
    fn into_response(self) -> Response {
        let (code, message) = match self {
            Self::BadRequest => (StatusCode::BAD_REQUEST, "password must be 12 to 1024 bytes"),
            Self::Conflict => (StatusCode::CONFLICT, "administrator already configured"),
            Self::SetupRequired => (StatusCode::CONFLICT, "administrator setup required"),
            Self::Unauthorized => (StatusCode::UNAUTHORIZED, "invalid credentials"),
            Self::Internal => (StatusCode::INTERNAL_SERVER_ERROR, "authentication error"),
            Self::Sql(e) => {
                tracing::error!(error=%e, "auth database error");
                (StatusCode::INTERNAL_SERVER_ERROR, "authentication error")
            }
        };
        (code, message).into_response()
    }
}
