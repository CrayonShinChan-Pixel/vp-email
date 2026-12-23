//! 冰美式邮箱系统后端：REST API + SMTP 入站收信 + 直连 MX 发信（DKIM 签名）。
//! 域名/账号自助管理，SQLite 存储。IMAP 未实现（见 README）。
use axum::{
    extract::{Path, Query, Request, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use argon2::{PasswordHash, PasswordHasher, PasswordVerifier};
use chrono::Utc;
use pkcs8::{DecodePrivateKey, EncodePrivateKey, EncodePublicKey, LineEnding};
use rsa::{Pkcs1v15Sign, RsaPrivateKey, RsaPublicKey};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tower_http::cors::{AllowHeaders, AllowMethods, AllowOrigin, CorsLayer};

type Db = Arc<Mutex<Connection>>;
type ApiErr = (StatusCode, Json<serde_json::Value>);
fn err(code: StatusCode, msg: &str) -> ApiErr {
    (code, Json(serde_json::json!({"error": msg})))
}
fn mail_hostname() -> String {
    std::env::var("MAIL_HOSTNAME").unwrap_or_else(|_| "mail.localhost".into())
}

// ---------- 数据模型 ----------
#[derive(Serialize, Deserialize, Clone)]
struct Email {
    id: String,
    account_id: String,
    folder: String,
    from_name: String,
    from_addr: String,
    to_addr: String,
    subject: String,
    body: String,
    html_body: String,
    attachments: serde_json::Value,
    snippet: String,
    is_read: bool,
    is_starred: bool,
    labels: Vec<String>,
    delivery_status: String, // received|sent|draft|failed
    delivery_error: String,
    created_at: String,
}
#[derive(Serialize)]
struct FolderInfo { key: String, name: String, count: i64, unread: i64 }
#[derive(Serialize)]
struct LabelInfo { key: String, name: String, color: String, count: i64 }
#[derive(Serialize, Clone)]
struct Domain {
    id: String,
    name: String,
    dkim_selector: String,
    dkim_public_key: String, // base64 DER, 放进 TXT 记录 p=
    created_at: String,
    records: Vec<DnsRecord>,
}
#[derive(Serialize, Clone)]
struct DnsRecord {
    #[serde(rename = "type")]
    rtype: String,
    host: String,
    value: String,
    priority: Option<u16>,
    purpose: String,
}
#[derive(Serialize, Clone)]
struct Account {
    id: String,
    domain_id: Option<String>,
    address: String,
    is_demo: bool,
    created_at: String,
    kind: String, // local|external
    provider: String, // outlook|gmail|qq|163|custom|'' (本地)
    imap_host: String,
    imap_port: u16,
    imap_ssl: bool,
    smtp_host: String,
    smtp_port: u16,
    smtp_security: String, // ssl|starttls|none
    last_sync_at: String,
    last_sync_error: String,
    auth_type: String, // password|oauth
}

#[derive(Deserialize, Default)]
struct ListQuery {
    account_id: Option<String>,
    folder: Option<String>,
    label: Option<String>,
    starred: Option<bool>,
    unread: Option<bool>,
    q: Option<String>,
}
#[derive(Deserialize, Default)]
struct AccountQuery { account_id: Option<String> }
#[derive(Deserialize)]
struct ComposeReq {
    from_account_id: Option<String>,
    to_addr: String,
    subject: String,
    body: String,
    #[serde(default)]
    draft: bool,
}
#[derive(Deserialize, Default)]
struct PatchReq { is_read: Option<bool>, is_starred: Option<bool>, folder: Option<String> }
#[derive(Deserialize)]
struct CreateDomainReq { name: String }
#[derive(Deserialize)]
struct CreateAccountReq { domain_id: String, local_part: String, password: String }
#[derive(Deserialize)]
struct LoginReq { username: String, password: String }
#[derive(Deserialize)]
struct ChangePasswordReq { old_password: String, new_password: String }

const COLS: &str = "id,account_id,folder,from_name,from_addr,to_addr,subject,body,html_body,attachments,snippet,is_read,is_starred,labels,delivery_status,delivery_error,created_at";
fn row_to_email(r: &rusqlite::Row) -> rusqlite::Result<Email> {
    let labels: String = r.get(13)?;
    let att: String = r.get(9)?;
    Ok(Email {
        id: r.get(0)?, account_id: r.get(1)?, folder: r.get(2)?, from_name: r.get(3)?,
        from_addr: r.get(4)?, to_addr: r.get(5)?, subject: r.get(6)?, body: r.get(7)?,
        html_body: r.get(8)?, attachments: serde_json::from_str(&att).unwrap_or(serde_json::json!([])),
        snippet: r.get(10)?, is_read: r.get::<_, i64>(11)? != 0, is_starred: r.get::<_, i64>(12)? != 0,
        labels: serde_json::from_str(&labels).unwrap_or_default(),
        delivery_status: r.get(14)?, delivery_error: r.get(15)?, created_at: r.get(16)?,
    })
}
fn insert_email(conn: &Connection, e: &Email) {
    conn.execute(
        &format!("INSERT INTO emails({COLS}) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)"),
        params![e.id, e.account_id, e.folder, e.from_name, e.from_addr, e.to_addr, e.subject, e.body,
                e.html_body, e.attachments.to_string(), e.snippet, e.is_read as i64, e.is_starred as i64,
                serde_json::to_string(&e.labels).unwrap(), e.delivery_status, e.delivery_error, e.created_at],
    ).unwrap();
}

// ---------- DB 初始化 / 迁移 ----------
fn column_exists(conn: &Connection, table: &str, col: &str) -> bool {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})")).unwrap();
    let rows = stmt.query_map([], |r| r.get::<_, String>(1)).unwrap();
    let found = rows.filter_map(|r| r.ok()).any(|c| c == col);
    found
}
fn init_db(conn: &Connection) {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS domains(
            id TEXT PRIMARY KEY, name TEXT UNIQUE NOT NULL, dkim_selector TEXT NOT NULL,
            dkim_private_key TEXT NOT NULL, dkim_public_key TEXT NOT NULL, created_at TEXT);
         CREATE TABLE IF NOT EXISTS accounts(
            id TEXT PRIMARY KEY, domain_id TEXT, address TEXT UNIQUE NOT NULL,
            password_hash TEXT NOT NULL DEFAULT '', is_demo INTEGER DEFAULT 0, created_at TEXT);
         CREATE TABLE IF NOT EXISTS emails(
            id TEXT PRIMARY KEY, account_id TEXT NOT NULL DEFAULT '', folder TEXT NOT NULL,
            from_name TEXT, from_addr TEXT, to_addr TEXT, subject TEXT, body TEXT,
            html_body TEXT DEFAULT '', attachments TEXT DEFAULT '[]', snippet TEXT,
            is_read INTEGER DEFAULT 0, is_starred INTEGER DEFAULT 0,
            labels TEXT DEFAULT '[]', delivery_status TEXT DEFAULT 'received',
            delivery_error TEXT DEFAULT '', created_at TEXT);
         CREATE TABLE IF NOT EXISTS labels(key TEXT PRIMARY KEY, name TEXT, color TEXT);",
    ).unwrap();
    // 旧库迁移：补新列
    for (col, def) in [
        ("account_id", "TEXT NOT NULL DEFAULT ''"), ("html_body", "TEXT DEFAULT ''"),
        ("attachments", "TEXT DEFAULT '[]'"), ("delivery_status", "TEXT DEFAULT 'received'"),
        ("delivery_error", "TEXT DEFAULT ''"),
    ] {
        if !column_exists(conn, "emails", col) {
            conn.execute_batch(&format!("ALTER TABLE emails ADD COLUMN {col} {def}")).unwrap();
        }
    }
    // 外部邮箱接入：accounts 扩展列 + emails 去重列
    for (col, def) in [
        ("kind", "TEXT NOT NULL DEFAULT 'local'"), ("provider", "TEXT NOT NULL DEFAULT ''"),
        ("imap_host", "TEXT NOT NULL DEFAULT ''"), ("imap_port", "INTEGER NOT NULL DEFAULT 993"),
        ("imap_ssl", "INTEGER NOT NULL DEFAULT 1"),
        ("smtp_host", "TEXT NOT NULL DEFAULT ''"), ("smtp_port", "INTEGER NOT NULL DEFAULT 465"),
        ("smtp_security", "TEXT NOT NULL DEFAULT 'ssl'"),
        ("ext_username", "TEXT NOT NULL DEFAULT ''"), ("ext_password_enc", "TEXT NOT NULL DEFAULT ''"),
        ("last_sync_at", "TEXT NOT NULL DEFAULT ''"), ("last_sync_error", "TEXT NOT NULL DEFAULT ''"),
    ] {
        if !column_exists(conn, "accounts", col) {
            conn.execute_batch(&format!("ALTER TABLE accounts ADD COLUMN {col} {def}")).unwrap();
        }
    }
    // OAuth 接入：accounts 扩展列 + state 存储（防 CSRF，含 PKCE verifier）
    for (col, def) in [
        ("auth_type", "TEXT NOT NULL DEFAULT 'password'"),
        ("oauth_access_token_enc", "TEXT NOT NULL DEFAULT ''"),
        ("oauth_refresh_token_enc", "TEXT NOT NULL DEFAULT ''"),
        ("oauth_expires_at", "INTEGER NOT NULL DEFAULT 0"),
    ] {
        if !column_exists(conn, "accounts", col) {
            conn.execute_batch(&format!("ALTER TABLE accounts ADD COLUMN {col} {def}")).unwrap();
        }
    }
    // 系统登录：管理员账号（argon2 哈希）+ 服务端 session（只存 token 的 SHA-256）
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS admin_users(
            username TEXT PRIMARY KEY, password_hash TEXT NOT NULL, created_at TEXT);
         CREATE TABLE IF NOT EXISTS sessions(
            token_hash TEXT PRIMARY KEY, username TEXT NOT NULL,
            expires_at INTEGER NOT NULL, created_at INTEGER NOT NULL);",
    ).unwrap();
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS oauth_states(
            state TEXT PRIMARY KEY, provider TEXT NOT NULL,
            code_verifier TEXT NOT NULL, created_at INTEGER NOT NULL);",
    ).unwrap();
    for (col, def) in [("message_id", "TEXT NOT NULL DEFAULT ''"), ("ext_uid", "TEXT NOT NULL DEFAULT ''")] {
        if !column_exists(conn, "emails", col) {
            conn.execute_batch(&format!("ALTER TABLE emails ADD COLUMN {col} {def}")).unwrap();
        }
    }
    for (k, n, c) in [("personal","个人","#22c55e"),("spam","垃圾邮件","#ef4444"),("work","工作","#3b82f6"),("archived","已存档","#6b7280"),("important","重要","#f97316")] {
        conn.execute("INSERT OR IGNORE INTO labels VALUES(?1,?2,?3)", params![k, n, c]).unwrap();
    }
    // 演示账号：旧种子数据归到它名下，可在界面删除账号连同其邮件
    let demo_id = "demo-account";
    conn.execute(
        "INSERT OR IGNORE INTO accounts(id,domain_id,address,password_hash,is_demo,created_at) VALUES(?1,NULL,'vip18@seemail.example','',1,?2)",
        params![demo_id, Utc::now().to_rfc3339()],
    ).unwrap();
    conn.execute("UPDATE emails SET account_id=?1 WHERE account_id=''", params![demo_id]).unwrap();
    let count: i64 = conn.query_row("SELECT COUNT(*) FROM emails", [], |r| r.get(0)).unwrap();
    if count > 0 { return; }
    let seeds: Vec<(&str,&str,&str,&str,&str,&str,bool,bool,&str,&str)> = vec![
        ("inbox","GitHub","notifications@github.com","vip18@seemail.example","[parker/mail-system] CI 构建通过","你推送的提交已通过全部检查。\n\n- frontend build: success\n- backend cargo check: success\n\n查看详情请打开仓库的 Actions 页面。",false,true,"[\"work\",\"important\"]","2026-12-23T09:12:00+08:00"),
        ("inbox","LowEndTalk","noreply@lowendtalk.com","vip18@seemail.example","你关注的帖子有新回复","ServaRica FAT 8 的帖子有了新的回复，优惠截止到 12 月 27 日上午 9 点（北京时间），续费同价。",false,false,"[\"personal\"]","2026-12-23T08:05:00+08:00"),
        ("inbox","vps.town","support@vps.town","vip18@seemail.example","工单回复：CPU 配额检查","您好，我们已收到您关于 A5P 节点 CPU 性能的反馈，正在核查该节点的 CPU 配额，如有需要会为您迁移节点。",true,true,"[\"important\"]","2026-12-22T16:40:00+08:00"),
        ("inbox","NodeSeek","digest@nodeseek.com","vip18@seemail.example","本周热门：香港大盘鸡测评汇总","本周社区热门帖子：vps.town A5P 数据盘 IO 实测、野草云 CNIX 线路讨论、DMIT 与 VMISS 对比……",true,false,"[\"personal\"]","2026-12-22T10:00:00+08:00"),
        ("inbox","账单中心","billing@example.com","vip18@seemail.example","12 月账单已生成","你的 12 月账单已生成：香港 A5P 129 元。到期自动续费，如需取消请提前操作。",false,false,"[\"work\"]","2026-12-21T20:30:00+08:00"),
        ("sent","我","vip18@seemail.example","support@vps.town","A5P 节点 CPU 性能异常，申请检查配额或换节点","你好，我的 A5P（12C48G）空载测试 GB6 单核 867 / 多核 5386，明显低于同型号其他用户（单核 1213–1316）。麻烦检查 CPU 配额，或帮我换一个节点，谢谢。",true,false,"[\"important\"]","2026-12-22T11:30:00+08:00"),
        ("drafts","我","vip18@seemail.example","friend@example.com","周末一起看服务器优惠？","草稿：这周 LET 有个 Godlike.host 的 9950X3D 活动，8 核 16G 首月半价，你看看要不要一起拼……",true,false,"[\"personal\"]","2026-12-23T12:00:00+08:00"),
        ("archive","系统通知","system@example.com","vip18@seemail.example","旧项目已归档","/works 全栈框架项目已删除归档，Docker 卷与镜像已清理。",true,false,"[\"archived\"]","2026-12-22T23:40:00+08:00"),
        ("trash","广告","promo@spam.example","vip18@seemail.example","限时大促！！！","这是一封已被删除的广告邮件示例。",true,false,"[\"spam\"]","2026-12-20T09:00:00+08:00"),
    ];
    for (folder, from_name, from_addr, to, subject, body, read, starred, labels, ts) in seeds {
        let e = Email {
            id: uuid::Uuid::new_v4().to_string(), account_id: demo_id.into(), folder: folder.into(),
            from_name: from_name.into(), from_addr: from_addr.into(), to_addr: to.into(),
            subject: subject.into(), body: body.into(), html_body: String::new(),
            attachments: serde_json::json!([]),
            snippet: body.chars().take(80).collect(), is_read: read, is_starred: starred,
            labels: serde_json::from_str(labels).unwrap(),
            delivery_status: if folder == "sent" { "sent".into() } else if folder == "drafts" { "draft".into() } else { "received".into() },
            delivery_error: String::new(), created_at: ts.into(),
        };
        insert_email(conn, &e);
    }
}


// ---------- 系统登录（管理员账号 + session cookie） ----------
// 首次启动（admin_users 为空）用 ADMIN_USERNAME / ADMIN_PASSWORD 初始化管理员；
// 未设置时用 admin/admin 并在日志警告（方便本地，生产必须设置环境变量）。
// 已存在管理员时不覆盖，重启不会重置密码；改密码走 /api/auth/change-password。
const SESSION_COOKIE: &str = "mail_session";
const SESSION_TTL_SECS: i64 = 7 * 24 * 3600; // 7 天

