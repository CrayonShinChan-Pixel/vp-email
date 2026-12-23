use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    routing::get,
    Json, Router,
};
use chrono::Utc;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use tower_http::cors::{Any, CorsLayer};

type Db = Arc<Mutex<Connection>>;

#[derive(Serialize, Deserialize, Clone)]
struct Email {
    id: String,
    folder: String, // inbox|sent|drafts|archive|trash|spam|snoozed
    from_name: String,
    from_addr: String,
    to_addr: String,
    subject: String,
    body: String,
    snippet: String,
    is_read: bool,
    is_starred: bool,
    labels: Vec<String>,
    created_at: String,
}

#[derive(Serialize)]
struct FolderInfo { key: String, name: String, count: i64, unread: i64 }
#[derive(Serialize)]
struct LabelInfo { key: String, name: String, color: String, count: i64 }

#[derive(Deserialize, Default)]
struct ListQuery {
    folder: Option<String>,
    label: Option<String>,
    starred: Option<bool>,
    unread: Option<bool>,
    q: Option<String>,
}

#[derive(Deserialize)]
struct ComposeReq {
    to_addr: String,
    subject: String,
    body: String,
    #[serde(default)]
    draft: bool,
}

#[derive(Deserialize, Default)]
struct PatchReq {
    is_read: Option<bool>,
    is_starred: Option<bool>,
    folder: Option<String>,
}

fn row_to_email(r: &rusqlite::Row) -> rusqlite::Result<Email> {
    let labels: String = r.get(10)?;
    Ok(Email {
        id: r.get(0)?, folder: r.get(1)?, from_name: r.get(2)?, from_addr: r.get(3)?,
        to_addr: r.get(4)?, subject: r.get(5)?, body: r.get(6)?, snippet: r.get(7)?,
        is_read: r.get::<_, i64>(8)? != 0, is_starred: r.get::<_, i64>(9)? != 0,
        labels: serde_json::from_str(&labels).unwrap_or_default(), created_at: r.get(11)?,
    })
}
const COLS: &str = "id,folder,from_name,from_addr,to_addr,subject,body,snippet,is_read,is_starred,labels,created_at";

fn init_db(conn: &Connection) {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS emails(
            id TEXT PRIMARY KEY, folder TEXT NOT NULL, from_name TEXT, from_addr TEXT,
            to_addr TEXT, subject TEXT, body TEXT, snippet TEXT,
            is_read INTEGER DEFAULT 0, is_starred INTEGER DEFAULT 0,
            labels TEXT DEFAULT '[]', created_at TEXT);
         CREATE TABLE IF NOT EXISTS labels(key TEXT PRIMARY KEY, name TEXT, color TEXT);",
    ).unwrap();
    for (k, n, c) in [("personal","个人","#22c55e"),("spam","垃圾邮件","#ef4444"),("work","工作","#3b82f6"),("archived","已存档","#6b7280"),("important","重要","#f97316")] {
        conn.execute("INSERT OR IGNORE INTO labels VALUES(?1,?2,?3)", params![k, n, c]).unwrap();
    }
    let count: i64 = conn.query_row("SELECT COUNT(*) FROM emails", [], |r| r.get(0)).unwrap();
    if count > 0 { return; }
    // 种子数据：不同文件夹 / 标签 / 星标 / 未读；snoozed、spam 保持为空以展示空状态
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
        let snippet: String = body.chars().take(80).collect();
        conn.execute(
            &format!("INSERT INTO emails({COLS}) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)"),
            params![uuid::Uuid::new_v4().to_string(), folder, from_name, from_addr, to, subject, body, snippet, read as i64, starred as i64, labels, ts],
        ).unwrap();
    }
}

async fn health() -> Json<serde_json::Value> { Json(serde_json::json!({"ok": true})) }