fn hash_password(password: &str) -> Result<String, String> {
    let salt = argon2::password_hash::SaltString::generate(&mut rand::rngs::OsRng);
    argon2::Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| format!("密码哈希失败: {e}"))
}
fn verify_password(hash: &str, password: &str) -> bool {
    match PasswordHash::new(hash) {
        Ok(parsed) => argon2::Argon2::default().verify_password(password.as_bytes(), &parsed).is_ok(),
        Err(_) => false,
    }
}
fn init_admin(conn: &Connection) {
    // 顺手清掉过期 session
    conn.execute("DELETE FROM sessions WHERE expires_at <= ?1", params![Utc::now().timestamp()]).ok();
    let count: i64 = conn.query_row("SELECT COUNT(*) FROM admin_users", [], |r| r.get(0)).unwrap_or(0);
    if count > 0 { return; } // 已有管理员：不覆盖（改环境变量重启也不会重置密码）
    let username = std::env::var("ADMIN_USERNAME").ok()
        .map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    let password = std::env::var("ADMIN_PASSWORD").ok().filter(|v| !v.is_empty());
    if username.is_none() || password.is_none() {
        eprintln!("[警告] 未设置 ADMIN_USERNAME / ADMIN_PASSWORD，管理员初始化为默认 admin/admin；生产环境必须设置这两个环境变量（或登录后立即改密码）！");
    }
    let username = username.unwrap_or_else(|| "admin".into());
    let password = password.unwrap_or_else(|| "admin".into());
    match hash_password(&password) {
        Ok(hash) => {
            conn.execute(
                "INSERT INTO admin_users(username,password_hash,created_at) VALUES(?1,?2,?3)",
                params![username, hash, Utc::now().to_rfc3339()],
            ).unwrap();
            println!("管理员账号已初始化: {username}");
        }
        Err(e) => eprintln!("[错误] 管理员初始化失败: {e}"),
    }
}
fn session_token_from(headers: &HeaderMap) -> Option<String> {
    let cookie = headers.get(header::COOKIE)?.to_str().ok()?;
    for part in cookie.split(';') {
        let part = part.trim();
        if let Some(v) = part.strip_prefix(&format!("{SESSION_COOKIE}=")) {
            if !v.is_empty() { return Some(v.to_string()); }
        }
    }
    None
}
fn token_hash(token: &str) -> String {
    // 数据库只存 token 的 SHA-256，库泄露也不能直接冒充 session
    Sha256::digest(token.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}
/// 校验 session cookie，返回登录用户名；过期 session 顺手删除。
fn session_username(db: &Db, headers: &HeaderMap) -> Option<String> {
    let token = session_token_from(headers)?;
    let hash = token_hash(&token);
    let conn = db.lock().unwrap();
    let row: Option<(String, i64)> = conn.query_row(
        "SELECT username,expires_at FROM sessions WHERE token_hash=?1",
        params![hash], |r| Ok((r.get(0)?, r.get(1)?))).ok();
    match row {
        Some((username, expires_at)) if expires_at > Utc::now().timestamp() => Some(username),
        Some(_) => {
            conn.execute("DELETE FROM sessions WHERE token_hash=?1", params![hash]).ok();
            None
        }
        None => None,
    }
}
fn session_cookie_header(value: &str, max_age: i64) -> HeaderValue {
    // 不设 Secure：当前是 http 部署；上 HTTPS 后应加上 ; Secure（见 README）
    HeaderValue::from_str(&format!(
        "{SESSION_COOKIE}={value}; HttpOnly; SameSite=Lax; Path=/; Max-Age={max_age}"
    )).unwrap()
}
async fn auth_login(State(db): State<Db>, Json(req): Json<LoginReq>) -> Response {
    let username = req.username.trim().to_string();
    let stored: Option<String> = {
        let conn = db.lock().unwrap();
        conn.query_row(
            "SELECT password_hash FROM admin_users WHERE username=?1",
            params![username], |r| r.get(0)).ok()
    };
    // 账号不存在时也对假哈希做一次 argon2 校验，失败响应不泄露账号是否存在
    static DUMMY_HASH: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let dummy = DUMMY_HASH.get_or_init(|| hash_password("dummy-password-for-timing").unwrap_or_default());
    let ok = verify_password(stored.as_deref().unwrap_or(dummy), &req.password) && stored.is_some();
    if !ok {
        return err(StatusCode::UNAUTHORIZED, "用户名或密码不正确").into_response();
    }
    let token = random_token();
    let now = Utc::now().timestamp();
    {
        let conn = db.lock().unwrap();
        conn.execute("DELETE FROM sessions WHERE expires_at <= ?1", params![now]).ok();
        conn.execute(
            "INSERT INTO sessions(token_hash,username,expires_at,created_at) VALUES(?1,?2,?3,?4)",
            params![token_hash(&token), username, now + SESSION_TTL_SECS, now],
        ).unwrap();
    }
    let mut resp = Json(serde_json::json!({"username": username})).into_response();
    resp.headers_mut().insert(header::SET_COOKIE, session_cookie_header(&token, SESSION_TTL_SECS));
    resp
}
async fn auth_logout(State(db): State<Db>, headers: HeaderMap) -> Response {
    if let Some(token) = session_token_from(&headers) {
        let conn = db.lock().unwrap();
        conn.execute("DELETE FROM sessions WHERE token_hash=?1", params![token_hash(&token)]).ok();
    }
    let mut resp = Json(serde_json::json!({"ok": true})).into_response();
    resp.headers_mut().insert(header::SET_COOKIE, session_cookie_header("", 0));
    resp
}
async fn auth_me(State(db): State<Db>, headers: HeaderMap) -> Result<Json<serde_json::Value>, ApiErr> {
    match session_username(&db, &headers) {
        Some(username) => Ok(Json(serde_json::json!({"username": username}))),
        None => Err(err(StatusCode::UNAUTHORIZED, "未登录")),
    }
}
async fn auth_change_password(
    State(db): State<Db>, headers: HeaderMap, Json(req): Json<ChangePasswordReq>,
) -> Result<Json<serde_json::Value>, ApiErr> {
    let username = session_username(&db, &headers)
        .ok_or_else(|| err(StatusCode::UNAUTHORIZED, "未登录"))?;
    if req.new_password.len() < 6 {
        return Err(err(StatusCode::BAD_REQUEST, "新密码至少 6 位"));
    }
    let stored: Option<String> = {
        let conn = db.lock().unwrap();
        conn.query_row(
            "SELECT password_hash FROM admin_users WHERE username=?1",
            params![username], |r| r.get(0)).ok()
    };
    // 旧密码错误用 400 而不是 401，避免前端把「改密码输错」误判为 session 失效跳回登录页
    if !stored.as_deref().map(|h| verify_password(h, &req.old_password)).unwrap_or(false) {
        return Err(err(StatusCode::BAD_REQUEST, "旧密码不正确"));
    }
    let hash = hash_password(&req.new_password)
        .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &e))?;
    let conn = db.lock().unwrap();
    conn.execute("UPDATE admin_users SET password_hash=?1 WHERE username=?2",
        params![hash, username]).unwrap();
    // 使其他 session 失效，保留当前 session
    if let Some(token) = session_token_from(&headers) {
        conn.execute("DELETE FROM sessions WHERE username=?1 AND token_hash<>?2",
            params![username, token_hash(&token)]).ok();
    }
    Ok(Json(serde_json::json!({"ok": true})))
}
/// 鉴权中间件：所有 /api/* 都要求有效 session cookie，
/// 例外只有 POST /api/auth/login 和 OAuth 回调 /api/oauth/*/callback
/// （回调由 Google/Microsoft 跳转回来，没有 cookie，靠 state 防 CSRF）。
/// SMTP 入站是独立 TCP 服务，不受影响。
async fn require_auth(State(db): State<Db>, req: Request, next: Next) -> Response {
    let path = req.uri().path();
    let exempt = (req.method() == Method::POST && path == "/api/auth/login")
        || (path.starts_with("/api/oauth/") && path.ends_with("/callback"));
    if !path.starts_with("/api/") || exempt {
        return next.run(req).await;
    }
    if session_username(&db, req.headers()).is_some() {
        next.run(req).await
    } else {
        err(StatusCode::UNAUTHORIZED, "未登录").into_response()
    }
}

// ---------- 域名 ----------
fn valid_domain(s: &str) -> bool {
    let s = s.trim().trim_end_matches('.');
    if s.len() < 4 || s.len() > 253 || !s.contains('.') { return false; }
    s.split('.').all(|label| {
        !label.is_empty() && label.len() <= 63
            && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            && !label.starts_with('-') && !label.ends_with('-')
    }) && s.rsplit('.').next().map(|t| t.chars().all(|c| c.is_ascii_alphabetic()) && t.len() >= 2).unwrap_or(false)
}
fn dns_records(domain: &str, selector: &str, pubkey_b64: &str) -> Vec<DnsRecord> {
    let host = mail_hostname();
    let spf = match std::env::var("MAIL_IP") {
        Ok(ip) if !ip.is_empty() => format!("v=spf1 ip4:{ip} mx -all"),
        _ => "v=spf1 mx -all".to_string(),
    };
    vec![
        DnsRecord { rtype: "MX".into(), host: "@".into(), value: host.clone(), priority: Some(10), purpose: "收信：把投递到本域名的邮件指向本服务器".into() },
        DnsRecord { rtype: "TXT".into(), host: "@".into(), value: spf, priority: None, purpose: "SPF：声明哪些服务器可代表本域名发信".into() },
        DnsRecord { rtype: "TXT".into(), host: format!("{selector}._domainkey"), value: format!("v=DKIM1; k=rsa; p={pubkey_b64}"), priority: None, purpose: "DKIM 公钥：收件方用它验证发信签名".into() },
        DnsRecord { rtype: "TXT".into(), host: "_dmarc".into(), value: format!("v=DMARC1; p=none; rua=mailto:dmarc@{domain}"), priority: None, purpose: "DMARC：SPF/DKIM 校验策略（先观察，后续可改 p=quarantine/reject）".into() },
    ]
}
fn row_to_domain(r: &rusqlite::Row) -> rusqlite::Result<Domain> {
    let name: String = r.get(1)?;
    let selector: String = r.get(2)?;
    let pubkey: String = r.get(3)?;
    Ok(Domain {
        records: dns_records(&name, &selector, &pubkey),
        id: r.get(0)?, name, dkim_selector: selector, dkim_public_key: pubkey, created_at: r.get(4)?,
    })
}
const DOMAIN_COLS: &str = "id,name,dkim_selector,dkim_public_key,created_at";

async fn list_domains(State(db): State<Db>) -> Json<Vec<Domain>> {
    let conn = db.lock().unwrap();
    let mut stmt = conn.prepare(&format!("SELECT {DOMAIN_COLS} FROM domains ORDER BY created_at")).unwrap();
    let rows = stmt.query_map([], row_to_domain).unwrap();
    Json(rows.filter_map(|r| r.ok()).collect())
}
async fn create_domain(State(db): State<Db>, Json(req): Json<CreateDomainReq>) -> Result<Json<Domain>, ApiErr> {
    let name = req.name.trim().trim_end_matches('.').to_lowercase();
    if !valid_domain(&name) {
        return Err(err(StatusCode::BAD_REQUEST, "域名格式不正确，示例：example.com"));
    }
    // 生成 DKIM RSA 2048 密钥对
    let mut rng = rand::thread_rng();
    let priv_key = RsaPrivateKey::new(&mut rng, 2048)
        .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &format!("生成 DKIM 密钥失败: {e}")))?;
    let pub_key = RsaPublicKey::from(&priv_key);
    let pub_der = pub_key.to_public_key_der()
        .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &format!("导出 DKIM 公钥失败: {e}")))?;
    let pub_b64 = B64.encode(pub_der.as_bytes());
    let priv_pem = priv_key.to_pkcs8_pem(LineEnding::LF)
        .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &format!("导出 DKIM 私钥失败: {e}")))?;
    let id = uuid::Uuid::new_v4().to_string();
    let selector = "mail".to_string();
    let now = Utc::now().to_rfc3339();
    {
        let conn = db.lock().unwrap();
        conn.execute(
            "INSERT INTO domains(id,name,dkim_selector,dkim_private_key,dkim_public_key,created_at) VALUES(?1,?2,?3,?4,?5,?6)",
            params![id, name, selector, priv_pem.as_str(), pub_b64, now],
        ).map_err(|_| err(StatusCode::CONFLICT, "该域名已添加"))?;
    }
    Ok(Json(Domain {
        records: dns_records(&name, &selector, &pub_b64),
        id, name, dkim_selector: selector, dkim_public_key: pub_b64, created_at: now,
    }))
}
async fn delete_domain(State(db): State<Db>, Path(id): Path<String>) -> Result<StatusCode, ApiErr> {
    let conn = db.lock().unwrap();
    let n: i64 = conn.query_row("SELECT COUNT(*) FROM accounts WHERE domain_id=?1", params![id], |r| r.get(0)).unwrap_or(0);
    if n > 0 {
        return Err(err(StatusCode::CONFLICT, "该域名下还有邮箱账号，先删除账号再删域名"));
    }
    let changed = conn.execute("DELETE FROM domains WHERE id=?1", params![id]).unwrap();
    if changed == 0 { return Err(err(StatusCode::NOT_FOUND, "域名不存在")); }
    Ok(StatusCode::NO_CONTENT)
}

// DNS 验证：实际查询并与期望对比
#[derive(Serialize)]
struct VerifyItem {
    #[serde(rename = "type")]
    rtype: String,
    host: String,
    expected: String,
    found: Vec<String>,
    ok: bool,
    note: String,
}
async fn verify_domain(State(db): State<Db>, Path(id): Path<String>) -> Result<Json<Vec<VerifyItem>>, ApiErr> {
    let domain = {
        let conn = db.lock().unwrap();
        conn.query_row(&format!("SELECT {DOMAIN_COLS} FROM domains WHERE id=?1"), params![id], row_to_domain)
            .map_err(|_| err(StatusCode::NOT_FOUND, "域名不存在"))?
    };
    let mut out = Vec::new();
    for rec in &domain.records {
        let fqdn = if rec.host == "@" { domain.name.clone() } else { format!("{}.{}", rec.host, domain.name) };
        let (found, ok, note) = if rec.rtype == "MX" {
            match dns_query(&fqdn, 15).await {
                Ok(found) => {
                    let ok = found.iter().any(|f| f.rsplit(' ').next().unwrap_or("").eq_ignore_ascii_case(&rec.value));
                    let note = if ok { "已生效".into() }
                        else if found.is_empty() { "未查到 MX 记录".into() }
                        else { "查到 MX，但指向的不是本服务器".into() };
                    (found, ok, note)
                }
                Err(e) => (vec![], false, format!("DNS 查询失败: {e}")),
            }
        } else {
            match dns_query(&fqdn, 16).await {
                Ok(found) => {
                    let norm = |s: &str| s.replace(char::is_whitespace, "").to_lowercase();
                    let ok = found.iter().any(|f| norm(f) == norm(&rec.value));
                    let note = if ok { "已生效".into() }
                        else if found.is_empty() { "未查到 TXT 记录".into() }
                        else { "查到 TXT，但内容与期望不一致".into() };
                    (found, ok, note)
                }
                Err(e) => (vec![], false, format!("DNS 查询失败: {e}")),
            }
        };
        out.push(VerifyItem { rtype: rec.rtype.clone(), host: rec.host.clone(), expected: rec.value.clone(), found, ok, note });
    }
    Ok(Json(out))
}

// ---------- 账号 ----------
const ACCOUNT_COLS: &str = "id,domain_id,address,is_demo,created_at,kind,provider,imap_host,imap_port,imap_ssl,smtp_host,smtp_port,smtp_security,last_sync_at,last_sync_error,auth_type";
fn row_to_account(r: &rusqlite::Row) -> rusqlite::Result<Account> {
    Ok(Account {
        id: r.get(0)?, domain_id: r.get(1)?, address: r.get(2)?,
        is_demo: r.get::<_, i64>(3)? != 0, created_at: r.get(4)?,
        kind: r.get(5)?, provider: r.get(6)?, imap_host: r.get(7)?,
        imap_port: r.get::<_, i64>(8)? as u16, imap_ssl: r.get::<_, i64>(9)? != 0,
        smtp_host: r.get(10)?, smtp_port: r.get::<_, i64>(11)? as u16,
        smtp_security: r.get(12)?, last_sync_at: r.get(13)?, last_sync_error: r.get(14)?,
        auth_type: r.get(15)?,
    })
}
fn local_account(id: String, domain_id: Option<String>, address: String, created_at: String) -> Account {
    Account { id, domain_id, address, is_demo: false, created_at, kind: "local".into(), provider: String::new(),
        imap_host: String::new(), imap_port: 993, imap_ssl: true, smtp_host: String::new(), smtp_port: 465,
        smtp_security: "ssl".into(), last_sync_at: String::new(), last_sync_error: String::new(),
        auth_type: "password".into() }
}
async fn list_accounts(State(db): State<Db>) -> Json<Vec<Account>> {
    let conn = db.lock().unwrap();
    let mut stmt = conn.prepare(&format!("SELECT {ACCOUNT_COLS} FROM accounts ORDER BY is_demo, created_at")).unwrap();
    let rows = stmt.query_map([], row_to_account).unwrap();
    Json(rows.filter_map(|r| r.ok()).collect())
}
async fn create_account(State(db): State<Db>, Json(req): Json<CreateAccountReq>) -> Result<Json<Account>, ApiErr> {
    let local = req.local_part.trim().to_lowercase();
    if local.is_empty() || local.len() > 64
        || !local.chars().all(|c| c.is_ascii_alphanumeric() || "._%+-".contains(c))
        || local.starts_with('.') || local.ends_with('.') {
        return Err(err(StatusCode::BAD_REQUEST, "邮箱前缀格式不正确"));
    }
    if req.password.len() < 6 {
        return Err(err(StatusCode::BAD_REQUEST, "密码至少 6 位"));
    }
    let domain_name: String = {
        let conn = db.lock().unwrap();
        conn.query_row("SELECT name FROM domains WHERE id=?1", params![req.domain_id], |r| r.get(0))
            .map_err(|_| err(StatusCode::NOT_FOUND, "域名不存在，先添加域名"))?
    };
    let address = format!("{local}@{domain_name}");
    // argon2 哈希存储，不存明文
    let salt = argon2::password_hash::SaltString::generate(&mut rand::rngs::OsRng);
    let hash = argon2::Argon2::default()
        .hash_password(req.password.as_bytes(), &salt)
        .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, &format!("密码哈希失败: {e}")))?
        .to_string();
    let id = uuid::Uuid::new_v4().to_string();
    let now = Utc::now().to_rfc3339();
    {
        let conn = db.lock().unwrap();
        conn.execute(
            "INSERT INTO accounts(id,domain_id,address,password_hash,is_demo,created_at) VALUES(?1,?2,?3,?4,0,?5)",
            params![id, req.domain_id, address, hash, now],
        ).map_err(|_| err(StatusCode::CONFLICT, "该邮箱账号已存在"))?;
    }
    Ok(Json(local_account(id, Some(req.domain_id), address, now)))
}
async fn delete_account(State(db): State<Db>, Path(id): Path<String>) -> Result<StatusCode, ApiErr> {
    let conn = db.lock().unwrap();
    conn.execute("DELETE FROM emails WHERE account_id=?1", params![id]).unwrap();
    let changed = conn.execute("DELETE FROM accounts WHERE id=?1", params![id]).unwrap();
    if changed == 0 { return Err(err(StatusCode::NOT_FOUND, "账号不存在")); }
    Ok(StatusCode::NO_CONTENT)
}

// ---------- MIME 解析（入站） ----------
fn decode_qp(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        if data[i] == b'=' && i + 2 < data.len() {
            let hex = std::str::from_utf8(&data[i + 1..i + 3]).unwrap_or("");
            if let Ok(v) = u8::from_str_radix(hex, 16) { out.push(v); i += 3; continue; }
            if &data[i + 1..i + 2] == b"\n" { i += 2; continue; }
            if &data[i + 1..i + 3] == b"\r\n" { i += 3; continue; }
        }
        out.push(data[i]); i += 1;
    }
    out
}
fn decode_body(data: &[u8], encoding: &str) -> Vec<u8> {
    match encoding.to_lowercase().as_str() {
        "base64" => {
            let cleaned: Vec<u8> = data.iter().cloned().filter(|b| !b.is_ascii_whitespace()).collect();
            B64.decode(&cleaned).unwrap_or_else(|_| data.to_vec())
        }
        "quoted-printable" => decode_qp(data),
        _ => data.to_vec(),
    }
}
/// 解码 RFC2047 encoded-word（=?utf-8?B?...?= / ?Q?），其余原样
fn decode_header_value(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(start) = rest.find("=?") {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        let parts: Vec<&str> = tail.splitn(5, '?').collect();
        if parts.len() == 5 {
            let charset = parts[1].to_lowercase();
            let enc = parts[2].to_uppercase();
            let text = parts[3];
            let after = parts[4].strip_prefix('=').unwrap_or(parts[4]);
            let bytes = if enc == "B" {
                B64.decode(text).unwrap_or_default()
            } else {
                decode_qp(text.replace('_', " ").as_bytes())
            };
            let _ = charset; // 只按 UTF-8 解，足够常见场景
            out.push_str(&String::from_utf8_lossy(&bytes));
            rest = after;
            // 相邻 encoded-word 之间的空白按 RFC 忽略
            let trimmed = rest.trim_start();
            if trimmed.starts_with("=?") { rest = trimmed; }
        } else {
            out.push_str(tail);
            rest = "";
        }
    }
    out.push_str(rest);
    out.trim().to_string()
}
struct ParsedMail {
    from_name: String,
    from_addr: String,
    subject: String,
    text: String,
    html: String,
    attachments: Vec<serde_json::Value>,
}
fn split_headers(raw: &[u8]) -> (Vec<(String, String)>, &[u8]) {
    // 找空行分隔头/体
    let mut pos = None;
    for i in 0..raw.len().saturating_sub(1) {
        if &raw[i..i + 2] == b"\n\n" { pos = Some((i, i + 2)); break; }
        if i + 3 < raw.len() && &raw[i..i + 4] == b"\r\n\r\n" { pos = Some((i, i + 4)); break; }
    }
    let (head, body) = match pos {
        Some((a, b)) => (&raw[..a], &raw[b..]),
        None => (raw, &[][..]),
    };
    let head_str = String::from_utf8_lossy(head);
    let mut headers: Vec<(String, String)> = Vec::new();
    for line in head_str.lines() {
        if (line.starts_with(' ') || line.starts_with('\t')) && !headers.is_empty() {
            let last = headers.last_mut().unwrap();
            last.1.push(' ');
            last.1.push_str(line.trim());
        } else if let Some((k, v)) = line.split_once(':') {
            headers.push((k.trim().to_lowercase(), v.trim().to_string()));
        }
    }
    (headers, body)
}
fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
}
fn param_of(value: &str, param: &str) -> Option<String> {
    for part in value.split(';').skip(1) {
        let part = part.trim();
        if let Some((k, v)) = part.split_once('=') {
            if k.trim().eq_ignore_ascii_case(param) {
                return Some(v.trim().trim_matches('"').to_string());
            }
        }
    }
    None
}
fn parse_part(headers: &[(String, String)], body: &[u8], out: &mut ParsedMail) {
    let ctype = header(headers, "content-type").unwrap_or("text/plain").to_lowercase();
    let encoding = header(headers, "content-transfer-encoding").unwrap_or("7bit");
    let disposition = header(headers, "content-disposition").unwrap_or("").to_lowercase();
    if ctype.starts_with("multipart/") {
        if let Some(boundary) = param_of(header(headers, "content-type").unwrap_or(""), "boundary") {
            let marker = format!("--{boundary}");
            let text = String::from_utf8_lossy(body).to_string();
            for chunk in text.split(&marker).skip(1) {
                let chunk = chunk.trim_start_matches(['\r', '\n']);
                if chunk.starts_with("--") { break; }
                let (h, b) = split_headers(chunk.as_bytes());
                parse_part(&h, b, out);
            }
        }
        return;
    }
    let decoded = decode_body(body, encoding);
    let filename = param_of(header(headers, "content-disposition").unwrap_or(""), "filename")
        .or_else(|| param_of(header(headers, "content-type").unwrap_or(""), "name"));
    if disposition.starts_with("attachment") || filename.is_some() {
        out.attachments.push(serde_json::json!({
            "filename": decode_header_value(&filename.unwrap_or_else(|| "unnamed".into())),
            "content_type": ctype.split(';').next().unwrap_or("").trim(),
            "size": decoded.len(),
        }));
        return;
    }
    if ctype.starts_with("text/html") {
        if out.html.is_empty() { out.html = String::from_utf8_lossy(&decoded).to_string(); }
    } else if ctype.starts_with("text/plain") || ctype.is_empty() {
        if out.text.is_empty() { out.text = String::from_utf8_lossy(&decoded).to_string(); }
    }
}
fn parse_mail(raw: &[u8]) -> ParsedMail {
    let (headers, body) = split_headers(raw);
    let from_raw = decode_header_value(header(&headers, "from").unwrap_or(""));
    let (from_name, from_addr) = if let Some(lt) = from_raw.find('<') {
        let name = from_raw[..lt].trim().trim_matches('"').to_string();
        let addr = from_raw[lt + 1..].trim_end_matches('>').trim().to_string();
        (if name.is_empty() { addr.clone() } else { name }, addr)
    } else {
        (from_raw.clone(), from_raw.clone())
    };
    let mut out = ParsedMail {
        from_name, from_addr,
        subject: decode_header_value(header(&headers, "subject").unwrap_or("")),
        text: String::new(), html: String::new(), attachments: vec![],
    };
    parse_part(&headers, body, &mut out);
    if out.text.trim().is_empty() && !out.html.is_empty() {
        // 无纯文本时从 HTML 粗提取
        let mut text = String::new();
        let mut in_tag = false;
        for c in out.html.chars() {
            match c {
                '<' => in_tag = true,
                '>' => { in_tag = false; text.push(' '); }
                _ if !in_tag => text.push(c),
                _ => {}
            }
        }
        out.text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    }
    out
}