async fn list_emails(State(db): State<Db>, Query(q): Query<ListQuery>) -> Json<Vec<Email>> {
    let conn = db.lock().unwrap();
    let mut sql = format!("SELECT {COLS} FROM emails WHERE 1=1");
    let mut args: Vec<String> = vec![];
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

async fn compose(State(db): State<Db>, Json(req): Json<ComposeReq>) -> Json<Email> {
    let folder = if req.draft { "drafts" } else { "sent" };
    let snippet: String = req.body.chars().take(80).collect();
    let email = Email {
        id: uuid::Uuid::new_v4().to_string(), folder: folder.into(),
        from_name: "我".into(), from_addr: "vip18@seemail.example".into(),
        to_addr: req.to_addr, subject: req.subject, body: req.body, snippet,
        is_read: true, is_starred: false, labels: vec![],
        created_at: Utc::now().to_rfc3339(),
    };
    let conn = db.lock().unwrap();
    conn.execute(&format!("INSERT INTO emails({COLS}) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)"),
        params![email.id, email.folder, email.from_name, email.from_addr, email.to_addr, email.subject,
                email.body, email.snippet, 1, 0, "[]", email.created_at]).unwrap();
    Json(email)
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
    // 已在已删除里则彻底删除，否则移入已删除
    let folder: Result<String, _> = conn.query_row("SELECT folder FROM emails WHERE id=?1", params![id], |r| r.get(0));
    match folder {
        Ok(f) if f == "trash" => { conn.execute("DELETE FROM emails WHERE id=?1", params![id]).unwrap(); }
        Ok(_) => { conn.execute("UPDATE emails SET folder='trash' WHERE id=?1", params![id]).unwrap(); }
        Err(_) => return StatusCode::NOT_FOUND,
    }
    StatusCode::NO_CONTENT
}

async fn folders(State(db): State<Db>) -> Json<Vec<FolderInfo>> {
    let conn = db.lock().unwrap();
    let defs = [("inbox","收件箱"),("starred","星标邮件"),("drafts","草稿箱"),("sent","已发送"),("archive","已归档"),("snoozed","稍后提醒"),("trash","已删除"),("spam","垃圾邮件")];
    Json(defs.iter().map(|(k, n)| {
        let (count, unread): (i64, i64) = if *k == "starred" {
            conn.query_row("SELECT COUNT(*), COALESCE(SUM(is_read=0),0) FROM emails WHERE is_starred=1 AND folder NOT IN ('trash','spam')", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap()
        } else {
            conn.query_row("SELECT COUNT(*), COALESCE(SUM(is_read=0),0) FROM emails WHERE folder=?1", params![k], |r| Ok((r.get(0)?, r.get(1)?))).unwrap()
        };
        FolderInfo { key: k.to_string(), name: n.to_string(), count, unread }
    }).collect())
}

async fn labels(State(db): State<Db>) -> Json<Vec<LabelInfo>> {
    let conn = db.lock().unwrap();
    let mut stmt = conn.prepare("SELECT key,name,color FROM labels").unwrap();
    let base: Vec<(String,String,String)> = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().filter_map(|r| r.ok()).collect();
    Json(base.into_iter().map(|(k, n, c)| {
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM emails WHERE labels LIKE ?1", params![format!("%\"{k}\"%")], |r| r.get(0)).unwrap();
        LabelInfo { key: k, name: n, color: c, count }
    }).collect())
}

#[tokio::main]
async fn main() {
    let db_path = std::env::var("DATABASE_PATH").unwrap_or_else(|_| "mail.db".into());
    let conn = Connection::open(&db_path).expect("open sqlite");
    init_db(&conn);
    let db: Db = Arc::new(Mutex::new(conn));
    let cors = CorsLayer::new().allow_origin(Any).allow_methods(Any).allow_headers(Any);
    let app = Router::new()
        .route("/api/health", get(health))
        .route("/api/emails", get(list_emails).post(compose))
        .route("/api/emails/{id}", get(get_email).patch(patch_email).delete(delete_email))
        .route("/api/folders", get(folders))
        .route("/api/labels", get(labels))
        .layer(cors)
        .with_state(db);
    let port: u16 = std::env::var("PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(8787);
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.unwrap();
    println!("mail-backend listening on http://127.0.0.1:{port} (db: {db_path})");
    axum::serve(listener, app).await.unwrap();
}