// ---------- DNS 查询（自写 DNS over TCP，查 MX/TXT） ----------
// 不用 UDP：部分环境封 UDP 53；TCP 查询通用且免截断重试。
fn dns_encode_name(name: &str, out: &mut Vec<u8>) {
    for label in name.trim_end_matches('.').split('.') {
        out.push(label.len() as u8);
        out.extend_from_slice(label.as_bytes());
    }
    out.push(0);
}
fn dns_read_name(msg: &[u8], mut pos: usize) -> Option<(String, usize)> {
    let mut labels = Vec::new();
    let mut jumped = false;
    let mut end = pos;
    loop {
        let len = *msg.get(pos)? as usize;
        if len == 0 {
            if !jumped { end = pos + 1; }
            break;
        }
        if len & 0xC0 == 0xC0 {
            let ptr = ((len & 0x3F) << 8) | *msg.get(pos + 1)? as usize;
            if !jumped { end = pos + 2; }
            jumped = true;
            pos = ptr;
            continue;
        }
        let start = pos + 1;
        let label = msg.get(start..start + len)?;
        labels.push(String::from_utf8_lossy(label).to_string());
        pos = start + len;
    }
    Some((labels.join("."), end))
}
/// qtype: 15=MX, 16=TXT。返回记录字符串列表（MX 为 "优先级 主机"，TXT 为拼接后的文本）
async fn dns_query(name: &str, qtype: u16) -> Result<Vec<String>, String> {
    let servers = std::env::var("DNS_SERVER").unwrap_or_else(|_| "8.8.4.4,9.9.9.9".into());
    let mut last_err = String::new();
    for server in servers.split(',').map(|s| s.trim()).filter(|s| !s.is_empty()) {
        match dns_query_one(server, name, qtype).await {
            Ok(v) => return Ok(v),
            Err(e) => last_err = e,
        }
    }
    // TCP 53 不通时回退 DNS over HTTPS（dns.google）
    match dns_query_doh(name, qtype).await {
        Ok(v) => Ok(v),
        Err(e) => Err(format!("{last_err}; DoH 回退也失败: {e}")),
    }
}
async fn dns_query_doh(name: &str, qtype: u16) -> Result<Vec<String>, String> {
    let type_name = if qtype == 15 { "MX" } else { "TXT" };
    let url = format!("https://dns.google/resolve?name={name}&type={type_name}");
    let mut builder = reqwest::Client::builder();
    // 仅本地沙箱代理 MITM 时需要；生产环境不要设置
    if std::env::var("DOH_INSECURE").ok().as_deref() == Some("1") {
        builder = builder.danger_accept_invalid_certs(true);
    }
    if let Ok(proxy) = std::env::var("HTTPS_PROXY").or_else(|_| std::env::var("https_proxy")) {
        if let Ok(p) = reqwest::Proxy::all(&proxy) { builder = builder.proxy(p); }
    }
    let resp: serde_json::Value = builder.build().map_err(|e| e.to_string())?
        .get(&url)
        .header("accept", "application/dns-json")
        .timeout(std::time::Duration::from_secs(8))
        .send().await.map_err(|e| format!("{e} | source: {:?}", std::error::Error::source(&e)))?
        .json().await.map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    if let Some(answers) = resp.get("Answer").and_then(|a| a.as_array()) {
        for ans in answers {
            if ans.get("type").and_then(|t| t.as_u64()) == Some(qtype as u64) {
                if let Some(data) = ans.get("data").and_then(|d| d.as_str()) {
                    // MX: "10 mail.example.com." -> "10 mail.example.com"；TXT: 去掉引号拼接
                    let cleaned = data.trim().trim_end_matches('.').trim().replace("\" \"", "").replace('"', "").trim().to_string();
                    out.push(cleaned);
                }
            }
        }
    }
    Ok(out)
}
async fn dns_query_one(server: &str, name: &str, qtype: u16) -> Result<Vec<String>, String> {
    let mut query = Vec::new();
    query.extend_from_slice(&[0x12, 0x34, 0x01, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
    dns_encode_name(name, &mut query);
    query.extend_from_slice(&qtype.to_be_bytes());
    query.extend_from_slice(&[0x00, 0x01]); // IN
    let mut stream = tokio::time::timeout(
        std::time::Duration::from_secs(8),
        tokio::net::TcpStream::connect((server, 53)),
    ).await.map_err(|_| format!("连接 DNS {server} 超时"))?
     .map_err(|e| format!("连接 DNS {server} 失败: {e}"))?;
    let mut framed = (query.len() as u16).to_be_bytes().to_vec();
    framed.extend_from_slice(&query);
    stream.write_all(&framed).await.map_err(|e| e.to_string())?;
    let mut len_buf = [0u8; 2];
    stream.read_exact(&mut len_buf).await.map_err(|e| format!("读取 DNS 响应失败: {e}"))?;
    let resp_len = u16::from_be_bytes(len_buf) as usize;
    let mut msg = vec![0u8; resp_len];
    stream.read_exact(&mut msg).await.map_err(|e| format!("读取 DNS 响应失败: {e}"))?;
    if msg.len() < 12 { return Err("DNS 响应过短".into()); }
    let rcode = msg[3] & 0x0F;
    if rcode == 3 { return Ok(vec![]); } // NXDOMAIN = 无记录
    if rcode != 0 { return Err(format!("DNS 返回错误码 {rcode}")); }
    let qd = u16::from_be_bytes([msg[4], msg[5]]) as usize;
    let an = u16::from_be_bytes([msg[6], msg[7]]) as usize;
    let mut pos = 12;
    for _ in 0..qd {
        let (_, next) = dns_read_name(&msg, pos).ok_or("DNS 响应解析失败")?;
        pos = next + 4;
    }
    let mut out = Vec::new();
    for _ in 0..an {
        let (_, next) = dns_read_name(&msg, pos).ok_or("DNS 响应解析失败")?;
        pos = next;
        if pos + 10 > msg.len() { break; }
        let rtype = u16::from_be_bytes([msg[pos], msg[pos + 1]]);
        let rdlen = u16::from_be_bytes([msg[pos + 8], msg[pos + 9]]) as usize;
        let rdata = pos + 10;
        if rtype == qtype {
            if qtype == 15 && rdlen >= 3 {
                let pref = u16::from_be_bytes([msg[rdata], msg[rdata + 1]]);
                if let Some((host, _)) = dns_read_name(&msg, rdata + 2) {
                    out.push(format!("{pref} {host}"));
                }
            } else if qtype == 16 {
                let mut text = String::new();
                let mut p = rdata;
                let end = (rdata + rdlen).min(msg.len());
                while p < end {
                    let l = msg[p] as usize;
                    p += 1;
                    let chunk = msg.get(p..(p + l).min(end)).unwrap_or(&[]);
                    text.push_str(&String::from_utf8_lossy(chunk));
                    p += l;
                }
                out.push(text);
            }
        }
        pos = rdata + rdlen;
    }
    Ok(out)
}

// ---------- DKIM 签名（relaxed/relaxed, rsa-sha256） ----------
fn dkim_relaxed_header(name: &str, value: &str) -> String {
    let v: String = value.split_whitespace().collect::<Vec<_>>().join(" ");
    format!("{}:{}", name.to_lowercase(), v.trim())
}
fn dkim_relaxed_body(body: &str) -> String {
    let normalized = body.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines: Vec<String> = normalized.split('\n').map(|l| {
        l.split_whitespace().collect::<Vec<_>>().join(" ")
    }).collect();
    while lines.last().map(|l| l.is_empty()).unwrap_or(false) { lines.pop(); }
    let mut out = lines.join("\r\n");
    out.push_str("\r\n");
    out
}
/// headers: 已按发送顺序的 (name, value)；body: 正文（CRLF 或 LF 均可）
/// 返回完整的 DKIM-Signature 头行（不含结尾 CRLF）
fn sign_dkim(domain: &str, selector: &str, priv_pem: &str, headers: &[(String, String)], body: &str) -> Result<String, String> {
    let signed_names = ["from", "to", "subject", "date", "mime-version", "content-type"];
    let body_hash = B64.encode(Sha256::digest(dkim_relaxed_body(body).as_bytes()));
    let h_list = signed_names.join(":");
    let dkim_value = format!(
        "v=1; a=rsa-sha256; c=relaxed/relaxed; d={domain}; s={selector}; t={}; h={h_list}; bh={body_hash}; b=",
        Utc::now().timestamp()
    );
    let mut to_sign = String::new();
    for name in signed_names {
        if let Some((_, v)) = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)) {
            to_sign.push_str(&dkim_relaxed_header(name, v));
            to_sign.push_str("\r\n");
        }
    }
    to_sign.push_str(&dkim_relaxed_header("dkim-signature", &dkim_value));
    let priv_key = RsaPrivateKey::from_pkcs8_pem(priv_pem).map_err(|e| format!("DKIM 私钥解析失败: {e}"))?;
    let hash = Sha256::digest(to_sign.as_bytes());
    let sig = priv_key.sign(Pkcs1v15Sign::new::<Sha256>(), &hash)
        .map_err(|e| format!("DKIM 签名失败: {e}"))?;
    Ok(format!("DKIM-Signature: {dkim_value}{}", B64.encode(sig)))
}

// ---------- 发信：查 MX 直连投递 ----------
fn encode_header_word(s: &str) -> String {
    if s.is_ascii() { s.to_string() } else { format!("=?UTF-8?B?{}?=", B64.encode(s.as_bytes())) }
}
struct Outgoing {
    from_addr: String,
    to_addr: String,
    subject: String,
    body: String,
    domain: Option<(String, String, String)>, // (domain, selector, priv_pem)
}
fn build_message(msg: &Outgoing) -> Result<String, String> {
    let date = Utc::now().format("%a, %d %b %Y %H:%M:%S +0000").to_string();
    let headers: Vec<(String, String)> = vec![
        ("From".into(), msg.from_addr.clone()),
        ("To".into(), msg.to_addr.clone()),
        ("Subject".into(), encode_header_word(&msg.subject)),
        ("Date".into(), date),
        ("MIME-Version".into(), "1.0".into()),
        ("Content-Type".into(), "text/plain; charset=utf-8".into()),
        ("Content-Transfer-Encoding".into(), "base64".into()),
    ];
    // 正文 base64 分行，避免长行/8bit 问题；DKIM bh 按此正文计算
    let encoded = B64.encode(msg.body.as_bytes());
    let mut body_b64 = String::new();
    let mut rest = encoded.as_str();
    while !rest.is_empty() {
        let take = rest.len().min(76);
        body_b64.push_str(&rest[..take]);
        body_b64.push_str("\r\n");
        rest = &rest[take..];
    }
    let mut out = String::new();
    if let Some((domain, selector, priv_pem)) = &msg.domain {
        out.push_str(&sign_dkim(domain, selector, priv_pem, &headers, &body_b64)?);
        out.push_str("\r\n");
    }
    for (k, v) in &headers {
        out.push_str(&format!("{k}: {v}\r\n"));
    }
    out.push_str("\r\n");
    out.push_str(&body_b64);
    Ok(out)
}
async fn smtp_read_reply<R: tokio::io::AsyncBufRead + Unpin>(reader: &mut R) -> Result<(u16, String), String> {
    let mut text = String::new();
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).await.map_err(|e| format!("读取 SMTP 响应失败: {e}"))?;
        if n == 0 { return Err("对方服务器关闭了连接".into()); }
        text.push_str(&line);
        let bytes = line.as_bytes();
        // 多行响应：250-... 直到 250 空格
        if bytes.len() >= 4 && bytes[3] == b' ' { break; }
        if bytes.len() < 4 { break; }
    }
    let code: u16 = text.get(..3).and_then(|s| s.parse().ok()).unwrap_or(0);
    Ok((code, text.trim().to_string()))
}
async fn deliver_to(host: &str, port: u16, msg: &Outgoing, raw: &str) -> Result<(), String> {
    let stream = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        tokio::net::TcpStream::connect((host, port)),
    ).await.map_err(|_| format!("连接 {host}:{port} 超时"))?
     .map_err(|e| format!("连接 {host}:{port} 失败: {e}"))?;
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);
    let (code, text) = smtp_read_reply(&mut reader).await?;
    if code != 220 { return Err(format!("对方拒绝连接: {text}")); }
    macro_rules! cmd {
        ($c:expr) => {
            write_half.write_all($c.as_bytes()).await.map_err(|e| format!("发送 SMTP 命令失败: {e}"))?
        };
    }
    cmd!(format!("EHLO {}\r\n", mail_hostname()));
    let (code, text) = smtp_read_reply(&mut reader).await?;
    if code != 250 { return Err(format!("EHLO 被拒: {text}")); }
    cmd!(format!("MAIL FROM:<{}>\r\n", msg.from_addr));
    let (code, text) = smtp_read_reply(&mut reader).await?;
    if code != 250 { return Err(format!("MAIL FROM 被拒: {text}")); }
    cmd!(format!("RCPT TO:<{}>\r\n", msg.to_addr));
    let (code, text) = smtp_read_reply(&mut reader).await?;
    if code != 250 && code != 251 { return Err(format!("RCPT TO 被拒: {text}")); }
    cmd!("DATA\r\n");
    let (code, text) = smtp_read_reply(&mut reader).await?;
    if code != 354 { return Err(format!("DATA 被拒: {text}")); }
    // dot-stuffing
    let stuffed = raw.replace("\r\n.", "\r\n..");
    write_half.write_all(stuffed.as_bytes()).await.map_err(|e| format!("发送邮件内容失败: {e}"))?;
    if !stuffed.ends_with("\r\n") {
        write_half.write_all(b"\r\n").await.ok();
    }
    write_half.write_all(b".\r\n").await.map_err(|e| format!("发送结束标记失败: {e}"))?;
    let (code, text) = smtp_read_reply(&mut reader).await?;
    if code != 250 { return Err(format!("对方未接受邮件: {text}")); }
    let _ = write_half.write_all(b"QUIT\r\n").await;
    Ok(())
}
async fn send_outgoing(msg: &Outgoing) -> Result<(), String> {
    let raw = build_message(msg)?;
    // 测试覆盖：SMTP_RELAY_HOST=host:port 时直投该地址（仅供本地测试，默认走真实 MX）
    if let Ok(relay) = std::env::var("SMTP_RELAY_HOST") {
        if !relay.is_empty() {
            let (host, port) = match relay.rsplit_once(':') {
                Some((h, p)) => (h.to_string(), p.parse::<u16>().unwrap_or(25)),
                None => (relay.clone(), 25),
            };
            return deliver_to(&host, port, msg, &raw).await;
        }
    }
    let to_domain = msg.to_addr.rsplit('@').next().unwrap_or("").to_string();
    if to_domain.is_empty() { return Err("收件人地址不正确".into()); }
    let mut mx_hosts: Vec<(u16, String)> = match dns_query(&to_domain, 15).await {
        Ok(records) if !records.is_empty() => records.iter().filter_map(|r| {
            let (pref, host) = r.split_once(' ')?;
            Some((pref.parse::<u16>().unwrap_or(0), host.to_string()))
        }).collect(),
        _ => vec![(0, to_domain.clone())], // 无 MX 时按 RFC 回退到域名本身
    };
    mx_hosts.sort();
    let mut last_err = String::new();
    for (_, host) in &mx_hosts {
        match deliver_to(host, 25, msg, &raw).await {
            Ok(()) => return Ok(()),
            Err(e) => last_err = e,
        }
    }
    Err(format!("投递失败（已尝试 {} 个 MX）: {last_err}", mx_hosts.len()))
}

// ---------- SMTP 入站收信 ----------
async fn handle_smtp_conn(db: Db, stream: tokio::net::TcpStream) {
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);
    macro_rules! reply {
        ($s:expr) => { if write_half.write_all($s.as_bytes()).await.is_err() { return; } };
    }
    reply!(format!("220 {} ESMTP ready\r\n", mail_hostname()));
    let mut mail_from = String::new();
    let mut rcpts: Vec<(String, String)> = Vec::new(); // (account_id, address)
    loop {
        let mut line = String::new();
        match reader.read_line(&mut line).await {
            Ok(0) | Err(_) => return,
            _ => {}
        }
        let upper = line.trim_end().to_uppercase();
        if upper.starts_with("EHLO") || upper.starts_with("HELO") {
            reply!(format!("250-{} Hello\r\n250-8BITMIME\r\n250 SIZE 26214400\r\n", mail_hostname()));
        } else if upper.starts_with("MAIL FROM:") {
            mail_from = extract_addr(&line);
            rcpts.clear();
            reply!("250 OK\r\n");
        } else if upper.starts_with("RCPT TO:") {
            let addr = extract_addr(&line).to_lowercase();
            let account: Option<String> = {
                let conn = db.lock().unwrap();
                conn.query_row("SELECT id FROM accounts WHERE lower(address)=?1 AND is_demo=0", params![addr], |r| r.get(0)).ok()
            };
            match account {
                Some(id) => { rcpts.push((id, addr)); reply!("250 OK\r\n"); }
                None => reply!("550 No such user here\r\n"),
            }
        } else if upper == "DATA" {
            if rcpts.is_empty() {
                reply!("503 Need RCPT first\r\n");
                continue;
            }
            reply!("354 End data with <CR><LF>.<CR><LF>\r\n");
            let mut raw: Vec<u8> = Vec::new();
            loop {
                let mut l = Vec::new();
                match reader.read_until(b'\n', &mut l).await {
                    Ok(0) | Err(_) => return,
                    _ => {}
                }
                if l == b".\r\n" || l == b".\n" { break; }
                if l.starts_with(b"..") { l.remove(0); } // dot-unstuffing
                raw.extend_from_slice(&l);
                if raw.len() > 26_214_400 {
                    reply!("552 Message too large\r\n");
                    return;
                }
            }
            let parsed = parse_mail(&raw);
            {
                let conn = db.lock().unwrap();
                for (account_id, addr) in &rcpts {
                    let e = Email {
                        id: uuid::Uuid::new_v4().to_string(),
                        account_id: account_id.clone(),
                        folder: "inbox".into(),
                        from_name: if parsed.from_name.is_empty() { mail_from.clone() } else { parsed.from_name.clone() },
                        from_addr: if parsed.from_addr.is_empty() { mail_from.clone() } else { parsed.from_addr.clone() },
                        to_addr: addr.clone(),
                        subject: parsed.subject.clone(),
                        body: parsed.text.clone(),
                        html_body: parsed.html.clone(),
                        attachments: serde_json::Value::Array(parsed.attachments.clone()),
                        snippet: parsed.text.chars().take(80).collect(),
                        is_read: false, is_starred: false, labels: vec![],
                        delivery_status: "received".into(), delivery_error: String::new(),
                        created_at: Utc::now().to_rfc3339(),
                    };
                    insert_email(&conn, &e);
                }
            }
            reply!("250 OK: message accepted\r\n");
            mail_from.clear();
            rcpts.clear();
        } else if upper == "RSET" {
            mail_from.clear(); rcpts.clear();
            reply!("250 OK\r\n");
        } else if upper == "NOOP" {
            reply!("250 OK\r\n");
        } else if upper == "QUIT" {
            reply!("221 Bye\r\n");
            return;
        } else if upper.starts_with("VRFY") || upper.starts_with("EXPN") {
            reply!("252 Cannot verify\r\n");
        } else {
            reply!("502 Command not implemented\r\n");
        }
    }
}
fn extract_addr(line: &str) -> String {
    if let (Some(a), Some(b)) = (line.find('<'), line.find('>')) {
        if b > a { return line[a + 1..b].trim().to_string(); }
    }
    line.split(':').nth(1).unwrap_or("").trim().to_string()
}
async fn run_smtp_server(db: Db) {
    let port: u16 = std::env::var("SMTP_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(25);
    let bind = std::env::var("SMTP_BIND").unwrap_or_else(|_| "0.0.0.0".into());
    match tokio::net::TcpListener::bind((bind.as_str(), port)).await {
        Ok(listener) => {
            println!("smtp inbound listening on {bind}:{port}");
            loop {
                match listener.accept().await {
                    Ok((stream, _)) => {
                        let db = db.clone();
                        tokio::spawn(handle_smtp_conn(db, stream));
                    }
                    Err(e) => eprintln!("smtp accept error: {e}"),
                }
            }
        }
        Err(e) => eprintln!("smtp inbound bind {bind}:{port} failed: {e}（收信不可用，API 照常）"),
    }
}

// ---------- 外部邮箱接入（Outlook/Gmail/QQ/163/自定义） ----------
// IMAP 收信同步 + SMTP 提交发信，协议客户端自写；授权码 AES-256-GCM 加密存储，不回显、不进日志。
#[derive(Clone)]
struct ExternalConfig {
    address: String,
    username: String,
    password: String,
    imap_host: String,
    imap_port: u16,
    imap_ssl: bool,
    smtp_host: String,
    smtp_port: u16,
    smtp_security: String, // ssl|starttls|none
    auth_type: String, // password|oauth
    oauth_token: String, // auth_type=oauth 时的 access_token（已确保未过期）
}
#[derive(Deserialize)]
struct CreateExternalReq {
    provider: String,
    address: String,
    password: String,
    username: Option<String>,
    imap_host: String,
    imap_port: u16,
    imap_ssl: bool,
    smtp_host: String,
    smtp_port: u16,
    smtp_security: String,
}
#[derive(Serialize, Clone, Default)]
struct SyncResult { fetched: usize, inserted: usize, skipped: usize }

// --- 授权码加密存储 ---
fn secret_key() -> [u8; 32] {
    if let Ok(secret) = std::env::var("MAIL_SECRET") {
        if !secret.is_empty() {
            return Sha256::digest(secret.as_bytes()).into();
        }
    }
    // 无环境变量时在数据库同目录生成密钥文件（0600）；生产建议改用 MAIL_SECRET 环境变量
    let db_path = std::env::var("DATABASE_PATH").unwrap_or_else(|_| "mail.db".into());
    let dir = std::path::Path::new(&db_path).parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    let key_path = dir.join(".mail-secret");
    if let Ok(content) = std::fs::read_to_string(&key_path) {
        if let Ok(bytes) = B64.decode(content.trim()) {
            if bytes.len() == 32 {
                let mut k = [0u8; 32];
                k.copy_from_slice(&bytes);
                return k;
            }
        }
    }
    let key: [u8; 32] = rand::random();
    if std::fs::write(&key_path, B64.encode(key)).is_ok() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600));
        }
    }
    key
}
fn encrypt_secret(plain: &str) -> String {
    use aes_gcm::{aead::Aead, Aes256Gcm, KeyInit, Nonce};
    let cipher = Aes256Gcm::new_from_slice(&secret_key()).expect("key len");
    let nonce_bytes: [u8; 12] = rand::random();
    let ct = cipher.encrypt(Nonce::from_slice(&nonce_bytes), plain.as_bytes()).expect("encrypt");
    let mut blob = nonce_bytes.to_vec();
    blob.extend_from_slice(&ct);
    format!("enc:v1:{}", B64.encode(blob))
}
fn decrypt_secret(stored: &str) -> Result<String, String> {
    use aes_gcm::{aead::Aead, Aes256Gcm, KeyInit, Nonce};
    let Some(b64) = stored.strip_prefix("enc:v1:") else {
        return Ok(stored.to_string()); // 兼容未加密的旧数据
    };
    let blob = B64.decode(b64).map_err(|_| "授权码解密失败（数据损坏）".to_string())?;
    if blob.len() <= 12 { return Err("授权码解密失败（数据损坏）".into()); }
    let cipher = Aes256Gcm::new_from_slice(&secret_key()).map_err(|e| e.to_string())?;
    let pt = cipher.decrypt(Nonce::from_slice(&blob[..12]), &blob[12..])
        .map_err(|_| "授权码解密失败（密钥不匹配，检查 MAIL_SECRET / .mail-secret）".to_string())?;
    String::from_utf8(pt).map_err(|_| "授权码解密失败".into())
}
fn load_external_config(conn: &Connection, account_id: &str) -> Option<ExternalConfig> {
    let row = conn.query_row(
        "SELECT address,ext_username,ext_password_enc,imap_host,imap_port,imap_ssl,smtp_host,smtp_port,smtp_security,kind,auth_type FROM accounts WHERE id=?1",
        params![account_id],
        |r| Ok((
            r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?,
            r.get::<_, String>(3)?, r.get::<_, i64>(4)?, r.get::<_, i64>(5)?,
            r.get::<_, String>(6)?, r.get::<_, i64>(7)?, r.get::<_, String>(8)?,
            r.get::<_, String>(9)?, r.get::<_, String>(10)?,
        )),
    ).ok()?;
    if row.9 != "external" { return None; }
    Some(ExternalConfig {
        address: row.0.clone(),
        username: if row.1.is_empty() { row.0 } else { row.1 },
        // 解密失败时用空密码，认证会真实失败并把原因显示给用户，不会假装成功
        password: decrypt_secret(&row.2).unwrap_or_default(),
        imap_host: row.3, imap_port: row.4 as u16, imap_ssl: row.5 != 0,
        smtp_host: row.6, smtp_port: row.7 as u16, smtp_security: row.8,
        auth_type: row.10, oauth_token: String::new(),
    })
}

// --- TLS 连接（rustls + webpki 根证书） ---
type BoxRead = BufReader<Box<dyn tokio::io::AsyncRead + Unpin + Send>>;
type BoxWrite = Box<dyn tokio::io::AsyncWrite + Unpin + Send>;
fn tls_connector() -> tokio_rustls::TlsConnector {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let config = if std::env::var("MAIL_TLS_INSECURE").ok().as_deref() == Some("1") {
        // 仅供本地自签证书测试，生产不要设置
        #[derive(Debug)]
        struct NoVerify;
        impl rustls::client::danger::ServerCertVerifier for NoVerify {
            fn verify_server_cert(&self, _e: &rustls::pki_types::CertificateDer<'_>, _i: &[rustls::pki_types::CertificateDer<'_>], _n: &rustls::pki_types::ServerName<'_>, _o: &[u8], _t: rustls::pki_types::UnixTime) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
                Ok(rustls::client::danger::ServerCertVerified::assertion())
            }
            fn verify_tls12_signature(&self, _m: &[u8], _c: &rustls::pki_types::CertificateDer<'_>, _d: &rustls::DigitallySignedStruct) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
                Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
            }
            fn verify_tls13_signature(&self, _m: &[u8], _c: &rustls::pki_types::CertificateDer<'_>, _d: &rustls::DigitallySignedStruct) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
                Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
            }
            fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
                rustls::crypto::ring::default_provider().signature_verification_algorithms.supported_schemes()
            }
        }
        rustls::ClientConfig::builder().dangerous()
            .with_custom_certificate_verifier(Arc::new(NoVerify)).with_no_client_auth()
    } else {
        rustls::ClientConfig::builder().with_root_certificates(roots).with_no_client_auth()
    };
    tokio_rustls::TlsConnector::from(Arc::new(config))
}
async fn tcp_connect(host: &str, port: u16) -> Result<tokio::net::TcpStream, String> {
    tokio::time::timeout(
        std::time::Duration::from_secs(15),
        tokio::net::TcpStream::connect((host, port)),
    ).await.map_err(|_| format!("连接 {host}:{port} 超时"))?
     .map_err(|e| format!("连接 {host}:{port} 失败: {e}"))
}
async fn wrap_tls(stream: tokio::net::TcpStream, host: &str) -> Result<(BoxRead, BoxWrite), String> {
    let server_name = rustls::pki_types::ServerName::try_from(host.to_string())
        .map_err(|_| format!("服务器主机名不正确: {host}"))?;
    let tls = tokio::time::timeout(
        std::time::Duration::from_secs(15),
        tls_connector().connect(server_name, stream),
    ).await.map_err(|_| format!("与 {host} 建立 TLS 超时"))?
     .map_err(|e| format!("与 {host} 建立 TLS 失败: {e}"))?;
    let (r, w) = tokio::io::split(tls);
    Ok((BufReader::new(Box::new(r) as Box<dyn tokio::io::AsyncRead + Unpin + Send>),
        Box::new(w) as Box<dyn tokio::io::AsyncWrite + Unpin + Send>))
}
fn split_plain(stream: tokio::net::TcpStream) -> (BoxRead, BoxWrite) {
    let (r, w) = stream.into_split();
    (BufReader::new(Box::new(r) as Box<dyn tokio::io::AsyncRead + Unpin + Send>),
     Box::new(w) as Box<dyn tokio::io::AsyncWrite + Unpin + Send>)
}
async fn connect_maybe_tls(host: &str, port: u16, ssl: bool) -> Result<(BoxRead, BoxWrite), String> {
    let stream = tcp_connect(host, port).await?;
    if ssl { wrap_tls(stream, host).await } else { Ok(split_plain(stream)) }
}

// --- 最小 IMAP 客户端（LOGIN / ID / SELECT / UID SEARCH / UID FETCH BODY.PEEK[]） ---
struct ImapSession { reader: BoxRead, writer: BoxWrite, tag: u32 }
struct ImapResponse { lines: Vec<String>, literal: Option<Vec<u8>> }
impl ImapSession {
    async fn read_line(&mut self) -> Result<Vec<u8>, String> {
        let mut line = Vec::new();
        let n = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            self.reader.read_until(b'\n', &mut line),
        ).await.map_err(|_| "读取 IMAP 响应超时".to_string())?
         .map_err(|e| format!("读取 IMAP 响应失败: {e}"))?;
        if n == 0 { return Err("IMAP 服务器关闭了连接".into()); }
        Ok(line)
    }
    /// 发一条命令，读到 tagged 响应为止；literal（{n}）单独收集
    async fn cmd(&mut self, command: &str) -> Result<ImapResponse, String> {
        self.tag += 1;
        let tag = format!("a{:03}", self.tag);
        self.writer.write_all(format!("{tag} {command}\r\n").as_bytes()).await
            .map_err(|e| format!("发送 IMAP 命令失败: {e}"))?;
        let mut lines = Vec::new();
        let mut literal: Option<Vec<u8>> = None;
        loop {
            let raw = self.read_line().await?;
            let line = String::from_utf8_lossy(&raw).trim_end().to_string();
            // literal 标记 {n} 在行尾
            if let Some(open) = line.rfind('{') {
                if line.ends_with('}') {
                    if let Ok(size) = line[open + 1..line.len() - 1].parse::<usize>() {
                        let mut buf = vec![0u8; size];
                        tokio::time::timeout(
                            std::time::Duration::from_secs(60),
                            self.reader.read_exact(&mut buf),
                        ).await.map_err(|_| "读取邮件内容超时".to_string())?
                         .map_err(|e| format!("读取邮件内容失败: {e}"))?;
                        literal = Some(buf);
                        lines.push(line);
                        continue;
                    }
                }
            }
            let is_tagged = line.starts_with(&format!("{tag} "));
            lines.push(line);
            if is_tagged { break; }
        }
        Ok(ImapResponse { lines, literal })
    }
    fn check_ok(resp: &ImapResponse, what: &str) -> Result<(), String> {
        let last = resp.lines.last().cloned().unwrap_or_default();
        let mut parts = last.splitn(3, ' ');
        let _tag = parts.next();
        let status = parts.next().unwrap_or("");
        if status.eq_ignore_ascii_case("OK") { return Ok(()); }
        let detail = parts.next().unwrap_or("").trim().to_string();
        Err(format!("{what}失败: {status} {detail}").trim().to_string())
    }
}
fn imap_quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}
async fn imap_connect(cfg: &ExternalConfig) -> Result<ImapSession, String> {
    let (reader, writer) = connect_maybe_tls(&cfg.imap_host, cfg.imap_port, cfg.imap_ssl).await?;
    let mut session = ImapSession { reader, writer, tag: 0 };
    let greeting = session.read_line().await?;
    let greeting = String::from_utf8_lossy(&greeting).to_string();
    if !(greeting.starts_with("* OK") || greeting.starts_with("* PREAUTH")) {
        return Err(format!("IMAP 服务器问候异常: {}", greeting.trim()));
    }
    if cfg.auth_type == "oauth" {
        // XOAUTH2: base64("user=<邮箱>\x01auth=Bearer <token>\x01\x01")
        let xoauth = B64.encode(format!("user={}\x01auth=Bearer {}\x01\x01", cfg.username, cfg.oauth_token));
        session.tag += 1;
        let tag = format!("a{:03}", session.tag);
        session.writer.write_all(format!("{tag} AUTHENTICATE XOAUTH2 {xoauth}\r\n").as_bytes()).await
            .map_err(|e| format!("发送 IMAP 命令失败: {e}"))?;
        let mut lines = Vec::new();
        loop {
            let raw = session.read_line().await?;
            let line = String::from_utf8_lossy(&raw).trim_end().to_string();
            if line.starts_with("+ ") {
                // 服务器回错误挑战（base64 JSON），按协议回空行再读 tagged 结果
                session.writer.write_all(b"\r\n").await
                    .map_err(|e| format!("发送 IMAP 命令失败: {e}"))?;
                lines.push(line);
                continue;
            }
            let done = line.starts_with(&format!("{tag} "));
            lines.push(line);
            if done { break; }
        }
        let resp = ImapResponse { lines, literal: None };
        ImapSession::check_ok(&resp, "IMAP OAuth 登录")
            .map_err(|e| format!("{e}（OAuth 令牌可能已失效，请在设置里重新授权）"))?;
    } else {
        let resp = session.cmd(&format!("LOGIN {} {}", imap_quote(&cfg.username), imap_quote(&cfg.password))).await?;
        ImapSession::check_ok(&resp, "IMAP 登录")?;
    }
    // 163/QQ 要求登录后发 ID 命令，否则后续命令可能被拒；失败不致命
    let _ = session.cmd("ID (\"name\" \"vp-email\" \"version\" \"1.0\" \"vendor\" \"vp-email\")").await;
    Ok(session)
}
async fn imap_select_inbox(session: &mut ImapSession) -> Result<(usize, String), String> {
    let resp = session.cmd("SELECT INBOX").await?;
    ImapSession::check_ok(&resp, "打开收件箱")?;
    let mut exists = 0usize;
    let mut uidvalidity = String::new();
    for line in &resp.lines {
        if line.contains(" EXISTS") {
            if let Some(n) = line.split_whitespace().nth(1).and_then(|s| s.parse::<usize>().ok()) {
                exists = n;
            }
        }
        if let Some(pos) = line.find("UIDVALIDITY") {
            uidvalidity = line[pos..].chars().filter(|c| c.is_ascii_digit()).collect();
        }
    }
    Ok((exists, uidvalidity))
}
struct FetchedMail { uid: u32, flags: String, internaldate: String, raw: Vec<u8> }
async fn imap_fetch_recent(cfg: &ExternalConfig, limit: usize) -> Result<(String, Vec<FetchedMail>), String> {
    let mut session = imap_connect(cfg).await?;
    let (_exists, uidvalidity) = imap_select_inbox(&mut session).await?;
    let resp = session.cmd("UID SEARCH ALL").await?;
    ImapSession::check_ok(&resp, "搜索邮件")?;
    let mut uids: Vec<u32> = Vec::new();
    for line in &resp.lines {
        if line.starts_with("* SEARCH") {
            uids = line[8..].split_whitespace().filter_map(|s| s.parse().ok()).collect();
        }
    }
    let start = uids.len().saturating_sub(limit);
    let mut out = Vec::new();
    for uid in &uids[start..] {
        let resp = session.cmd(&format!("UID FETCH {uid} (UID FLAGS INTERNALDATE BODY.PEEK[])")).await?;
        ImapSession::check_ok(&resp, "拉取邮件")?;
        let Some(raw) = resp.literal else { continue };
        let head = resp.lines.iter().find(|l| l.contains("FETCH")).cloned().unwrap_or_default();
        let flags = match (head.find("FLAGS ("), head.find(')')) {
            (Some(a), Some(b)) if b > a => head[a + 7..b].to_string(),
            _ => String::new(),
        };
        let internaldate = head.split("INTERNALDATE").nth(1)
            .and_then(|s| s.split('"').nth(1)).unwrap_or("").to_string();
        out.push(FetchedMail { uid: *uid, flags, internaldate, raw });
    }
    let _ = session.cmd("LOGOUT").await;
    Ok((uidvalidity, out))
}
fn extract_message_id(raw: &[u8]) -> String {
    let (headers, _) = split_headers(raw);
    header(&headers, "message-id").unwrap_or("")
        .trim().trim_start_matches('<').trim_end_matches('>').trim().to_string()
}
fn mail_date(raw: &[u8], internaldate: &str) -> String {
    let (headers, _) = split_headers(raw);
    if let Some(d) = header(&headers, "date") {
        if let Ok(dt) = chrono::DateTime::parse_from_rfc2822(d.trim()) {
            return dt.with_timezone(&Utc).to_rfc3339();
        }
    }
    if let Ok(dt) = chrono::DateTime::parse_from_str(internaldate, "%d-%b-%Y %H:%M:%S %z") {
        return dt.with_timezone(&Utc).to_rfc3339();
    }
    Utc::now().to_rfc3339()
}
async fn sync_external(db: &Db, account_id: &str) -> Result<SyncResult, String> {
    let cfg = resolve_external_config(db, account_id).await?;
    let result = async {
        let (uidvalidity, mails) = imap_fetch_recent(&cfg, 50).await?;
        let mut result = SyncResult { fetched: mails.len(), inserted: 0, skipped: 0 };
        let conn = db.lock().unwrap();
        for mail in &mails {
            let message_id = extract_message_id(&mail.raw);
            let ext_uid = format!("{uidvalidity}:{}", mail.uid);
            let dup: i64 = conn.query_row(
                "SELECT COUNT(*) FROM emails WHERE account_id=?1 AND ((?2<>'' AND message_id=?2) OR ext_uid=?3)",
                params![account_id, message_id, ext_uid], |r| r.get(0)).unwrap_or(0);
            if dup > 0 { result.skipped += 1; continue; }
            let parsed = parse_mail(&mail.raw);
            let (headers, _) = split_headers(&mail.raw);
            let to_addr = decode_header_value(header(&headers, "to").unwrap_or(&cfg.address));
            let e = Email {
                id: uuid::Uuid::new_v4().to_string(),
                account_id: account_id.to_string(),
                folder: "inbox".into(),
                from_name: if parsed.from_name.is_empty() { parsed.from_addr.clone() } else { parsed.from_name },
                from_addr: parsed.from_addr,
                to_addr,
                subject: parsed.subject,
                body: parsed.text.clone(),
                html_body: parsed.html,
                attachments: serde_json::Value::Array(parsed.attachments),
                snippet: parsed.text.chars().take(80).collect(),
                is_read: mail.flags.contains("\\Seen"),
                is_starred: mail.flags.contains("\\Flagged"),
                labels: vec![],
                delivery_status: "received".into(), delivery_error: String::new(),
                created_at: mail_date(&mail.raw, &mail.internaldate),
            };
            insert_email(&conn, &e);
            conn.execute("UPDATE emails SET message_id=?1, ext_uid=?2 WHERE id=?3",
                params![message_id, ext_uid, e.id]).unwrap();
            result.inserted += 1;
        }
        Ok::<SyncResult, String>(result)
    }.await;
    let conn = db.lock().unwrap();
    match &result {
        Ok(_) => {
            conn.execute("UPDATE accounts SET last_sync_at=?1, last_sync_error='' WHERE id=?2",
                params![Utc::now().to_rfc3339(), account_id]).unwrap();
        }
        Err(e) => {
            conn.execute("UPDATE accounts SET last_sync_error=?1 WHERE id=?2",
                params![e, account_id]).unwrap();
        }
    }
    result
}
async fn create_external_account(State(db): State<Db>, Json(req): Json<CreateExternalReq>) -> Result<Json<serde_json::Value>, ApiErr> {
    let provider = req.provider.trim().to_lowercase();
    if !["outlook", "gmail", "qq", "163", "custom"].contains(&provider.as_str()) {
        return Err(err(StatusCode::BAD_REQUEST, "不支持的服务商"));
    }
    let address = req.address.trim().to_lowercase();
    if !address.contains('@') || address.len() < 5 {
        return Err(err(StatusCode::BAD_REQUEST, "邮箱地址格式不正确"));
    }
    if req.password.is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "请填写授权码 / 应用专用密码"));
    }
    if req.imap_host.trim().is_empty() || req.smtp_host.trim().is_empty() || req.imap_port == 0 || req.smtp_port == 0 {
        return Err(err(StatusCode::BAD_REQUEST, "IMAP/SMTP 服务器地址和端口不能为空"));
    }
    if !["ssl", "starttls", "none"].contains(&req.smtp_security.as_str()) {
        return Err(err(StatusCode::BAD_REQUEST, "SMTP 加密方式不正确"));
    }
    {
        let conn = db.lock().unwrap();
        let dup: i64 = conn.query_row("SELECT COUNT(*) FROM accounts WHERE lower(address)=?1",
            params![address], |r| r.get(0)).unwrap_or(0);
        if dup > 0 { return Err(err(StatusCode::CONFLICT, "该邮箱账号已接入")); }
    }
    let cfg = ExternalConfig {
        address: address.clone(),
        username: req.username.clone().filter(|u| !u.trim().is_empty()).unwrap_or_else(|| address.clone()),
        password: req.password.clone(),
        imap_host: req.imap_host.trim().to_string(), imap_port: req.imap_port, imap_ssl: req.imap_ssl,
        smtp_host: req.smtp_host.trim().to_string(), smtp_port: req.smtp_port,
        smtp_security: req.smtp_security.clone(),
        auth_type: "password".into(), oauth_token: String::new(),
    };
    // 先验证 IMAP 登录 + 打开收件箱，失败把真实错误返回，不创建账号
    {
        let mut session = imap_connect(&cfg).await
            .map_err(|e| err(StatusCode::BAD_GATEWAY, &e))?;
        imap_select_inbox(&mut session).await
            .map_err(|e| err(StatusCode::BAD_GATEWAY, &e))?;
        let _ = session.cmd("LOGOUT").await;
    }
    let id = uuid::Uuid::new_v4().to_string();
    let now = Utc::now().to_rfc3339();
    {
        let conn = db.lock().unwrap();
        conn.execute(
            "INSERT INTO accounts(id,domain_id,address,password_hash,is_demo,created_at,kind,provider,imap_host,imap_port,imap_ssl,smtp_host,smtp_port,smtp_security,ext_username,ext_password_enc)
             VALUES(?1,NULL,?2,'',0,?3,'external',?4,?5,?6,?7,?8,?9,?10,?11,?12)",
            params![id, address, now, provider, cfg.imap_host, cfg.imap_port as i64, cfg.imap_ssl as i64,
                    cfg.smtp_host, cfg.smtp_port as i64, cfg.smtp_security, cfg.username,
                    encrypt_secret(&req.password)],
        ).map_err(|_| err(StatusCode::CONFLICT, "该邮箱账号已接入"))?;
    }
    // 接入时自动同步一次
    let (sync, sync_error) = match sync_external(&db, &id).await {
        Ok(r) => (Some(r), String::new()),
        Err(e) => (None, e),
    };
    let account = {
        let conn = db.lock().unwrap();
        conn.query_row(&format!("SELECT {ACCOUNT_COLS} FROM accounts WHERE id=?1"), params![id], row_to_account).unwrap()
    };
    Ok(Json(serde_json::json!({"account": account, "sync": sync, "sync_error": sync_error})))
}
async fn sync_account(State(db): State<Db>, Path(id): Path<String>) -> Result<Json<SyncResult>, ApiErr> {
    {
        let conn = db.lock().unwrap();
        let kind: String = conn.query_row("SELECT kind FROM accounts WHERE id=?1", params![id], |r| r.get(0))
            .map_err(|_| err(StatusCode::NOT_FOUND, "账号不存在"))?;
        if kind != "external" {
            return Err(err(StatusCode::BAD_REQUEST, "只有外部邮箱账号需要同步"));
        }
    }
    sync_external(&db, &id).await
        .map(Json)
        .map_err(|e| err(StatusCode::BAD_GATEWAY, &e))
}

// --- SMTP 提交发信（外部账号：465 SSL / 587 STARTTLS / 明文，AUTH LOGIN） ---
async fn read_reply_stream(stream: &mut tokio::net::TcpStream) -> Result<(u16, String), String> {
    // 逐字节读，避免 BufReader 预读吞掉 STARTTLS 升级后的 TLS 字节
    let mut text = String::new();
    loop {
        let mut line = Vec::new();
        loop {
            let mut b = [0u8; 1];
            let n = stream.read(&mut b).await.map_err(|e| format!("读取 SMTP 响应失败: {e}"))?;
            if n == 0 { return Err("对方服务器关闭了连接".into()); }
            line.push(b[0]);
            if b[0] == b'\n' { break; }
        }
        let line = String::from_utf8_lossy(&line).to_string();
        text.push_str(&line);
        let bytes = line.as_bytes();
        if bytes.len() >= 4 && bytes[3] == b' ' { break; }
        if bytes.len() < 4 { break; }
    }
    let code: u16 = text.get(..3).and_then(|s| s.parse().ok()).unwrap_or(0);
    Ok((code, text.trim().to_string()))
}
async fn smtp_submit(cfg: &ExternalConfig, msg: &Outgoing) -> Result<(), String> {
    let raw = build_message(&Outgoing {
        from_addr: msg.from_addr.clone(), to_addr: msg.to_addr.clone(),
        subject: msg.subject.clone(), body: msg.body.clone(), domain: None,
    })?;
    let mut stream = tcp_connect(&cfg.smtp_host, cfg.smtp_port).await?;
    let (mut reader, mut writer) = if cfg.smtp_security == "ssl" {
        wrap_tls(stream, &cfg.smtp_host).await?
    } else if cfg.smtp_security == "starttls" {
        let (code, text) = read_reply_stream(&mut stream).await?;
        if code != 220 { return Err(format!("SMTP 服务器拒绝连接: {text}")); }
        stream.write_all(format!("EHLO {}\r\n", mail_hostname()).as_bytes()).await
            .map_err(|e| format!("发送 SMTP 命令失败: {e}"))?;
        let (code, text) = read_reply_stream(&mut stream).await?;
        if code != 250 { return Err(format!("EHLO 被拒: {text}")); }
        stream.write_all(b"STARTTLS\r\n").await
            .map_err(|e| format!("发送 SMTP 命令失败: {e}"))?;
        let (code, text) = read_reply_stream(&mut stream).await?;
        if code != 220 { return Err(format!("STARTTLS 被拒: {text}")); }
        let (mut reader, mut writer) = wrap_tls(stream, &cfg.smtp_host).await?;
        writer.write_all(format!("EHLO {}\r\n", mail_hostname()).as_bytes()).await
            .map_err(|e| format!("发送 SMTP 命令失败: {e}"))?;
        let (code, text) = smtp_read_reply(&mut reader).await?;
        if code != 250 { return Err(format!("EHLO（TLS 后）被拒: {text}")); }
        return smtp_auth_and_send(&mut reader, &mut writer, cfg, msg, &raw).await;
    } else {
        split_plain(stream)
    };
    let (code, text) = smtp_read_reply(&mut reader).await?;
    if code != 220 { return Err(format!("SMTP 服务器拒绝连接: {text}")); }
    writer.write_all(format!("EHLO {}\r\n", mail_hostname()).as_bytes()).await
        .map_err(|e| format!("发送 SMTP 命令失败: {e}"))?;
    let (code, text) = smtp_read_reply(&mut reader).await?;
    if code != 250 { return Err(format!("EHLO 被拒: {text}")); }
    smtp_auth_and_send(&mut reader, &mut writer, cfg, msg, &raw).await
}
async fn smtp_auth_and_send(
    reader: &mut BoxRead, writer: &mut BoxWrite,
    cfg: &ExternalConfig, msg: &Outgoing, raw: &str,
) -> Result<(), String> {
    macro_rules! cmd {
        ($c:expr) => {
            writer.write_all($c.as_bytes()).await.map_err(|e| format!("发送 SMTP 命令失败: {e}"))?
        };
    }
    if cfg.auth_type == "oauth" {
        // AUTH XOAUTH2 + 初始响应 base64("user=<邮箱>\x01auth=Bearer <token>\x01\x01")
        let xoauth = B64.encode(format!("user={}\x01auth=Bearer {}\x01\x01", cfg.username, cfg.oauth_token));
        cmd!(format!("AUTH XOAUTH2 {xoauth}\r\n"));
        let (mut code, mut text) = smtp_read_reply(reader).await?;
        if code == 334 {
            // 服务器回错误挑战，按协议回空行再读最终结果
            cmd!("\r\n");
            let (c, t) = smtp_read_reply(reader).await?;
            code = c; text = t;
        }
        if code != 235 {
            return Err(format!("SMTP OAuth 认证失败，令牌可能已失效，请重新授权: {text}"));
        }
    } else {
        cmd!("AUTH LOGIN\r\n");
        let (code, text) = smtp_read_reply(reader).await?;
        if code != 334 { return Err(format!("SMTP 认证不被接受: {text}")); }
        cmd!(format!("{}\r\n", B64.encode(cfg.username.as_bytes())));
        let (code, text) = smtp_read_reply(reader).await?;
        if code != 334 { return Err(format!("SMTP 认证失败（用户名）: {text}")); }
        cmd!(format!("{}\r\n", B64.encode(cfg.password.as_bytes())));
        let (code, text) = smtp_read_reply(reader).await?;
        if code != 235 {
            return Err(format!("SMTP 认证失败，请确认授权码/应用专用密码正确: {text}"));
        }
    }
    cmd!(format!("MAIL FROM:<{}>\r\n", msg.from_addr));
    let (code, text) = smtp_read_reply(reader).await?;
    if code != 250 { return Err(format!("MAIL FROM 被拒: {text}")); }
    cmd!(format!("RCPT TO:<{}>\r\n", msg.to_addr));
    let (code, text) = smtp_read_reply(reader).await?;
    if code != 250 && code != 251 { return Err(format!("RCPT TO 被拒: {text}")); }
    cmd!("DATA\r\n");
    let (code, text) = smtp_read_reply(reader).await?;
    if code != 354 { return Err(format!("DATA 被拒: {text}")); }
    let stuffed = raw.replace("\r\n.", "\r\n..");
    writer.write_all(stuffed.as_bytes()).await.map_err(|e| format!("发送邮件内容失败: {e}"))?;
    if !stuffed.ends_with("\r\n") { writer.write_all(b"\r\n").await.ok(); }
    writer.write_all(b".\r\n").await.map_err(|e| format!("发送结束标记失败: {e}"))?;
    let (code, text) = smtp_read_reply(reader).await?;
    if code != 250 { return Err(format!("对方未接受邮件: {text}")); }
    let _ = writer.write_all(b"QUIT\r\n").await;
    Ok(())
}

// ---------- OAuth 接入（Google Gmail / Microsoft Outlook） ----------
// 授权码流程 + PKCE；IMAP/SMTP 走 XOAUTH2。QQ/163 无公开 OAuth 邮箱接入，仍用授权码。
// 应用凭据走环境变量，未配置时明确提示注册步骤，不假装能登录。
struct OAuthProvider {
    key: &'static str,        // google|microsoft（URL 路径）
    account_provider: &'static str, // gmail|outlook（accounts.provider）
    name: &'static str,
    client_id: String,
    client_secret: String,
    auth_endpoint: String,
    token_endpoint: String,
    userinfo_endpoint: String, // google 用；microsoft 从 id_token 取邮箱
    scope: String,
    imap_host: String, imap_port: u16, imap_ssl: bool,
    smtp_host: String, smtp_port: u16, smtp_security: String,
    setup_hint: &'static str,
}
fn env_or(key: &str, default: &str) -> String {
    std::env::var(key).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| default.to_string())
}
fn oauth_redirect_base() -> String {
    env_or("OAUTH_REDIRECT_BASE", "http://127.0.0.1:8787").trim_end_matches('/').to_string()
}
fn oauth_frontend_base() -> String {
    env_or("OAUTH_FRONTEND_BASE", "http://127.0.0.1:3000").trim_end_matches('/').to_string()
}
fn oauth_provider(key: &str) -> Option<OAuthProvider> {
    match key {
        "google" => Some(OAuthProvider {
            key: "google", account_provider: "gmail", name: "Google",
            client_id: env_or("GOOGLE_CLIENT_ID", ""),
            client_secret: env_or("GOOGLE_CLIENT_SECRET", ""),
            auth_endpoint: env_or("GOOGLE_AUTH_ENDPOINT", "https://accounts.google.com/o/oauth2/v2/auth"),
            token_endpoint: env_or("GOOGLE_TOKEN_ENDPOINT", "https://oauth2.googleapis.com/token"),
            userinfo_endpoint: env_or("GOOGLE_USERINFO_ENDPOINT", "https://openidconnect.googleapis.com/v1/userinfo"),
            scope: "https://mail.google.com/ openid email".into(),
            imap_host: env_or("GOOGLE_IMAP_HOST", "imap.gmail.com"),
            imap_port: env_or("GOOGLE_IMAP_PORT", "993").parse().unwrap_or(993),
            imap_ssl: env_or("GOOGLE_IMAP_SSL", "1") != "0",
            smtp_host: env_or("GOOGLE_SMTP_HOST", "smtp.gmail.com"),
            smtp_port: env_or("GOOGLE_SMTP_PORT", "465").parse().unwrap_or(465),
            smtp_security: env_or("GOOGLE_SMTP_SECURITY", "ssl"),
            setup_hint: "先去 Google Cloud Console 建项目 → 启用 Gmail API → OAuth 同意屏幕 → 凭据里建 OAuth 客户端（Web 应用），把回调地址填进去，再把 GOOGLE_CLIENT_ID / GOOGLE_CLIENT_SECRET 设到后端环境变量后重启。",
        }),
        "microsoft" => {
            let tenant = env_or("MICROSOFT_TENANT", "common");
            Some(OAuthProvider {
                key: "microsoft", account_provider: "outlook", name: "Microsoft",
                client_id: env_or("MICROSOFT_CLIENT_ID", ""),
                client_secret: env_or("MICROSOFT_CLIENT_SECRET", ""),
                auth_endpoint: env_or("MICROSOFT_AUTH_ENDPOINT", &format!("https://login.microsoftonline.com/{tenant}/oauth2/v2.0/authorize")),
                token_endpoint: env_or("MICROSOFT_TOKEN_ENDPOINT", &format!("https://login.microsoftonline.com/{tenant}/oauth2/v2.0/token")),
                userinfo_endpoint: env_or("MICROSOFT_USERINFO_ENDPOINT", ""),
                scope: "https://outlook.office.com/IMAP.AccessAsUser.All https://outlook.office.com/SMTP.Send offline_access openid email".into(),
                imap_host: env_or("MICROSOFT_IMAP_HOST", "outlook.office365.com"),
                imap_port: env_or("MICROSOFT_IMAP_PORT", "993").parse().unwrap_or(993),
                imap_ssl: env_or("MICROSOFT_IMAP_SSL", "1") != "0",
                smtp_host: env_or("MICROSOFT_SMTP_HOST", "smtp.office365.com"),
                smtp_port: env_or("MICROSOFT_SMTP_PORT", "587").parse().unwrap_or(587),
                smtp_security: env_or("MICROSOFT_SMTP_SECURITY", "starttls"),
                setup_hint: "先去 Azure 门户 → Microsoft Entra ID → 应用注册 → 新注册（账户类型选多租户+个人账户），添加 Web 平台并填回调地址，API 权限加 Office 365 Exchange Online 的 IMAP.AccessAsUser.All 与 SMTP.Send，建客户端密码，再把 MICROSOFT_CLIENT_ID / MICROSOFT_CLIENT_SECRET 设到后端环境变量后重启。",
            })
        }
        _ => None,
    }
}
impl OAuthProvider {
    fn configured(&self) -> bool { !self.client_id.is_empty() && !self.client_secret.is_empty() }
    fn redirect_uri(&self) -> String { format!("{}/api/oauth/{}/callback", oauth_redirect_base(), self.key) }
    fn not_configured_msg(&self) -> String {
        format!("{} OAuth 还没配置应用凭据，不能直接登录。{} 回调地址填：{}", self.name, self.setup_hint, self.redirect_uri())
    }
}
fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}
fn base64url(data: &[u8]) -> String {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    URL_SAFE_NO_PAD.encode(data)
}
fn random_token() -> String {
    let bytes: [u8; 32] = rand::random();
    base64url(&bytes)
}
async fn oauth_status() -> Json<serde_json::Value> {
    let one = |key: &str| {
        let p = oauth_provider(key).unwrap();
        serde_json::json!({
            "provider": p.key, "name": p.name, "configured": p.configured(),
            "redirect_uri": p.redirect_uri(),
            "hint": if p.configured() { String::new() } else { p.not_configured_msg() },
        })
    };
    Json(serde_json::json!({"google": one("google"), "microsoft": one("microsoft")}))
}
async fn oauth_start(State(db): State<Db>, Path(provider): Path<String>) -> Result<Json<serde_json::Value>, ApiErr> {
    let Some(p) = oauth_provider(&provider) else {
        return Err(err(StatusCode::NOT_FOUND, "不支持的 OAuth 服务商（只有 google / microsoft；QQ、163 请用授权码接入）"));
    };
    if !p.configured() {
        return Err(err(StatusCode::BAD_REQUEST, &p.not_configured_msg()));
    }
    let state = random_token();
    let verifier = random_token();
    let challenge = base64url(&Sha256::digest(verifier.as_bytes()));
    {
        let conn = db.lock().unwrap();
        // 清理过期 state（10 分钟）
        conn.execute("DELETE FROM oauth_states WHERE created_at < ?1",
            params![Utc::now().timestamp() - 600]).unwrap();
        conn.execute("INSERT INTO oauth_states(state,provider,code_verifier,created_at) VALUES(?1,?2,?3,?4)",
            params![state, p.key, verifier, Utc::now().timestamp()]).unwrap();
    }
    let mut url = format!(
        "{}?client_id={}&redirect_uri={}&response_type=code&scope={}&state={}&code_challenge={}&code_challenge_method=S256",
        p.auth_endpoint, url_encode(&p.client_id), url_encode(&p.redirect_uri()),
        url_encode(&p.scope), url_encode(&state), url_encode(&challenge),
    );
    if p.key == "google" {
        // 拿 refresh_token 必须 offline + consent
        url.push_str("&access_type=offline&prompt=consent");
    }
    Ok(Json(serde_json::json!({"url": url})))
}
fn http_client_for(url: &str) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder();
    if url.starts_with("http://127.0.0.1") || url.starts_with("http://localhost") {
        builder = builder.no_proxy();
    } else if let Ok(proxy) = std::env::var("HTTPS_PROXY").or_else(|_| std::env::var("https_proxy")) {
        if let Ok(pr) = reqwest::Proxy::all(&proxy) { builder = builder.proxy(pr); }
    }
    builder.timeout(std::time::Duration::from_secs(20)).build().map_err(|e| e.to_string())
}
async fn oauth_token_request(p: &OAuthProvider, form: &[(&str, &str)]) -> Result<serde_json::Value, String> {
    let body = form.iter()
        .map(|(k, v)| format!("{}={}", url_encode(k), url_encode(v)))
        .collect::<Vec<_>>().join("&");
    let resp = http_client_for(&p.token_endpoint)?
        .post(&p.token_endpoint)
        .header("content-type", "application/x-www-form-urlencoded")
        .body(body)
        .send().await.map_err(|e| format!("请求 {} token 端点失败: {e}", p.name))?;
    let status = resp.status();
    let text = resp.text().await.map_err(|e| format!("读取 token 响应失败: {e}"))?;
    let json: serde_json::Value = serde_json::from_str(&text)
        .map_err(|_| format!("token 端点返回非 JSON（HTTP {status}）: {}", text.chars().take(200).collect::<String>()))?;
    if !status.is_success() {
        let detail = json.get("error_description").and_then(|v| v.as_str())
            .or_else(|| json.get("error").and_then(|v| v.as_str()))
            .unwrap_or("未知错误");
        return Err(format!("{} token 交换失败（HTTP {status}）: {detail}", p.name));
    }
    Ok(json)
}
fn email_from_id_token(id_token: &str) -> Option<String> {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let payload = id_token.split('.').nth(1)?;
    let bytes = URL_SAFE_NO_PAD.decode(payload).ok()?;
    let claims: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    claims.get("email").and_then(|v| v.as_str())
        .or_else(|| claims.get("preferred_username").and_then(|v| v.as_str()))
        .map(|s| s.to_lowercase())
}
#[derive(Deserialize, Default)]
struct OAuthCallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
}
fn oauth_redirect(params: &[(&str, &str)]) -> axum::response::Redirect {
    let qs = params.iter()
        .map(|(k, v)| format!("{}={}", url_encode(k), url_encode(v)))
        .collect::<Vec<_>>().join("&");
    axum::response::Redirect::to(&format!("{}/?{qs}", oauth_frontend_base()))
}
async fn oauth_callback(
    State(db): State<Db>, Path(provider): Path<String>, Query(q): Query<OAuthCallbackQuery>,
) -> axum::response::Redirect {
    let fail = |msg: String| oauth_redirect(&[("oauth", "error"), ("message", &msg)]);
    let Some(p) = oauth_provider(&provider) else {
        return fail("不支持的 OAuth 服务商".into());
    };
    if let Some(e) = &q.error {
        let desc = q.error_description.clone().unwrap_or_default();
        return fail(format!("{} 授权被拒绝: {e} {desc}", p.name).trim().to_string());
    }
    let (Some(code), Some(state)) = (q.code.clone(), q.state.clone()) else {
        return fail("OAuth 回调缺少 code 或 state".into());
    };
    // 校验 state（一次性，10 分钟有效），取回 PKCE verifier
    let verifier: Option<String> = {
        let conn = db.lock().unwrap();
        let row = conn.query_row(
            "SELECT code_verifier FROM oauth_states WHERE state=?1 AND provider=?2 AND created_at>=?3",
            params![state, p.key, Utc::now().timestamp() - 600], |r| r.get(0)).ok();
        conn.execute("DELETE FROM oauth_states WHERE state=?1", params![state]).unwrap();
        row
    };
    let Some(verifier) = verifier else {
        return fail("OAuth state 校验失败（可能已过期或被篡改），请重新点登录".into());
    };
    if !p.configured() {
        return fail(p.not_configured_msg());
    }
    let redirect_uri = p.redirect_uri();
    let token = match oauth_token_request(&p, &[
        ("grant_type", "authorization_code"),
        ("code", &code),
        ("redirect_uri", &redirect_uri),
        ("client_id", &p.client_id),
        ("client_secret", &p.client_secret),
        ("code_verifier", &verifier),
    ]).await {
        Ok(t) => t,
        Err(e) => return fail(e),
    };
    let access_token = token.get("access_token").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let refresh_token = token.get("refresh_token").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let expires_in = token.get("expires_in").and_then(|v| v.as_i64()).unwrap_or(3600);
    if access_token.is_empty() {
        return fail(format!("{} token 响应里没有 access_token", p.name));
    }
    if refresh_token.is_empty() {
        return fail(format!("{} 没有返回 refresh_token，无法长期同步；请撤销应用授权后重新登录", p.name));
    }
    // 拿邮箱地址：Google 查 userinfo，Microsoft 解析 id_token
    let email = if p.key == "google" {
        let resp = http_client_for(&p.userinfo_endpoint)
            .and_then(|c| Ok(c.get(&p.userinfo_endpoint).header("authorization", format!("Bearer {access_token}"))));
        match resp {
            Ok(req) => match req.send().await {
                Ok(r) => {
                    let status = r.status();
                    match r.json::<serde_json::Value>().await {
                        Ok(j) if status.is_success() => j.get("email").and_then(|v| v.as_str()).map(|s| s.to_lowercase()),
                        Ok(j) => return fail(format!("获取 Google 邮箱地址失败（HTTP {status}）: {}", j)),
                        Err(e) => return fail(format!("获取 Google 邮箱地址失败: {e}")),
                    }
                }
                Err(e) => return fail(format!("请求 Google userinfo 失败: {e}")),
            },
            Err(e) => return fail(e),
        }
    } else {
        token.get("id_token").and_then(|v| v.as_str()).and_then(email_from_id_token)
    };
    let Some(address) = email.filter(|e| e.contains('@')) else {
        return fail(format!("没能从 {} 拿到邮箱地址", p.name));
    };
    // 建账号或更新已有 OAuth 账号的令牌
    let now = Utc::now().to_rfc3339();
    let expires_at = Utc::now().timestamp() + expires_in;
    let account_id = {
        let conn = db.lock().unwrap();
        let existing: Option<(String, String, String)> = conn.query_row(
            "SELECT id,kind,auth_type FROM accounts WHERE lower(address)=?1",
            params![address], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).ok();
        match existing {
            Some((id, kind, auth_type)) => {
                if kind != "external" || auth_type != "oauth" {
                    return fail(format!("邮箱 {address} 已用其他方式接入，先在设置里删除该账号再用 OAuth 登录"));
                }
                conn.execute(
                    "UPDATE accounts SET provider=?1, imap_host=?2, imap_port=?3, imap_ssl=?4, smtp_host=?5, smtp_port=?6, smtp_security=?7, ext_username=?8, oauth_access_token_enc=?9, oauth_refresh_token_enc=?10, oauth_expires_at=?11 WHERE id=?12",
                    params![p.account_provider, p.imap_host, p.imap_port as i64, p.imap_ssl as i64,
                            p.smtp_host, p.smtp_port as i64, p.smtp_security, address,
                            encrypt_secret(&access_token), encrypt_secret(&refresh_token), expires_at, id],
                ).unwrap();
                id
            }
            None => {
                let id = uuid::Uuid::new_v4().to_string();
                conn.execute(
                    "INSERT INTO accounts(id,domain_id,address,password_hash,is_demo,created_at,kind,provider,imap_host,imap_port,imap_ssl,smtp_host,smtp_port,smtp_security,ext_username,ext_password_enc,auth_type,oauth_access_token_enc,oauth_refresh_token_enc,oauth_expires_at)
                     VALUES(?1,NULL,?2,'',0,?3,'external',?4,?5,?6,?7,?8,?9,?10,?2,'','oauth',?11,?12,?13)",
                    params![id, address, now, p.account_provider, p.imap_host, p.imap_port as i64, p.imap_ssl as i64,
                            p.smtp_host, p.smtp_port as i64, p.smtp_security,
                            encrypt_secret(&access_token), encrypt_secret(&refresh_token), expires_at],
                ).unwrap();
                id
            }
        }
    };
    // 自动同步一次，失败也跳回前端并显示真实原因（账号已建好，可重新授权/手动同步）
    match sync_external(&db, &account_id).await {
        Ok(r) => oauth_redirect(&[
            ("oauth", "success"), ("provider", p.key), ("address", &address),
            ("account_id", &account_id), ("inserted", &r.inserted.to_string()),
        ]),
        Err(e) => oauth_redirect(&[
            ("oauth", "success"), ("provider", p.key), ("address", &address),
            ("account_id", &account_id),
            ("message", &format!("账号已接入，但首次同步失败：{e}")),
        ]),
    }
}
/// 取外部账号配置；OAuth 账号确保 access_token 未过期（过期用 refresh_token 刷新并回存）
async fn resolve_external_config(db: &Db, account_id: &str) -> Result<ExternalConfig, String> {
    let (mut cfg, provider_key, access_enc, refresh_enc, expires_at) = {
        let conn = db.lock().unwrap();
        let cfg = load_external_config(&conn, account_id).ok_or("不是外部邮箱账号")?;
        let (provider, access_enc, refresh_enc, expires_at): (String, String, String, i64) = conn.query_row(
            "SELECT provider,oauth_access_token_enc,oauth_refresh_token_enc,oauth_expires_at FROM accounts WHERE id=?1",
            params![account_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        ).map_err(|_| "账号不存在".to_string())?;
        let provider_key = match provider.as_str() {
            "gmail" => "google",
            "outlook" => "microsoft",
            _ => "",
        };
        (cfg, provider_key, access_enc, refresh_enc, expires_at)
    };
    if cfg.auth_type != "oauth" {
        return Ok(cfg);
    }
    let now = Utc::now().timestamp();
    if expires_at > now + 60 {
        cfg.oauth_token = decrypt_secret(&access_enc)
            .map_err(|e| format!("OAuth 令牌解密失败，请重新授权: {e}"))?;
        return Ok(cfg);
    }
    // 过期（或临近过期）：刷新
    let Some(p) = oauth_provider(provider_key) else {
        return Err("OAuth 服务商未知，请重新授权".into());
    };
    if !p.configured() {
        return Err(format!("OAuth 令牌已过期且 {} 应用凭据未配置，无法刷新，请配置后重新授权", p.name));
    }
    let refresh_token = decrypt_secret(&refresh_enc)
        .map_err(|e| format!("OAuth refresh_token 解密失败，请重新授权: {e}"))?;
    if refresh_token.is_empty() {
        return Err("没有保存 refresh_token，请重新授权".into());
    }
    let token = oauth_token_request(&p, &[
        ("grant_type", "refresh_token"),
        ("refresh_token", &refresh_token),
        ("client_id", &p.client_id),
        ("client_secret", &p.client_secret),
    ]).await.map_err(|e| format!("OAuth 令牌刷新失败，请重新授权: {e}"))?;
    let access_token = token.get("access_token").and_then(|v| v.as_str()).unwrap_or("").to_string();
    if access_token.is_empty() {
        return Err("OAuth 刷新响应里没有 access_token，请重新授权".into());
    }
    let expires_in = token.get("expires_in").and_then(|v| v.as_i64()).unwrap_or(3600);
    let new_refresh = token.get("refresh_token").and_then(|v| v.as_str()).unwrap_or(&refresh_token).to_string();
    {
        let conn = db.lock().unwrap();
        conn.execute(
            "UPDATE accounts SET oauth_access_token_enc=?1, oauth_refresh_token_enc=?2, oauth_expires_at=?3 WHERE id=?4",
            params![encrypt_secret(&access_token), encrypt_secret(&new_refresh),
                    Utc::now().timestamp() + expires_in, account_id],
        ).unwrap();
    }
    cfg.oauth_token = access_token;
    Ok(cfg)
}

// ---------- 邮件 API ----------
async fn health() -> Json<serde_json::Value> { Json(serde_json::json!({"ok": true})) }

async fn list_emails(State(db): State<Db>, Query(q): Query<ListQuery>) -> Json<Vec<Email>> {
    let conn = db.lock().unwrap();
    let mut sql = format!("SELECT {COLS} FROM emails WHERE 1=1");
    let mut args: Vec<String> = vec![];
    if let Some(a) = &q.account_id { sql += " AND account_id=?"; args.push(a.clone()); }
    if q.starred == Some(true) {
        sql += " AND is_starred=1 AND folder NOT IN ('trash','spam')";
    } else if let Some(f) = &q.folder {
        sql += " AND folder=?"; args.push(f.clone());
    }
    if q.unread == Some(true) { sql += " AND is_read=0"; }
    if let Some(l) = &q.label { sql += " AND labels LIKE ?"; args.push(format!("%\"{l}\"%")); }
    if let Some(s) = &q.q {
        if !s.trim().is_empty() {
            sql += " AND (from_name LIKE ? OR from_addr LIKE ? OR subject LIKE ? OR body LIKE ?)";
            for _ in 0..4 { args.push(format!("%{s}%")); }
        }
    }
    sql += " ORDER BY created_at DESC";
    let mut stmt = conn.prepare(&sql).unwrap();
    let rows = stmt.query_map(rusqlite::params_from_iter(args.iter()), row_to_email).unwrap();
    Json(rows.filter_map(|r| r.ok()).collect())
}
async fn get_email(State(db): State<Db>, Path(id): Path<String>) -> Result<Json<Email>, StatusCode> {
    let conn = db.lock().unwrap();
    conn.query_row(&format!("SELECT {COLS} FROM emails WHERE id=?1"), params![id], row_to_email)
        .map(Json).map_err(|_| StatusCode::NOT_FOUND)
}
async fn compose(State(db): State<Db>, Json(req): Json<ComposeReq>) -> Result<Json<Email>, ApiErr> {
    // 发件账号：指定则用它，否则用第一个非演示账号，再否则演示账号
    let (account_id, from_addr, domain_info) = {
        let conn = db.lock().unwrap();
        let row: Option<(String, String, Option<String>)> = match &req.from_account_id {
            Some(id) => conn.query_row(
                "SELECT id,address,domain_id FROM accounts WHERE id=?1", params![id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).ok(),
            None => conn.query_row(
                "SELECT id,address,domain_id FROM accounts ORDER BY is_demo, created_at LIMIT 1", [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).ok(),
        };
        let (account_id, from_addr, domain_id) = row
            .ok_or_else(|| err(StatusCode::BAD_REQUEST, "没有可用的发件账号，先在设置里添加域名和邮箱账号"))?;
        let domain_info = domain_id.and_then(|did| {
            conn.query_row(
                "SELECT name,dkim_selector,dkim_private_key FROM domains WHERE id=?1", params![did],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))).ok()
        });
        (account_id, from_addr, domain_info)
    };
    // 外部账号：取 SMTP 提交配置（授权码/token 解密后使用，不回显）；OAuth 过期自动刷新
    let external = match resolve_external_config(&db, &account_id).await {
        Ok(cfg) => Some(cfg),
        Err(e) => {
            // 不是外部账号时 resolve 返回该错误，忽略走本地发信；OAuth 刷新失败则如实记录
            if e.contains("重新授权") {
                let email = Email {
                    id: uuid::Uuid::new_v4().to_string(), account_id: account_id.clone(),
                    folder: if req.draft { "drafts".into() } else { "sent".into() },
                    from_name: "我".into(), from_addr: from_addr.clone(),
                    to_addr: req.to_addr.clone(), subject: req.subject.clone(), body: req.body.clone(),
                    html_body: String::new(), attachments: serde_json::json!([]),
                    snippet: req.body.chars().take(80).collect(),
                    is_read: true, is_starred: false, labels: vec![],
                    delivery_status: if req.draft { "draft".into() } else { "failed".into() },
                    delivery_error: if req.draft { String::new() } else { e },
                    created_at: Utc::now().to_rfc3339(),
                };
                let conn = db.lock().unwrap();
                insert_email(&conn, &email);
                return Ok(Json(email));
            }
            None
        }
    };
    let mut email = Email {
        id: uuid::Uuid::new_v4().to_string(),
        account_id,
        folder: if req.draft { "drafts".into() } else { "sent".into() },
        from_name: "我".into(),
        from_addr: from_addr.clone(),
        to_addr: req.to_addr.clone(),
        subject: req.subject.clone(),
        body: req.body.clone(),
        html_body: String::new(),
        attachments: serde_json::json!([]),
        snippet: req.body.chars().take(80).collect(),
        is_read: true, is_starred: false, labels: vec![],
        delivery_status: if req.draft { "draft".into() } else { "sent".into() },
        delivery_error: String::new(),
        created_at: Utc::now().to_rfc3339(),
    };
    if !req.draft {
        let outgoing = Outgoing {
            from_addr, to_addr: req.to_addr, subject: req.subject, body: req.body,
            domain: domain_info,
        };
        let send_result = match &external {
            Some(cfg) => smtp_submit(cfg, &outgoing).await,
            None => send_outgoing(&outgoing).await,
        };
        match send_result {
            Ok(()) => {}
            Err(e) => {
                email.delivery_status = "failed".into();
                email.delivery_error = e;
            }
        }
    }
    {
        let conn = db.lock().unwrap();
        insert_email(&conn, &email);
    }
    Ok(Json(email))
}
async fn patch_email(State(db): State<Db>, Path(id): Path<String>, Json(req): Json<PatchReq>) -> Result<Json<Email>, StatusCode> {
    let conn = db.lock().unwrap();
    if let Some(v) = req.is_read { conn.execute("UPDATE emails SET is_read=?1 WHERE id=?2", params![v as i64, id]).unwrap(); }
    if let Some(v) = req.is_starred { conn.execute("UPDATE emails SET is_starred=?1 WHERE id=?2", params![v as i64, id]).unwrap(); }
    if let Some(f) = req.folder { conn.execute("UPDATE emails SET folder=?1 WHERE id=?2", params![f, id]).unwrap(); }
    conn.query_row(&format!("SELECT {COLS} FROM emails WHERE id=?1"), params![id], row_to_email)
        .map(Json).map_err(|_| StatusCode::NOT_FOUND)
}
async fn delete_email(State(db): State<Db>, Path(id): Path<String>) -> StatusCode {
    let conn = db.lock().unwrap();
    let folder: Result<String, _> = conn.query_row("SELECT folder FROM emails WHERE id=?1", params![id], |r| r.get(0));
    match folder {
        Ok(f) if f == "trash" => { conn.execute("DELETE FROM emails WHERE id=?1", params![id]).unwrap(); }
        Ok(_) => { conn.execute("UPDATE emails SET folder='trash' WHERE id=?1", params![id]).unwrap(); }
        Err(_) => return StatusCode::NOT_FOUND,
    }
    StatusCode::NO_CONTENT
}
async fn folders(State(db): State<Db>, Query(q): Query<AccountQuery>) -> Json<Vec<FolderInfo>> {
    let conn = db.lock().unwrap();
    let account = q.account_id.unwrap_or_default();
    let defs = [("inbox","收件箱"),("starred","星标邮件"),("drafts","草稿箱"),("sent","已发送"),("archive","已归档"),("snoozed","稍后提醒"),("trash","已删除"),("spam","垃圾邮件")];
    Json(defs.iter().map(|(k, n)| {
        let (count, unread): (i64, i64) = if *k == "starred" {
            conn.query_row("SELECT COUNT(*), COALESCE(SUM(is_read=0),0) FROM emails WHERE is_starred=1 AND folder NOT IN ('trash','spam') AND (?1='' OR account_id=?1)", params![account], |r| Ok((r.get(0)?, r.get(1)?))).unwrap()
        } else {
            conn.query_row("SELECT COUNT(*), COALESCE(SUM(is_read=0),0) FROM emails WHERE folder=?1 AND (?2='' OR account_id=?2)", params![k, account], |r| Ok((r.get(0)?, r.get(1)?))).unwrap()
        };
        FolderInfo { key: k.to_string(), name: n.to_string(), count, unread }
    }).collect())
}
async fn labels(State(db): State<Db>, Query(q): Query<AccountQuery>) -> Json<Vec<LabelInfo>> {
    let conn = db.lock().unwrap();
    let account = q.account_id.unwrap_or_default();
    let mut stmt = conn.prepare("SELECT key,name,color FROM labels").unwrap();
    let base: Vec<(String,String,String)> = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().filter_map(|r| r.ok()).collect();
    Json(base.into_iter().map(|(k, n, c)| {
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM emails WHERE labels LIKE ?1 AND (?2='' OR account_id=?2)",
            params![format!("%\"{k}\"%"), account], |r| r.get(0)).unwrap();
        LabelInfo { key: k, name: n, color: c, count }
    }).collect())
}

#[tokio::main]
async fn main() {
    let db_path = std::env::var("DATABASE_PATH").unwrap_or_else(|_| "mail.db".into());
    let conn = Connection::open(&db_path).expect("open sqlite");
    init_db(&conn);
    init_admin(&conn);
    let db: Db = Arc::new(Mutex::new(conn));
    // SMTP 入站与 API 同进程
    tokio::spawn(run_smtp_server(db.clone()));
    // 带凭据的 CORS：本地前端 :3000 跨源调后端 :8787 时 fetch 带 cookie，
    // 必须 allow_credentials + 反射具体 Origin（不能用 *）；同源部署（nginx）不受影响。
    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::mirror_request())
        .allow_methods(AllowMethods::mirror_request())
        .allow_headers(AllowHeaders::mirror_request())
        .allow_credentials(true);
    let app = Router::new()
        .route("/api/auth/login", axum::routing::post(auth_login))
        .route("/api/auth/logout", axum::routing::post(auth_logout))
        .route("/api/auth/me", get(auth_me))
        .route("/api/auth/change-password", axum::routing::post(auth_change_password))
        .route("/api/health", get(health))
        .route("/api/domains", get(list_domains).post(create_domain))
        .route("/api/domains/{id}", axum::routing::delete(delete_domain))
        .route("/api/domains/{id}/verify", axum::routing::post(verify_domain))
        .route("/api/accounts", get(list_accounts).post(create_account))
        .route("/api/accounts/external", axum::routing::post(create_external_account))
        .route("/api/accounts/{id}/sync", axum::routing::post(sync_account))
        .route("/api/oauth/status", get(oauth_status))
        .route("/api/oauth/{provider}/start", get(oauth_start))
        .route("/api/oauth/{provider}/callback", get(oauth_callback))
        .route("/api/accounts/{id}", axum::routing::delete(delete_account))
        .route("/api/emails", get(list_emails).post(compose))
        .route("/api/emails/{id}", get(get_email).patch(patch_email).delete(delete_email))
        .route("/api/folders", get(folders))
        .route("/api/labels", get(labels))
        .layer(middleware::from_fn_with_state(db.clone(), require_auth))
        .layer(cors)
        .with_state(db);
    let port: u16 = std::env::var("PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(8787);
    let bind = std::env::var("API_BIND").unwrap_or_else(|_| "127.0.0.1".into());
    let listener = tokio::net::TcpListener::bind((bind.as_str(), port)).await.unwrap();
    println!("mail-backend listening on http://{bind}:{port} (db: {db_path})");
    axum::serve(listener, app).await.unwrap();
}
