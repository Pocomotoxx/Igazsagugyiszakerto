use chrono::Local;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;
use std::path::PathBuf;
use tauri::{Emitter, Manager};

mod cardsign;
mod cdp;
mod evidence;
mod export;
mod history;
mod integrity;
mod platforms;
mod pdfcap;
mod provenance;
mod shot;
mod release;
mod story;

/// A megszakított sentinel-navigáció hosztja: így jut vissza az oldal szövege IPC nélkül.
const SENTINEL_HOST: &str = "irbr-scrape.invalid";

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                if let Ok(v) = u8::from_str_radix(&input[i + 1..i + 3], 16) {
                    out.push(v);
                    i += 3;
                    continue;
                }
                out.push(b'%');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Case {
    pub id: i64,
    pub title: String,
    pub description: String,
    pub deadline: String,
    pub status: String,
    pub preliminary_opinion: String,
    pub final_opinion: String,
    pub report_status: String,
    pub finalizable: String,
    pub open_questions: String,
    pub closed_points: String,
    pub created_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct AuditLog {
    pub id: i64,
    pub case_id: i64,
    pub timestamp: String,
    pub action_type: String,
    pub query: String,
    pub details: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Source {
    pub id: i64,
    pub case_id: i64,
    pub search_run_id: Option<i64>,
    pub title: String,
    pub url: String,
    pub original_url: String,
    pub archived_url: String,
    pub snapshot_timestamp: String,
    pub archive_kind: String,
    pub tier: i32,
    pub content: String,
    pub file_path: String,
    pub hash: String,
    pub timestamp: String,
    pub source_status: String,
    pub priority_level: i32,
    pub usability_decision: String,
    pub proof_summary: String,
    pub reviewer_name: String,
    pub reviewed_at: String,
    pub relevance_note: String,
    pub probative_value: String,
    pub missing_points: String,
    /// "teljes_oldal", "kijelolt_szoveg", "kepkivagas" vagy üres (régi rekord, ismeretlen).
    pub capture_kind: String,
    pub capture_truncated: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct SearchRun {
    pub id: i64,
    pub case_id: i64,
    pub created_at: String,
    pub summary: String,
    pub base_query: String,
    pub engine: String,
    pub tier_filter: i32,
    pub plan_count: i32,
    pub result_count: i32,
    pub note: String,
}

pub struct DbState {
    pub db_path: String,
}

fn get_connection(db_path: &str) -> Result<Connection, String> {
    let conn = Connection::open(db_path).map_err(|e| format!("Adatbázis megnyitási hiba: {e}"))?;
    let _ = conn.pragma_update(None, "foreign_keys", "ON");
    let _ = conn.busy_timeout(std::time::Duration::from_millis(5000));
    Ok(conn)
}

fn init_schema(conn: &Connection) -> Result<(), String> {
    conn.execute(
        "CREATE TABLE IF NOT EXISTS cases (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            title TEXT NOT NULL,
            description TEXT,
            deadline TEXT,
            status TEXT,
            preliminary_opinion TEXT NOT NULL DEFAULT '',
            final_opinion TEXT NOT NULL DEFAULT '',
            report_status TEXT NOT NULL DEFAULT 'tervezet',
            finalizable TEXT NOT NULL DEFAULT 'nem',
            open_questions TEXT NOT NULL DEFAULT '',
            closed_points TEXT NOT NULL DEFAULT '',
            created_at TEXT
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    conn.execute(
        "CREATE TABLE IF NOT EXISTS audit_logs (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            case_id INTEGER,
            timestamp TEXT,
            action_type TEXT,
            query TEXT,
            details TEXT
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    conn.execute(
        "CREATE TABLE IF NOT EXISTS sources (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            case_id INTEGER,
            search_run_id INTEGER,
            title TEXT,
            url TEXT,
            original_url TEXT NOT NULL DEFAULT '',
            archived_url TEXT NOT NULL DEFAULT '',
            snapshot_timestamp TEXT NOT NULL DEFAULT '',
            archive_kind TEXT NOT NULL DEFAULT 'live',
            tier INTEGER,
            content TEXT,
            file_path TEXT,
            hash TEXT,
            timestamp TEXT,
            source_status TEXT NOT NULL DEFAULT 'nyers',
            priority_level INTEGER NOT NULL DEFAULT 2,
            usability_decision TEXT NOT NULL DEFAULT 'hatteranyag',
            proof_summary TEXT NOT NULL DEFAULT '',
            reviewer_name TEXT NOT NULL DEFAULT '',
            reviewed_at TEXT NOT NULL DEFAULT '',
            relevance_note TEXT NOT NULL DEFAULT '',
            probative_value TEXT NOT NULL DEFAULT '',
            missing_points TEXT NOT NULL DEFAULT ''
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    conn.execute(
        "CREATE TABLE IF NOT EXISTS search_runs (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            case_id INTEGER NOT NULL,
            created_at TEXT NOT NULL,
            summary TEXT NOT NULL,
            base_query TEXT NOT NULL,
            engine TEXT NOT NULL,
            tier_filter INTEGER NOT NULL,
            plan_count INTEGER NOT NULL,
            result_count INTEGER NOT NULL,
            note TEXT NOT NULL DEFAULT ''
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    conn.execute(
        "CREATE TABLE IF NOT EXISTS run_results (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            run_id INTEGER NOT NULL,
            url_key TEXT NOT NULL,
            url TEXT NOT NULL,
            title TEXT NOT NULL DEFAULT '',
            tier INTEGER NOT NULL DEFAULT 3,
            source_type TEXT NOT NULL DEFAULT '',
            query_used TEXT NOT NULL DEFAULT '',
            published_at TEXT NOT NULL DEFAULT '',
            evidence_level TEXT NOT NULL DEFAULT '',
            story_id INTEGER NOT NULL DEFAULT 0
        )",
        [],
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_run_results_run_id ON run_results(run_id)",
        [],
    )
    .map_err(|e| e.to_string())?;

    conn.execute(
        "CREATE TABLE IF NOT EXISTS app_settings (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        )",
        [],
    )
    .map_err(|e| e.to_string())?;

    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_sources_case_id ON sources(case_id)",
        [],
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_audit_logs_case_id ON audit_logs(case_id)",
        [],
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_search_runs_case_id ON search_runs(case_id)",
        [],
    )
    .map_err(|e| e.to_string())?;

    migrate_schema(conn)?;

    Ok(())
}

const RUN_RESULTS_DDL: &str = "CREATE TABLE IF NOT EXISTS run_results (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    run_id INTEGER NOT NULL,
    url_key TEXT NOT NULL,
    url TEXT NOT NULL,
    title TEXT NOT NULL DEFAULT '',
    tier INTEGER NOT NULL DEFAULT 3,
    source_type TEXT NOT NULL DEFAULT '',
    query_used TEXT NOT NULL DEFAULT '',
    published_at TEXT NOT NULL DEFAULT '',
    evidence_level TEXT NOT NULL DEFAULT '',
    story_id INTEGER NOT NULL DEFAULT 0
)";

const REPORT_VERSIONS_DDL: &str = "CREATE TABLE IF NOT EXISTS report_versions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    case_id INTEGER NOT NULL,
    version INTEGER NOT NULL,
    approved_by TEXT NOT NULL,
    approved_at TEXT NOT NULL,
    final_opinion TEXT NOT NULL,
    snapshot TEXT NOT NULL,
    snapshot_hash TEXT NOT NULL,
    content TEXT NOT NULL,
    content_hash TEXT NOT NULL,
    file_path TEXT NOT NULL DEFAULT '',
    UNIQUE(case_id, version)
)";

const SCHEMA_VERSION: i64 = 4;

/// true, ha a `table` tartalmazza a `column` oszlopot. A `table`/`column`
/// kizárólag kódban rögzített literál lehet (nincs felhasználói input) → nincs SQLi.
fn table_has_column(conn: &Connection, table: &str, column: &str) -> Result<bool, String> {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .map_err(|e| e.to_string())?;
    let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let name: String = row.get(1).map_err(|e| e.to_string())?;
        if name == column {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Hozzáadja az oszlopot, ha hiányzik. A valódi hibák propagálnak (nincs elnyelés).
fn add_column_if_missing(
    conn: &Connection,
    table: &str,
    column: &str,
    column_def: &str,
) -> Result<(), String> {
    if table_has_column(conn, table, column)? {
        return Ok(());
    }
    conn.execute(
        &format!("ALTER TABLE {table} ADD COLUMN {column} {column_def}"),
        [],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Verziózott, determinisztikus séma-migráció. A `PRAGMA user_version` kapun áll:
/// ha a DB már a célverzión van, nem végez séma-műveletet.
fn migrate_schema(conn: &Connection) -> Result<(), String> {
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(|e| e.to_string())?;
    if version >= SCHEMA_VERSION {
        return Ok(());
    }

    for (col, def) in [
        ("preliminary_opinion", "TEXT NOT NULL DEFAULT ''"),
        ("final_opinion", "TEXT NOT NULL DEFAULT ''"),
        ("report_status", "TEXT NOT NULL DEFAULT 'tervezet'"),
        ("finalizable", "TEXT NOT NULL DEFAULT 'nem'"),
        ("open_questions", "TEXT NOT NULL DEFAULT ''"),
        ("closed_points", "TEXT NOT NULL DEFAULT ''"),
    ] {
        add_column_if_missing(conn, "cases", col, def)?;
    }

    add_column_if_missing(conn, "sources", "search_run_id", "INTEGER")?;
    for (col, def) in [
        ("original_url", "TEXT NOT NULL DEFAULT ''"),
        ("archived_url", "TEXT NOT NULL DEFAULT ''"),
        ("snapshot_timestamp", "TEXT NOT NULL DEFAULT ''"),
        ("archive_kind", "TEXT NOT NULL DEFAULT 'live'"),
        ("source_status", "TEXT NOT NULL DEFAULT 'nyers'"),
        ("priority_level", "INTEGER NOT NULL DEFAULT 2"),
        ("usability_decision", "TEXT NOT NULL DEFAULT 'hatteranyag'"),
        ("proof_summary", "TEXT NOT NULL DEFAULT ''"),
        ("reviewer_name", "TEXT NOT NULL DEFAULT ''"),
        ("reviewed_at", "TEXT NOT NULL DEFAULT ''"),
        ("relevance_note", "TEXT NOT NULL DEFAULT ''"),
        ("probative_value", "TEXT NOT NULL DEFAULT ''"),
        ("missing_points", "TEXT NOT NULL DEFAULT ''"),
    ] {
        add_column_if_missing(conn, "sources", col, def)?;
    }

    add_column_if_missing(conn, "search_runs", "note", "TEXT NOT NULL DEFAULT ''")?;

    // v2: szolgáltatói idők, forrás-állapot mátrix
    for (col, def) in [
        ("published_at", "TEXT NOT NULL DEFAULT ''"),
        ("modified_at", "TEXT NOT NULL DEFAULT ''"),
        ("time_source", "TEXT NOT NULL DEFAULT ''"),
    ] {
        add_column_if_missing(conn, "sources", col, def)?;
    }
    add_column_if_missing(conn, "search_runs", "health", "TEXT NOT NULL DEFAULT '[]'")?;

    // v3: rögzítés módja, kiadott riportverziók, ügyhatárok (triggerek)
    add_column_if_missing(conn, "sources", "capture_kind", "TEXT NOT NULL DEFAULT ''")?;
    add_column_if_missing(conn, "sources", "capture_truncated", "INTEGER NOT NULL DEFAULT 0")?;
    conn.execute(RUN_RESULTS_DDL, []).map_err(|e| e.to_string())?;
    conn.execute(REPORT_VERSIONS_DDL, []).map_err(|e| e.to_string())?;
    integrity::install_triggers(conn)?;
    // a régi, ellentmondó rekordokat nem javítjuk, hanem auditbejegyzésben felsoroljuk
    let timestamp = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    integrity::log_legacy_mismatches(conn, &timestamp)?;

    // v4: aláírt, láncolt bizonyíték-napló és időbélyegek
    evidence::install_schema(conn)?;

    conn.pragma_update(None, "user_version", SCHEMA_VERSION)
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn archive_dir_for(db_path: &str) -> PathBuf {
    Path::new(db_path)
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("archive")
}

/// Az ügy saját almappája az archívumban: `ugy_<id>_<ekezet-nelkuli-cim>`; ha már van `ugy_<id>_*`, azt használja.
fn case_dir_for(db_path: &str, case_id: i64) -> Result<PathBuf, String> {
    let base = archive_dir_for(db_path);
    let prefix = format!("ugy_{case_id}_");
    if let Ok(entries) = fs::read_dir(&base) {
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().starts_with(&prefix) && entry.path().is_dir() {
                return Ok(entry.path());
            }
        }
    }
    let title: String = get_connection(db_path)
        .ok()
        .and_then(|c| c.query_row("SELECT title FROM cases WHERE id = ?1", params![case_id], |r| r.get(0)).ok())
        .unwrap_or_default();
    let dir = base.join(format!("{prefix}{}", slugify(&title)));
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

fn slugify(title: &str) -> String {
    let mut out = String::new();
    for ch in title.chars() {
        let mapped = match ch {
            'á' | 'Á' => 'a', 'é' | 'É' => 'e', 'í' | 'Í' => 'i',
            'ó' | 'Ó' | 'ö' | 'Ö' | 'ő' | 'Ő' => 'o',
            'ú' | 'Ú' | 'ü' | 'Ü' | 'ű' | 'Ű' => 'u',
            c if c.is_ascii_alphanumeric() => c.to_ascii_lowercase(),
            _ => '-',
        };
        if mapped == '-' && (out.is_empty() || out.ends_with('-')) {
            continue;
        }
        out.push(mapped);
        if out.len() >= 40 {
            break;
        }
    }
    let out = out.trim_end_matches('-').to_string();
    if out.is_empty() { "nevtelen".to_string() } else { out }
}

/// true, ha a `candidate` az archive mappán belül van (kanonizált út-összevetés, SEC-3).
fn is_within_archive(db_path: &str, candidate: &str) -> bool {
    let base = match archive_dir_for(db_path).canonicalize() {
        Ok(b) => b,
        Err(_) => return false,
    };
    match Path::new(candidate).canonicalize() {
        Ok(c) => c.starts_with(&base),
        Err(_) => false,
    }
}

fn log_action(
    db_path: &str,
    case_id: i64,
    action_type: &str,
    query: &str,
    details: &str,
) -> Result<(), String> {
    let conn = get_connection(db_path)?;
    let timestamp = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();

    conn.execute(
        "INSERT INTO audit_logs (case_id, timestamp, action_type, query, details) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![case_id, timestamp, action_type, query, details],
    )
    .map_err(|e| e.to_string())?;

    Ok(())
}

fn url_encode(input: &str) -> String {
    let mut encoded = String::new();

    for byte in input.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(*byte as char)
            }
            b' ' => encoded.push('+'),
            _ => encoded.push_str(&format!("%{:02X}", byte)),
        }
    }

    encoded
}

fn detect_archive_metadata(url: &str) -> (String, String, String) {
    let trimmed = url.trim();

    if let Some(rest) = trimmed.strip_prefix("https://web.archive.org/web/") {
        let mut parts = rest.splitn(2, '/');
        let snapshot = parts.next().unwrap_or("").trim().to_string();
        let archived_part = parts.next().unwrap_or("").trim();
        let normalized_original = if archived_part.starts_with("http://")
            || archived_part.starts_with("https://")
        {
            archived_part.to_string()
        } else if archived_part.is_empty() {
            String::new()
        } else {
            format!("https://{archived_part}")
        };

        return (
            normalized_original,
            trimmed.to_string(),
            if snapshot == "*" { String::new() } else { snapshot },
        );
    }

    (trimmed.to_string(), String::new(), String::new())
}

#[derive(Serialize)]
struct PlatformInfo {
    id: &'static str,
    label: &'static str,
    kind: &'static str,
    group: &'static str,
    domains: Vec<&'static str>,
}

#[tauri::command]
fn list_platforms() -> Vec<PlatformInfo> {
    platforms::PLATFORMS
        .iter()
        .map(|p| PlatformInfo {
            id: p.id,
            label: p.label,
            kind: match p.kind {
                platforms::Kind::Engine => "kereső",
                platforms::Kind::Site => "domain",
            },
            group: p.group,
            domains: p.domains.to_vec(),
        })
        .collect()
}

#[tauri::command]
fn init_db(state: tauri::State<'_, DbState>) -> Result<String, String> {
    let conn = get_connection(&state.db_path)?;
    init_schema(&conn)?;
    Ok("Adatbázis sikeresen inicializálva.".to_string())
}

#[tauri::command]
fn get_cases(state: tauri::State<'_, DbState>) -> Result<Vec<Case>, String> {
    let conn = get_connection(&state.db_path)?;
    let mut stmt = conn
        .prepare(
            "SELECT id, title, description, deadline, status, created_at,
                    preliminary_opinion, final_opinion, report_status, finalizable, open_questions, closed_points
             FROM cases
             ORDER BY id DESC",
        )
        .map_err(|e| e.to_string())?;

    let case_iter = stmt
        .query_map([], |row| {
            Ok(Case {
                id: row.get(0)?,
                title: row.get(1)?,
                description: row.get(2)?,
                deadline: row.get(3)?,
                status: row.get(4)?,
                created_at: row.get(5)?,
                preliminary_opinion: row.get(6)?,
                final_opinion: row.get(7)?,
                report_status: row.get(8)?,
                finalizable: row.get(9)?,
                open_questions: row.get(10)?,
                closed_points: row.get(11)?,
            })
        })
        .map_err(|e| e.to_string())?;

    let mut cases = Vec::new();
    for item in case_iter {
        cases.push(item.map_err(|e| e.to_string())?);
    }
    Ok(cases)
}

#[tauri::command]
fn create_case(
    state: tauri::State<'_, DbState>,
    title: String,
    description: String,
    deadline: String,
) -> Result<i64, String> {
    let conn = get_connection(&state.db_path)?;
    let created_at = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let status = "Aktív".to_string();

    conn.execute(
        "INSERT INTO cases (title, description, deadline, status, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![title, description, deadline, status, created_at],
    )
    .map_err(|e| e.to_string())?;

    let id = conn.last_insert_rowid();
    log_action(
        &state.db_path,
        id,
        "case_creation",
        &title,
        "Új ügy létrehozva a keresési és forrásértékelési workflow-hoz.",
    )?;

    Ok(id)
}

#[tauri::command]
fn update_case_opinions(
    state: tauri::State<'_, DbState>,
    id: i64,
    preliminary_opinion: String,
    final_opinion: String,
    report_status: String,
    finalizable: String,
    open_questions: String,
    closed_points: String,
) -> Result<String, String> {
    let conn = get_connection(&state.db_path)?;

    let title: String = conn
        .query_row(
            "SELECT title FROM cases WHERE id = ?1",
            params![id],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())?;

    // A véglegesített állapot egyetlen, a háttérrendszerben érvényesített szabályból következik:
    // a felület kerülőútján (vagy hibás kliensből) sem menthető ellentmondó véglegesítés.
    if report_status == "veglegesitett" {
        let issues = release::finalization_issues(
            &conn,
            &archive_dir_for(&state.db_path),
            id,
            &release::Opinion {
                final_opinion: &final_opinion,
                finalizable: &finalizable,
                open_questions: &open_questions,
            },
            true,
        )?;
        if !issues.is_empty() {
            return Err(format!(
                "A „véglegesített” állapot nem menthető: {}",
                issues.join(" | ")
            ));
        }
    }

    conn.execute(
        "UPDATE cases
         SET preliminary_opinion = ?1, final_opinion = ?2, report_status = ?3,
             finalizable = ?4, open_questions = ?5, closed_points = ?6
         WHERE id = ?7",
        params![
            preliminary_opinion,
            final_opinion,
            report_status,
            finalizable,
            open_questions,
            closed_points,
            id
        ],
    )
    .map_err(|e| e.to_string())?;

    log_action(
        &state.db_path,
        id,
        "case_opinion_update",
        &title,
        &format!(
            "Ügy álláspont és lezárási státusz frissítve. Riport: {}, véglegesíthető: {}.",
            report_status, finalizable
        ),
    )?;

    Ok("Ügy álláspontjai mentve.".to_string())
}

fn remove_case(db_path: &str, id: i64) -> Result<String, String> {
    let mut conn = get_connection(db_path)?;

    let file_paths: Vec<String> = {
        let mut stmt = conn
            .prepare("SELECT file_path FROM sources WHERE case_id = ?1 AND file_path != ''")
            .map_err(|e| e.to_string())?;
        let iter = stmt
            .query_map(params![id], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        iter.filter_map(|item| item.ok()).collect()
    };

    let report_files: Vec<String> = {
        let mut stmt = conn
            .prepare("SELECT file_path FROM report_versions WHERE case_id = ?1 AND file_path != ''")
            .map_err(|e| e.to_string())?;
        let iter = stmt
            .query_map(params![id], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        iter.filter_map(|item| item.ok()).collect()
    };

    let tx = conn.transaction().map_err(|e| e.to_string())?;
    // az ügy sora előbb törlődik: ez engedi a kiadott verziók törlését (azok egyébként védettek)
    tx.execute("DELETE FROM cases WHERE id = ?1", params![id])
        .map_err(|e| e.to_string())?;
    tx.execute(
        "DELETE FROM run_results WHERE run_id IN (SELECT id FROM search_runs WHERE case_id = ?1)",
        params![id],
    )
    .map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM report_versions WHERE case_id = ?1", params![id])
        .map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM sources WHERE case_id = ?1", params![id])
        .map_err(|e| e.to_string())?;
    evidence::delete_case_rows(&tx, id)?;
    tx.execute("DELETE FROM audit_logs WHERE case_id = ?1", params![id])
        .map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM search_runs WHERE case_id = ?1", params![id])
        .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;

    let mut failed_files = 0usize;
    for path in report_files.iter() {
        match fs::remove_file(path) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => failed_files += 1,
        }
    }
    for path in &file_paths {
        if !is_within_archive(db_path, path) {
            let _ = log_action(
                db_path,
                id,
                "case_file_delete_skipped_out_of_scope",
                path,
                "Törlés kihagyva: a fájl az archive mappán kívül esik.",
            );
            continue;
        }
        // képkivágásnál a forrás mellett két képfájl is van (nézet, kivágás)
        let (view, cut) = shot::sibling_paths(path);
        let _ = fs::remove_file(view);
        let _ = fs::remove_file(cut);
        let _ = fs::remove_file(pdfcap::pdf_path(path));
        match fs::remove_file(path) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => failed_files += 1,
        }
    }

    // az ügy üres almappája is megszűnik (remove_dir csak üreset töröl)
    for path in &file_paths {
        if let Some(parent) = Path::new(path).parent() {
            if parent != archive_dir_for(db_path) && parent.starts_with(archive_dir_for(db_path)) {
                let _ = fs::remove_dir(parent);
            }
        }
    }

    if failed_files > 0 {
        return Ok(format!(
            "Ügy és kapcsolódó adatok törölve. {failed_files} archivált fájl törlése nem sikerült, ezek kézzel távolíthatók el az archive mappából."
        ));
    }

    Ok("Ügy és kapcsolódó adatok törölve. A korábban kézzel mentett riport-tervezetek és exportok (reports/, exports/ mappa) nem törlődtek.".to_string())
}

#[tauri::command]
fn delete_case(state: tauri::State<'_, DbState>, id: i64) -> Result<String, String> {
    remove_case(&state.db_path, id)
}

#[derive(Serialize, Debug, PartialEq)]
pub struct SourceFile {
    pub kind: String,
    pub label: String,
    pub path: String,
    pub name: String,
}

/// A forráshoz tartozó, ténylegesen létező archív fájlok (szöveg, nézet-kép, kivágás, PDF).
fn source_files_for(db_path: &str, file_path: &str) -> Vec<SourceFile> {
    if file_path.is_empty() || !is_within_archive(db_path, file_path) {
        return Vec::new();
    }
    let (view, crop) = shot::sibling_paths(file_path);
    let candidates = [
        ("pdf", "PDF", pdfcap::pdf_path(file_path)),
        ("kivagas", "Kivágott kép", crop),
        ("nezet", "Teljes nézet (kép)", view),
        ("szoveg", "Szöveges mentés", file_path.to_string()),
    ];
    candidates
        .into_iter()
        .filter(|(_, _, p)| Path::new(p).is_file() && is_within_archive(db_path, p))
        .map(|(kind, label, p)| SourceFile {
            kind: kind.to_string(),
            label: label.to_string(),
            name: Path::new(&p).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            path: p,
        })
        .collect()
}

#[tauri::command]
fn list_source_files(state: tauri::State<'_, DbState>, source_id: i64) -> Result<Vec<SourceFile>, String> {
    let conn = get_connection(&state.db_path)?;
    let file_path: String = conn
        .query_row("SELECT file_path FROM sources WHERE id = ?1", params![source_id], |r| r.get(0))
        .map_err(|e| format!("A forrás nem található: {e}"))?;
    Ok(source_files_for(&state.db_path, &file_path))
}

/// Egy archív fájl másolása a felhasználó által választott helyre (az eredeti érintetlen marad).
#[tauri::command]
fn export_source_file(state: tauri::State<'_, DbState>, source_id: i64, kind: String, dest: String) -> Result<String, String> {
    let conn = get_connection(&state.db_path)?;
    let file_path: String = conn
        .query_row("SELECT file_path FROM sources WHERE id = ?1", params![source_id], |r| r.get(0))
        .map_err(|e| format!("A forrás nem található: {e}"))?;
    copy_source_file(&state.db_path, &file_path, &kind, &dest)
}

fn copy_source_file(db_path: &str, file_path: &str, kind: &str, dest: &str) -> Result<String, String> {
    let file = source_files_for(db_path, file_path)
        .into_iter()
        .find(|f| f.kind == kind)
        .ok_or_else(|| "Ez a fájl nem található az archívumban.".to_string())?;
    if dest.trim().is_empty() {
        return Err("Nincs megadva célhely.".to_string());
    }
    let dest_dir = Path::new(dest).parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
    if is_within_archive(db_path, dest) || is_within_archive(db_path, &dest_dir) {
        return Err("A célhely nem lehet az archív mappa.".to_string());
    }
    fs::copy(&file.path, dest).map_err(|e| format!("A másolás nem sikerült: {e}"))?;
    Ok(dest.to_string())
}

#[tauri::command]
fn get_sources(state: tauri::State<'_, DbState>, case_id: i64) -> Result<Vec<Source>, String> {
    let conn = get_connection(&state.db_path)?;
    let mut stmt = conn
        .prepare(
            "SELECT id, case_id, search_run_id, title, url, original_url, archived_url, snapshot_timestamp, archive_kind, tier, content, file_path, hash, timestamp,
                    source_status, priority_level, usability_decision, proof_summary, reviewer_name, reviewed_at,
                    relevance_note, probative_value, missing_points, capture_kind, capture_truncated
             FROM sources
             WHERE case_id = ?1
             ORDER BY priority_level ASC, id DESC",
        )
        .map_err(|e| e.to_string())?;

    let iter = stmt
        .query_map(params![case_id], |row| {
            Ok(Source {
                id: row.get(0)?,
                case_id: row.get(1)?,
                search_run_id: row.get(2)?,
                title: row.get(3)?,
                url: row.get(4)?,
                original_url: row.get(5)?,
                archived_url: row.get(6)?,
                snapshot_timestamp: row.get(7)?,
                archive_kind: row.get(8)?,
                tier: row.get(9)?,
                content: row.get(10)?,
                file_path: row.get(11)?,
                hash: row.get(12)?,
                timestamp: row.get(13)?,
                source_status: row.get(14)?,
                priority_level: row.get(15)?,
                usability_decision: row.get(16)?,
                proof_summary: row.get(17)?,
                reviewer_name: row.get(18)?,
                reviewed_at: row.get(19)?,
                relevance_note: row.get(20)?,
                probative_value: row.get(21)?,
                missing_points: row.get(22)?,
                capture_kind: row.get::<_, Option<String>>(23)?.unwrap_or_default(),
                capture_truncated: row.get::<_, Option<i64>>(24)?.unwrap_or(0) != 0,
            })
        })
        .map_err(|e| e.to_string())?;

    let mut sources = Vec::new();
    for item in iter {
        sources.push(item.map_err(|e| e.to_string())?);
    }
    Ok(sources)
}

#[tauri::command]
fn delete_source(state: tauri::State<'_, DbState>, id: i64) -> Result<String, String> {
    let conn = get_connection(&state.db_path)?;

    let (case_id, file_path): (i64, String) = conn
        .query_row(
            "SELECT case_id, file_path FROM sources WHERE id = ?1",
            params![id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|e| e.to_string())?;

    if !file_path.is_empty() {
        if is_within_archive(&state.db_path, &file_path) {
            let (view, cut) = shot::sibling_paths(&file_path);
            let _ = fs::remove_file(view);
            let _ = fs::remove_file(cut);
            let _ = fs::remove_file(pdfcap::pdf_path(&file_path));
            match fs::remove_file(&file_path) {
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    log_action(
                        &state.db_path,
                        case_id,
                        "source_deletion_error",
                        &id.to_string(),
                        &format!("Forrásfájl törlése sikertelen: {file_path}. Hiba: {error}"),
                    )?;
                    return Err(format!("A forrásfájl törlése sikertelen: {error}"));
                }
            }
        } else {
            log_action(
                &state.db_path,
                case_id,
                "source_file_delete_skipped_out_of_scope",
                &id.to_string(),
                &format!("Törlés kihagyva: a fájl az archive mappán kívül esik: {file_path}"),
            )?;
        }
    }

    conn.execute("DELETE FROM sources WHERE id = ?1", params![id])
        .map_err(|e| e.to_string())?;

    log_action(
        &state.db_path,
        case_id,
        "source_deletion",
        &id.to_string(),
        "Archivált forrás törölve.",
    )?;

    Ok("Forrás törölve.".to_string())
}

#[tauri::command]
fn get_audit_logs(state: tauri::State<'_, DbState>, case_id: i64) -> Result<Vec<AuditLog>, String> {
    let conn = get_connection(&state.db_path)?;
    let mut stmt = conn
        .prepare(
            "SELECT id, case_id, timestamp, action_type, query, details
             FROM audit_logs
             WHERE case_id = ?1
             ORDER BY id DESC",
        )
        .map_err(|e| e.to_string())?;

    let iter = stmt
        .query_map(params![case_id], |row| {
            Ok(AuditLog {
                id: row.get(0)?,
                case_id: row.get(1)?,
                timestamp: row.get(2)?,
                action_type: row.get(3)?,
                query: row.get(4)?,
                details: row.get(5)?,
            })
        })
        .map_err(|e| e.to_string())?;

    let mut logs = Vec::new();
    for item in iter {
        logs.push(item.map_err(|e| e.to_string())?);
    }
    Ok(logs)
}

#[tauri::command]
fn get_search_runs(
    state: tauri::State<'_, DbState>,
    case_id: i64,
) -> Result<Vec<SearchRun>, String> {
    let conn = get_connection(&state.db_path)?;
    let mut stmt = conn
        .prepare(
            "SELECT id, case_id, created_at, summary, base_query, engine, tier_filter, plan_count, result_count
                   , note
             FROM search_runs
             WHERE case_id = ?1
             ORDER BY id DESC",
        )
        .map_err(|e| e.to_string())?;

    let iter = stmt
        .query_map(params![case_id], |row| {
            Ok(SearchRun {
                id: row.get(0)?,
                case_id: row.get(1)?,
                created_at: row.get(2)?,
                summary: row.get(3)?,
                base_query: row.get(4)?,
                engine: row.get(5)?,
                tier_filter: row.get(6)?,
                plan_count: row.get(7)?,
                result_count: row.get(8)?,
                note: row.get(9)?,
            })
        })
        .map_err(|e| e.to_string())?;

    let mut runs = Vec::new();
    for item in iter {
        runs.push(item.map_err(|e| e.to_string())?);
    }
    Ok(runs)
}

#[tauri::command]
fn verify_evidence(state: tauri::State<'_, DbState>, case_id: i64) -> Result<evidence::VerifyReport, String> {
    let conn = get_connection(&state.db_path)?;
    integrity::ensure_case_exists(&conn, case_id)?;
    evidence::verify(&conn, case_id)
}

#[tauri::command]
async fn timestamp_evidence(
    state: tauri::State<'_, DbState>,
    case_id: i64,
    tsa_url: String,
) -> Result<evidence::TimestampInfo, String> {
    let db_path = state.db_path.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let conn = get_connection(&db_path)?;
        integrity::ensure_case_exists(&conn, case_id)?;
        let info = evidence::timestamp_head(&conn, case_id, tsa_url.trim())?;
        log_action(&db_path, case_id, "evidence_timestamp", tsa_url.trim(), &format!("Időbélyeg a(z) {}. bejegyzésig, a TSA ideje: {}", info.head_seq, info.gen_time))?;
        Ok(info)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(Serialize, Debug)]
struct CardSignResult {
    json_path: String,
    signature_path: String,
    signer: cardsign::SignerInfo,
    head_seq: i64,
}

type Signer = dyn Fn(&[u8]) -> Result<(Vec<u8>, cardsign::SignerInfo), String>;
type SigVerifier = dyn Fn(&[u8], &[u8]) -> Result<cardsign::SignerInfo, String>;

/// A bizonyíték-napló exportjának aláírása a szakértő kártyájával (CMS, különálló .p7s).
/// Az aláíró és az ellenőrző cserélhető, hogy a tesztek ne nyissanak tanúsítvány-választó ablakot.
fn sign_log_with_card(db_path: &str, case_id: i64, signer_fn: &Signer, verifier_fn: &SigVerifier) -> Result<CardSignResult, String> {
    let conn = get_connection(db_path)?;
    integrity::ensure_case_exists(&conn, case_id)?;
    let report = evidence::verify(&conn, case_id)?;
    if report.entries == 0 {
        return Err("Az ügyben még nincs naplózott rögzítés, nincs mit aláírni.".into());
    }
    if !report.ok {
        return Err("A lánc ellenőrzése eltérést jelzett; aláírás előtt tisztázni kell (Lánc ellenőrzése).".into());
    }
    let json_path = evidence::export_package(&conn, case_id, &archive_dir_for(db_path))?;
    let data = fs::read(&json_path).map_err(|e| e.to_string())?;
    let (signature, signer) = signer_fn(&data)?;
    // az elkészült aláírást azonnal ellenőrizzük is
    verifier_fn(&data, &signature)?;
    let signature_path = format!("{json_path}.p7s");
    shot::write_new(&signature_path, &signature)?;
    let head_seq = report.entries;
    let logged = evidence::load_or_create_key(db_path).and_then(|key| {
        evidence::append(
            &conn,
            &key,
            case_id,
            "card_signed",
            None,
            serde_json::json!({
                "json_file": json_path,
                "json_sha256": shot::sha256_hex(&data),
                "signature_file": signature_path,
                "signature_sha256": shot::sha256_hex(&signature),
                "signature_format": "CMS (PKCS#7), különálló aláírás, SHA-256",
                "signer_subject": signer.subject,
                "signer_issuer": signer.issuer,
                "signer_cert_sha256": signer.cert_sha256,
                "chain_head_seq": head_seq,
                "chain_head_hash": report.head_hash,
                "signed_at_utc": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            }),
        )
    });
    if let Err(error) = logged {
        let _ = fs::remove_file(&signature_path);
        return Err(format!("Az aláírás naplózása nem sikerült: {error}"));
    }
    let _ = log_action(db_path, case_id, "evidence_card_signed", &signer.subject, &format!("A bizonyíték-napló aláírva kártyával a(z) {head_seq}. bejegyzésig. Aláíró: {}", signer.subject));
    Ok(CardSignResult { json_path, signature_path, signer, head_seq })
}

#[tauri::command]
async fn sign_evidence_with_card(state: tauri::State<'_, DbState>, case_id: i64) -> Result<CardSignResult, String> {
    let db_path = state.db_path.clone();
    tauri::async_runtime::spawn_blocking(move || sign_log_with_card(&db_path, case_id, &cardsign::sign_detached, &cardsign::verify_detached))
        .await
        .map_err(|e| e.to_string())?
}

#[derive(Serialize)]
struct CardSignatureCheck {
    seq: i64,
    ok: bool,
    signer: String,
    signed_at: String,
    message: String,
}

/// A naplóban rögzített kártyás aláírások újraellenőrzése (az aláírt fájl és az aláírás is megvan,
/// a hash egyezik, és az aláírás érvényes). A tanúsítvány megbízhatóságát nem vizsgálja.
fn check_card_signatures(conn: &Connection, case_id: i64, verifier_fn: &SigVerifier) -> Result<Vec<CardSignatureCheck>, String> {
    let mut stmt = conn
        .prepare("SELECT seq, payload FROM evidence_log WHERE case_id = ?1 AND event_type = 'card_signed' ORDER BY seq")
        .map_err(|e| e.to_string())?;
    let rows: Vec<(i64, String)> = stmt
        .query_map(params![case_id], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(|e| e.to_string())?
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for (seq, payload) in rows {
        let value: serde_json::Value = serde_json::from_str(&payload).unwrap_or_default();
        let text = |key: &str| value.get(key).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let signer = text("signer_subject");
        let signed_at = text("signed_at_utc");
        let result = (|| -> Result<String, String> {
            let data = fs::read(text("json_file")).map_err(|_| "Az aláírt exportfájl nem található.".to_string())?;
            let signature = fs::read(text("signature_file")).map_err(|_| "Az aláírásfájl (.p7s) nem található.".to_string())?;
            if shot::sha256_hex(&data) != text("json_sha256") {
                return Err("Az aláírt exportfájl megváltozott.".into());
            }
            if shot::sha256_hex(&signature) != text("signature_sha256") {
                return Err("Az aláírásfájl megváltozott.".into());
            }
            let info = verifier_fn(&data, &signature)?;
            if info.cert_sha256 != text("signer_cert_sha256") {
                return Err("Az aláíró tanúsítványa eltér a naplózottól.".into());
            }
            Ok(format!("Az aláírás érvényes. Aláíró: {}, kibocsátó: {}.", info.subject, info.issuer))
        })();
        out.push(match result {
            Ok(message) => CardSignatureCheck { seq, ok: true, signer, signed_at, message },
            Err(message) => CardSignatureCheck { seq, ok: false, signer, signed_at, message },
        });
    }
    Ok(out)
}

#[tauri::command]
fn verify_card_signatures(state: tauri::State<'_, DbState>, case_id: i64) -> Result<Vec<CardSignatureCheck>, String> {
    let conn = get_connection(&state.db_path)?;
    integrity::ensure_case_exists(&conn, case_id)?;
    check_card_signatures(&conn, case_id, &cardsign::verify_detached)
}

#[tauri::command]
fn export_evidence(state: tauri::State<'_, DbState>, case_id: i64) -> Result<String, String> {
    let conn = get_connection(&state.db_path)?;
    integrity::ensure_case_exists(&conn, case_id)?;
    evidence::export_package(&conn, case_id, &archive_dir_for(&state.db_path))
}

#[tauri::command]
fn record_search_run(
    state: tauri::State<'_, DbState>,
    case_id: i64,
    summary: String,
    base_query: String,
    engine: String,
    tier_filter: i32,
    plan_count: i32,
    result_count: i32,
    results: Option<Vec<history::RunResultInput>>,
) -> Result<i64, String> {
    let conn = get_connection(&state.db_path)?;
    integrity::ensure_case_exists(&conn, case_id)?;
    let created_at = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();

    conn.execute(
        "INSERT INTO search_runs (case_id, created_at, summary, base_query, engine, tier_filter, plan_count, result_count)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            case_id,
            created_at,
            summary,
            base_query,
            engine,
            tier_filter,
            plan_count,
            result_count
        ],
    )
    .map_err(|e| e.to_string())?;

    let new_id = conn.last_insert_rowid();
    let urls: Vec<serde_json::Value> = results
        .as_ref()
        .map(|list| list.iter().map(|r| serde_json::json!({"url": r.url, "title": r.title})).collect())
        .unwrap_or_default();
    if let Some(results) = results {
        history::save_run_results(&conn, new_id, &results)?;
    }
    evidence::load_or_create_key(&state.db_path).and_then(|key| {
        evidence::append(
            &conn,
            &key,
            case_id,
            "search_run",
            None,
            serde_json::json!({
                "search_run_id": new_id,
                "query": base_query,
                "engine": engine,
                "plan_count": plan_count,
                "result_count": result_count,
                "opened": urls,
            }),
        )
    })?;
    log_action(
        &state.db_path,
        case_id,
        "search_run_recorded",
        &base_query,
        &format!(
            "Keresési futam rögzítve. Motorok: {engine}, tervlépések: {plan_count}, találatok: {result_count}."
        ),
    )?;

    Ok(new_id)
}

#[tauri::command]
fn update_source_review(
    state: tauri::State<'_, DbState>,
    id: i64,
    source_status: String,
    priority_level: i32,
    usability_decision: String,
    proof_summary: String,
    reviewer_name: String,
    reviewed_at: String,
    relevance_note: String,
    probative_value: String,
    missing_points: String,
) -> Result<String, String> {
    let conn = get_connection(&state.db_path)?;

    let (case_id, url): (i64, String) = conn
        .query_row(
            "SELECT case_id, url FROM sources WHERE id = ?1",
            params![id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|e| e.to_string())?;

    let normalized_reviewed_at = if reviewed_at.trim().is_empty()
        && (source_status == "validalt" || !reviewer_name.trim().is_empty())
    {
        Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
    } else {
        reviewed_at.trim().to_string()
    };

    conn.execute(
        "UPDATE sources
         SET source_status = ?1, priority_level = ?2, usability_decision = ?3, proof_summary = ?4,
             reviewer_name = ?5, reviewed_at = ?6, relevance_note = ?7, probative_value = ?8, missing_points = ?9
         WHERE id = ?10",
        params![
            source_status,
            priority_level,
            usability_decision,
            proof_summary,
            reviewer_name,
            normalized_reviewed_at,
            relevance_note,
            probative_value,
            missing_points,
            id
        ],
    )
    .map_err(|e| e.to_string())?;

    log_action(
        &state.db_path,
        case_id,
        "source_review_update",
        &url,
        &format!(
            "Forrásértékelés frissítve. Státusz: {}, prioritás: P{}, döntés: {}, ellenőrző: {}, ellenőrzés ideje: {}.",
            source_status,
            priority_level,
            usability_decision,
            if reviewer_name.trim().is_empty() {
                "nincs megadva"
            } else {
                reviewer_name.trim()
            },
            if normalized_reviewed_at.trim().is_empty() {
                "nincs megadva"
            } else {
                normalized_reviewed_at.trim()
            }
        ),
    )?;

    Ok("Forrásértékelés mentve.".to_string())
}

pub struct ArchiveInput {
    pub case_id: i64,
    pub search_run_id: Option<i64>,
    pub title: String,
    pub url: String,
    pub tier: i32,
    pub content: String,
    pub published_at: Option<String>,
    pub modified_at: Option<String>,
    pub time_source: Option<String>,
    pub capture_kind: Option<String>,
    pub capture_truncated: bool,
}

/// A forrás archiválása. Előbb ellenőrzi az ügyet és a futam hovatartozását (nincs idegen ügyhöz
/// kötött mentés és nincs rekord nélküli fájl), a fájl kizárólagosan jön létre (nem írhat felül
/// másikat), és a beszúrás hibájakor a fájl is törlődik.
pub fn store_source(db_path: &str, input: ArchiveInput) -> Result<Source, String> {
    let conn = get_connection(db_path)?;
    integrity::ensure_case_exists(&conn, input.case_id)?;
    integrity::ensure_run_belongs(&conn, input.case_id, input.search_run_id)?;

    let ArchiveInput {
        case_id,
        search_run_id,
        title,
        url,
        tier,
        content,
        published_at,
        modified_at,
        time_source,
        capture_kind,
        capture_truncated,
    } = input;

    let now_utc = chrono::Utc::now();
    let published_at = published_at
        .and_then(|v| provenance::normalize_time(&v, now_utc))
        .unwrap_or_default();
    let modified_at = modified_at
        .and_then(|v| provenance::normalize_time(&v, now_utc))
        .unwrap_or_default();
    let time_source = if published_at.is_empty() && modified_at.is_empty() {
        String::new()
    } else {
        time_source
            .map(|v| v.chars().take(20).collect::<String>())
            .unwrap_or_default()
    };
    let capture_kind = match capture_kind.as_deref() {
        Some("teljes_oldal") => "teljes_oldal".to_string(),
        Some("kijelolt_szoveg") => "kijelolt_szoveg".to_string(),
        Some("kepkivagas") => "kepkivagas".to_string(),
        Some("pdf_mentes") => "pdf_mentes".to_string(),
        _ => String::new(),
    };
    let timestamp = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let (original_url, archived_url, snapshot_timestamp) = detect_archive_metadata(&url);
    let normalized_judgement_url = if !original_url.is_empty() {
        original_url.clone()
    } else {
        url.clone()
    };
    let archive_kind = if archived_url.is_empty() {
        "live".to_string()
    } else if snapshot_timestamp.is_empty() {
        "wayback_index".to_string()
    } else {
        "wayback_snapshot".to_string()
    };
    let is_reddit = normalized_judgement_url.contains("reddit.com");
    let is_facebook = normalized_judgement_url.contains("facebook.com");
    let mut hasher = Sha256::new();
    hasher.update(content.as_bytes());
    let hash_hex = hex::encode(hasher.finalize());

    let archive_dir = case_dir_for(db_path, case_id)?;

    // kizárólagos fájllétrehozás: azonos ezredmásodpercnél sem írható felül másik forrás fájlja
    let mut file_path = archive_dir.join(format!("src_{case_id}_{}.txt", Local::now().timestamp_millis()));
    let mut attempt = 0u32;
    let mut file = loop {
        match fs::OpenOptions::new().write(true).create_new(true).open(&file_path) {
            Ok(file) => break file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && attempt < 50 => {
                attempt += 1;
                file_path = archive_dir.join(format!(
                    "src_{case_id}_{}_{attempt}.txt",
                    Local::now().timestamp_millis()
                ));
            }
            Err(error) => return Err(error.to_string()),
        }
    };
    {
        use std::io::Write;
        file.write_all(content.as_bytes()).map_err(|e| {
            let _ = fs::remove_file(&file_path);
            e.to_string()
        })?;
    }
    drop(file);
    let file_path_str = file_path.to_string_lossy().into_owned();

    let inserted = conn.execute(
        "INSERT INTO sources (case_id, search_run_id, title, url, original_url, archived_url, snapshot_timestamp, archive_kind, tier, content, file_path, hash, timestamp, published_at, modified_at, time_source, capture_kind, capture_truncated)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
        params![
            case_id,
            search_run_id,
            title,
            url,
            original_url,
            archived_url,
            snapshot_timestamp,
            archive_kind,
            tier,
            content,
            file_path_str,
            hash_hex,
            timestamp,
            published_at,
            modified_at,
            time_source,
            capture_kind,
            capture_truncated as i64
        ],
    );
    if let Err(error) = inserted {
        let _ = fs::remove_file(&file_path); // ne maradjon fájl rekord nélkül
        return Err(error.to_string());
    }

    let new_id = conn.last_insert_rowid();
    // aláírt, láncolt bizonyíték-bejegyzés; ha nem írható, a rögzítés sem marad meg félig
    let run_info: Option<(String, String)> = search_run_id.and_then(|rid| {
        conn.query_row("SELECT base_query, engine FROM search_runs WHERE id = ?1", params![rid], |r| Ok((r.get(0)?, r.get(1)?))).ok()
    });
    let evidence_payload = serde_json::json!({
        "source_id": new_id,
        "url": url,
        "original_url": original_url,
        "title": title,
        "content_sha256": hash_hex,
        "content_bytes": content.len(),
        "file": file_path_str,
        "capture_kind": capture_kind,
        "capture_truncated": capture_truncated,
        "published_at": published_at,
        "modified_at": modified_at,
        "time_source": time_source,
        "archive_kind": archive_kind,
        "search_run_id": search_run_id,
        "query": run_info.as_ref().map(|r| r.0.clone()),
        "engine": run_info.as_ref().map(|r| r.1.clone()),
    });
    let logged = evidence::load_or_create_key(db_path)
        .and_then(|key| evidence::append(&conn, &key, case_id, "source_archived", Some(new_id), evidence_payload));
    if let Err(error) = logged {
        let _ = conn.execute("DELETE FROM sources WHERE id = ?1", params![new_id]);
        let _ = fs::remove_file(&file_path);
        return Err(format!("A bizonyíték-napló bejegyzése nem sikerült, a forrás nem lett archiválva: {error}"));
    }
    log_action(
        db_path,
        case_id,
        "source_archiving",
        &url,
        &format!(
            "Forrás archiválva. Cím: {title}, hash: {hash_hex}, archiv tipus: {}, rögzítés: {}{}, eredeti URL: {}",
            archive_kind,
            if capture_kind.is_empty() { "ismeretlen" } else { &capture_kind },
            if capture_truncated { " (csonkolt)" } else { "" },
            if original_url.is_empty() { "n/a" } else { &original_url }
        ),
    )?;

    Ok(Source {
        id: new_id,
        case_id,
        search_run_id,
        title,
        url,
        original_url,
        archived_url,
        snapshot_timestamp,
        archive_kind,
        tier,
        content,
        file_path: file_path_str,
        hash: hash_hex,
        timestamp,
        source_status: "nyers".to_string(),
        priority_level: if is_reddit || is_facebook { 3 } else { 2 },
        usability_decision: "hatteranyag".to_string(),
        proof_summary: String::new(),
        reviewer_name: String::new(),
        reviewed_at: String::new(),
        relevance_note: if is_reddit || is_facebook {
            "Kozossegi kontrollforras, onallo bizonyitokkent csak korlatozottan hasznalhato.".to_string()
        } else {
            String::new()
        },
        probative_value: if is_reddit || is_facebook {
            "Gyenge vagy korlatozott bizonyito ero, mas forrasokkal egyutt ellenorizendo.".to_string()
        } else {
            String::new()
        },
        missing_points: String::new(),
        capture_kind,
        capture_truncated,
    })
}

#[tauri::command]
fn archive_source(
    state: tauri::State<'_, DbState>,
    case_id: i64,
    search_run_id: Option<i64>,
    title: String,
    url: String,
    tier: i32,
    content: String,
    published_at: Option<String>,
    modified_at: Option<String>,
    time_source: Option<String>,
    capture_kind: Option<String>,
    capture_truncated: Option<bool>,
) -> Result<Source, String> {
    store_source(
        &state.db_path,
        ArchiveInput {
            case_id,
            search_run_id,
            title,
            url,
            tier,
            content,
            published_at,
            modified_at,
            time_source,
            capture_kind,
            capture_truncated: capture_truncated.unwrap_or(false),
        },
    )
}

// ---- Beépített böngészőpanel (több webview a főablakban) ----

const BROWSER_LABEL_PREFIX: &str = "browser-";

#[derive(Clone, serde::Serialize)]
struct BrowserNavEvent {
    label: String,
    url: String,
    loading: bool,
}

#[derive(Clone, serde::Serialize)]
struct BrowserTitleEvent {
    label: String,
    title: String,
}

fn browser_label(tab_id: &str) -> Result<String, String> {
    if tab_id.is_empty() || !tab_id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err("Érvénytelen böngészőfül-azonosító.".to_string());
    }
    Ok(format!("{BROWSER_LABEL_PREFIX}{tab_id}"))
}

fn parse_browser_url(url: &str) -> Result<tauri::Url, String> {
    let parsed: tauri::Url = url
        .trim()
        .parse()
        .map_err(|e| format!("Érvénytelen URL: {e}"))?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return Err("A beépített böngészőben csak http vagy https URL nyitható meg.".to_string());
    }
    Ok(parsed)
}

#[tauri::command]
async fn browser_open_tab(
    app: tauri::AppHandle,
    state: tauri::State<'_, DbState>,
    case_id: i64,
    tab_id: String,
    url: String,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Result<(), String> {
    let label = browser_label(&tab_id)?;
    let parsed = parse_browser_url(&url)?;

    if app.get_webview(&label).is_some() {
        return Err("Ez a böngészőfül már létezik.".to_string());
    }

    // `get_webview_window` csak az egy webviewos ablakot adja vissza; az első böngészőfül után
    // a főablaknak több webviewja van, ezért az ablakot közvetlenül kérjük el.
    let window = app
        .get_window("main")
        .ok_or_else(|| "A főablak nem található.".to_string())?;

    let nav_app = app.clone();
    let nav_label = label.clone();
    let load_app = app.clone();
    let load_label = label.clone();
    let title_app = app.clone();
    let title_label = label.clone();

    let builder = tauri::webview::WebviewBuilder::new(&label, tauri::WebviewUrl::External(parsed))
        .on_navigation(move |target| {
            // az élő oldal szövegének visszajuttatása (archiváláshoz): megszakított sentinel-navigáció
            if target.host_str() == Some(SENTINEL_HOST) {
                if let Some(fragment) = target.fragment() {
                    let payload = percent_decode(fragment);
                    // a képkivágó szkript válasza külön eseményt kap
                    let event = if payload.starts_with(r#"{"irbr_kind":"crop""#) { "browser-crop" } else { "browser-page-text" };
                    let _ = nav_app.emit(
                        event,
                        serde_json::json!({
                            "label": nav_label.clone(),
                            "payload": payload,
                        }),
                    );
                }
                return false;
            }
            let allowed = target.scheme() == "http" || target.scheme() == "https";
            if allowed {
                let _ = nav_app.emit(
                    "browser-nav",
                    BrowserNavEvent {
                        label: nav_label.clone(),
                        url: target.to_string(),
                        loading: true,
                    },
                );
            }
            allowed
        })
        .on_document_title_changed(move |_webview, title| {
            let _ = title_app.emit(
                "browser-title",
                BrowserTitleEvent {
                    label: title_label.clone(),
                    title,
                },
            );
        })
        .on_page_load(move |_webview, payload| {
            let loading = matches!(payload.event(), tauri::webview::PageLoadEvent::Started);
            let _ = load_app.emit(
                "browser-nav",
                BrowserNavEvent {
                    label: load_label.clone(),
                    url: payload.url().to_string(),
                    loading,
                },
            );
        });

    window
        .add_child(
            builder,
            tauri::LogicalPosition::new(x, y),
            tauri::LogicalSize::new(width.max(1.0), height.max(1.0)),
        )
        .map_err(|e| format!("A böngészőfül megnyitása sikertelen: {e}"))?;

    log_action(
        &state.db_path,
        case_id,
        "browser_tab_opened",
        &url,
        "Oldal megnyitva a beépített böngészőben.",
    )?;

    Ok(())
}

#[tauri::command]
async fn browser_set_bounds(
    app: tauri::AppHandle,
    tab_id: String,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Result<(), String> {
    let label = browser_label(&tab_id)?;
    let Some(webview) = app.get_webview(&label) else {
        return Ok(());
    };
    webview
        .set_position(tauri::LogicalPosition::new(x, y))
        .map_err(|e| e.to_string())?;
    webview
        .set_size(tauri::LogicalSize::new(width.max(1.0), height.max(1.0)))
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
async fn browser_set_visible(
    app: tauri::AppHandle,
    tab_id: String,
    visible: bool,
) -> Result<(), String> {
    let label = browser_label(&tab_id)?;
    let Some(webview) = app.get_webview(&label) else {
        return Ok(());
    };
    if visible {
        webview.show().map_err(|e| e.to_string())
    } else {
        webview.hide().map_err(|e| e.to_string())
    }
}

#[tauri::command]
async fn browser_hide_all(app: tauri::AppHandle) -> Result<(), String> {
    for (label, webview) in app.webviews() {
        if label.starts_with(BROWSER_LABEL_PREFIX) {
            let _ = webview.hide();
        }
    }
    Ok(())
}

#[tauri::command]
async fn browser_navigate(
    app: tauri::AppHandle,
    state: tauri::State<'_, DbState>,
    case_id: i64,
    tab_id: String,
    url: String,
) -> Result<(), String> {
    let label = browser_label(&tab_id)?;
    let parsed = parse_browser_url(&url)?;
    let webview = app
        .get_webview(&label)
        .ok_or_else(|| "A böngészőfül nem található.".to_string())?;
    webview.navigate(parsed).map_err(|e| e.to_string())?;
    log_action(
        &state.db_path,
        case_id,
        "browser_navigated",
        &url,
        "Navigálás a beépített böngészőben.",
    )?;
    Ok(())
}

#[tauri::command]
async fn browser_action(app: tauri::AppHandle, tab_id: String, action: String) -> Result<(), String> {
    let label = browser_label(&tab_id)?;
    let webview = app
        .get_webview(&label)
        .ok_or_else(|| "A böngészőfül nem található.".to_string())?;
    let script = match action.as_str() {
        "back" => "history.back()",
        "forward" => "history.forward()",
        "reload" => "location.reload()",
        _ => return Err("Ismeretlen böngészőművelet.".to_string()),
    };
    webview.eval(script).map_err(|e| e.to_string())
}

/// Kéri az aktív oldal megjelenített szövegét; az eredmény a `browser-page-text` eseményben érkezik.
#[tauri::command]
async fn browser_crop_start(app: tauri::AppHandle, tab_id: String) -> Result<(), String> {
    let label = browser_label(&tab_id)?;
    let webview = app
        .get_webview(&label)
        .ok_or_else(|| "A böngészőfül nem található.".to_string())?;
    webview.eval(shot::CROP_SCRIPT).map_err(|e| e.to_string())
}

/// Képkivágás archiválása: a teljes látható nézet (eredeti) és a kijelölt kivágás, mindkettő
/// hash-elve, a forrással és a bizonyíték-naplóval együtt.
fn store_screenshot(
    db_path: &str,
    case_id: i64,
    search_run_id: Option<i64>,
    query: Option<String>,
    tab_label: Option<String>,
    crop: shot::CropPayload,
    full_png: Vec<u8>,
) -> Result<Source, String> {
    let cropped = shot::crop_png(&full_png, &crop)?;
    let full_hash = shot::sha256_hex(&full_png);
    let crop_hash = shot::sha256_hex(&cropped.png);
    let title = if crop.title.trim().is_empty() { crop.url.clone() } else { crop.title.clone() };
    let content = [
        format!("Cím: {title}"),
        format!("URL: {}", crop.url),
        format!("Fül: {}", tab_label.clone().unwrap_or_else(|| "kézzel megnyitott oldal".into())),
        format!("Lekérdezés: {}", query.clone().unwrap_or_default()),
        "Forrás: beépített böngésző, képernyőkép a felhasználó által látott nézetről".to_string(),
        "Rögzítés módja: KÉPKIVÁGÁS (a teljes látható nézet eredeti képe és a belőle kijelölt terület)".to_string(),
        format!("Teljes nézet (eredeti kép): {}×{} képpont, SHA-256 {full_hash}", cropped.image_w, cropped.image_h),
        format!("Kivágás: {}×{} képpont, SHA-256 {crop_hash}", cropped.px.2, cropped.px.3),
        format!("Kivágás helye a nézetben (CSS px): x {}, y {}, {}×{}; nézet: {}×{}, pixelsűrűség {}, görgetés: {}/{}", crop.x, crop.y, crop.w, crop.h, crop.vw, crop.vh, crop.dpr, crop.scroll_x, crop.scroll_y),
    ]
    .join("\n");

    let source = store_source(
        db_path,
        ArchiveInput {
            case_id,
            search_run_id,
            title: title.clone(),
            url: crop.url.clone(),
            tier: 3,
            content,
            published_at: None,
            modified_at: None,
            time_source: None,
            capture_kind: Some("kepkivagas".into()),
            capture_truncated: false,
        },
    )?;

    let (full_path, crop_path) = shot::sibling_paths(&source.file_path);
    let discard = |reason: String| -> String {
        let _ = fs::remove_file(&full_path);
        let _ = fs::remove_file(&crop_path);
        if let Ok(conn) = get_connection(db_path) {
            let _ = conn.execute("DELETE FROM sources WHERE id = ?1", params![source.id]);
        }
        let _ = fs::remove_file(&source.file_path);
        reason
    };
    shot::write_new(&full_path, &full_png).map_err(|e| discard(format!("A képfájl nem írható: {e}")))?;
    shot::write_new(&crop_path, &cropped.png).map_err(|e| discard(format!("A kivágás fájlja nem írható: {e}")))?;

    let conn = get_connection(db_path)?;
    evidence::load_or_create_key(db_path)
        .and_then(|key| {
            evidence::append(
                &conn,
                &key,
                case_id,
                "screenshot_captured",
                Some(source.id),
                serde_json::json!({
                    "source_id": source.id,
                    "url": crop.url,
                    "title": title,
                    "query": query,
                    "tab": tab_label,
                    "full_file": full_path,
                    "full_sha256": full_hash,
                    "full_bytes": full_png.len(),
                    "crop_file": crop_path,
                    "crop_sha256": crop_hash,
                    "crop_bytes": cropped.png.len(),
                    "image_width": cropped.image_w,
                    "image_height": cropped.image_h,
                    "crop_px": [cropped.px.0, cropped.px.1, cropped.px.2, cropped.px.3],
                    "crop_css": [crop.x, crop.y, crop.w, crop.h],
                    "viewport_css": [crop.vw, crop.vh],
                    "device_pixel_ratio": crop.dpr,
                    "scroll": [crop.scroll_x, crop.scroll_y],
                    "user_agent": crop.user_agent,
                }),
            )
        })
        .map_err(|e| discard(format!("A bizonyíték-napló bejegyzése nem sikerült: {e}")))?;
    Ok(source)
}

#[tauri::command]
async fn archive_screenshot(
    app: tauri::AppHandle,
    state: tauri::State<'_, DbState>,
    case_id: i64,
    search_run_id: Option<i64>,
    tab_id: String,
    query: Option<String>,
    tab_label: Option<String>,
    crop: shot::CropPayload,
) -> Result<Source, String> {
    let label = browser_label(&tab_id)?;
    let webview = app
        .get_webview(&label)
        .ok_or_else(|| "A böngészőfül nem található.".to_string())?;
    let receiver = cdp::start_chain(
        &webview,
        vec![cdp::CdpStep::new("Page.captureScreenshot", r#"{"format":"png","fromSurface":true}"#, true)],
    )?;
    let results = tauri::async_runtime::spawn_blocking(move || cdp::wait(receiver))
        .await
        .map_err(|e| e.to_string())??;
    let full_png = shot::decode_cdp_png(results.first().ok_or("A böngésző nem adott vissza képet.")?)?;
    let db_path = state.db_path.clone();
    tauri::async_runtime::spawn_blocking(move || store_screenshot(&db_path, case_id, search_run_id, query, tab_label, crop, full_png))
        .await
        .map_err(|e| e.to_string())?
}

/// PDF-mentés archiválása: a PDF fájl, a forrásrekord és az aláírt naplóbejegyzés együtt.
fn store_pdf(
    db_path: &str,
    case_id: i64,
    search_run_id: Option<i64>,
    query: Option<String>,
    tab_label: Option<String>,
    meta: pdfcap::PageMeta,
    pdf: Vec<u8>,
    token: String,
    captured_utc: String,
) -> Result<Source, String> {
    let pdf_hash = shot::sha256_hex(&pdf);
    let title = if meta.title.trim().is_empty() { meta.url.clone() } else { meta.title.clone() };
    let content = [
        format!("Cím: {title}"),
        format!("URL: {}", meta.url),
        format!("Fül: {}", tab_label.clone().unwrap_or_else(|| "kézzel megnyitott oldal".into())),
        format!("Lekérdezés: {}", query.clone().unwrap_or_default()),
        "Forrás: beépített böngésző, az oldal PDF-je a felhasználó által látott (képernyő) nézetből".to_string(),
        "Rögzítés módja: PDF-MENTÉS (minden oldalon fejléc: URL, cím; lábléc: rögzítési token, UTC idő)".to_string(),
        format!("Rögzítési token: {token}"),
        format!("Rögzítés ideje (UTC): {captured_utc}"),
        format!("PDF: {} bájt, SHA-256 {pdf_hash}", pdf.len()),
    ]
    .join("\n");
    let source = store_source(
        db_path,
        ArchiveInput {
            case_id,
            search_run_id,
            title: title.clone(),
            url: meta.url.clone(),
            tier: 3,
            content,
            published_at: None,
            modified_at: None,
            time_source: None,
            capture_kind: Some("pdf_mentes".into()),
            capture_truncated: false,
        },
    )?;
    let pdf_file = pdfcap::pdf_path(&source.file_path);
    let discard = |reason: String| -> String {
        let _ = fs::remove_file(&pdf_file);
        if let Ok(conn) = get_connection(db_path) {
            let _ = conn.execute("DELETE FROM sources WHERE id = ?1", params![source.id]);
        }
        let _ = fs::remove_file(&source.file_path);
        reason
    };
    shot::write_new(&pdf_file, &pdf).map_err(|e| discard(format!("A PDF nem írható: {e}")))?;
    let conn = get_connection(db_path)?;
    evidence::load_or_create_key(db_path)
        .and_then(|key| {
            evidence::append(
                &conn,
                &key,
                case_id,
                "pdf_captured",
                Some(source.id),
                serde_json::json!({
                    "source_id": source.id,
                    "url": meta.url,
                    "title": title,
                    "query": query,
                    "tab": tab_label,
                    "token": token,
                    "captured_utc": captured_utc,
                    "pdf_file": pdf_file,
                    "pdf_sha256": pdf_hash,
                    "pdf_bytes": pdf.len(),
                    "media": "screen",
                    "paper": "A4",
                    "page_last_modified": meta.last_modified,
                    "user_agent": meta.user_agent,
                }),
            )
        })
        .map_err(|e| discard(format!("A bizonyíték-napló bejegyzése nem sikerült: {e}")))?;
    Ok(source)
}

#[tauri::command]
async fn archive_pdf(
    app: tauri::AppHandle,
    state: tauri::State<'_, DbState>,
    case_id: i64,
    search_run_id: Option<i64>,
    tab_id: String,
    query: Option<String>,
    tab_label: Option<String>,
) -> Result<Source, String> {
    let label = browser_label(&tab_id)?;
    let webview = app
        .get_webview(&label)
        .ok_or_else(|| "A böngészőfül nem található.".to_string())?;
    let now = chrono::Utc::now();
    let mut random = [0u8; 4];
    rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut random);
    let token = pdfcap::make_token(case_id, now, u32::from_be_bytes(random));
    let captured_utc = now.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let evaluate = serde_json::json!({"expression": pdfcap::META_EXPRESSION, "returnByValue": true}).to_string();
    // az oldalt a látott (képernyő) nézetben nyomtatjuk, nem a nyomtatási stíluslappal
    let receiver = cdp::start_chain(
        &webview,
        vec![
            cdp::CdpStep::new("Runtime.evaluate", &evaluate, true),
            cdp::CdpStep::new("Emulation.setEmulatedMedia", r#"{"media":"screen"}"#, false),
            cdp::CdpStep::new("Page.printToPDF", &pdfcap::print_params(&token, &captured_utc), true),
            cdp::CdpStep::new("Emulation.setEmulatedMedia", r#"{"media":""}"#, false),
        ],
    )?;
    let results = tauri::async_runtime::spawn_blocking(move || cdp::wait(receiver))
        .await
        .map_err(|e| e.to_string())??;
    let (meta_json, pdf_json) = match results.as_slice() {
        [a, b] => (a.clone(), b.clone()),
        _ => return Err("A böngésző válasza hiányos.".to_string()),
    };
    let meta = pdfcap::parse_meta(&meta_json)?;
    let pdf = pdfcap::decode_pdf(&pdf_json)?;
    let db_path = state.db_path.clone();
    tauri::async_runtime::spawn_blocking(move || store_pdf(&db_path, case_id, search_run_id, query, tab_label, meta, pdf, token, captured_utc))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn browser_capture_text(
    app: tauri::AppHandle,
    tab_id: String,
    selection_only: Option<bool>,
) -> Result<(), String> {
    let label = browser_label(&tab_id)?;
    let webview = app
        .get_webview(&label)
        .ok_or_else(|| "A böngészőfül nem található.".to_string())?;
    let script = r#"(function () {
  function meta(names) {
    for (var i = 0; i < names.length; i++) {
      var el = document.querySelector('meta[property="' + names[i] + '"], meta[name="' + names[i] + '"], meta[itemprop="' + names[i] + '"]');
      if (el && el.content) return el.content;
    }
    var t = document.querySelector("time[datetime]");
    return names[0].indexOf("published") >= 0 && t ? t.getAttribute("datetime") : "";
  }
  var SELECTION_ONLY = __SELECTION_ONLY__;
  function clean(t) { return String(t || "").replace(/[ \t]+/g, " ").replace(/\n{3,}/g, "\n\n").trim(); }
  var selected = clean(window.getSelection ? window.getSelection().toString() : "");
  var full = clean(document.body && document.body.innerText);
  var LIMIT = 20000;
  var source = SELECTION_ONLY ? selected : full;
  var data = {
    title: document.title || "",
    url: location.href,
    kind: SELECTION_ONLY ? "kijelolt_szoveg" : "teljes_oldal",
    empty_selection: SELECTION_ONLY && !selected,
    text: source.slice(0, LIMIT),
    truncated: source.length > LIMIT,
    published: meta(["article:published_time", "datePublished", "og:published_time", "date"]),
    modified: meta(["article:modified_time", "dateModified", "og:updated_time"]) || document.lastModified || ""
  };
  location.href = "https://irbr-scrape.invalid/#" + encodeURIComponent(JSON.stringify(data));
})();"#;
    let script = script.replace("__SELECTION_ONLY__", if selection_only.unwrap_or(false) { "true" } else { "false" });
    webview.eval(script).map_err(|e| e.to_string())
}

#[tauri::command]
fn browser_tab_links(query: String, enabled_platforms: Option<Vec<String>>, group: Option<String>) -> Vec<platforms::PlatformLink> {
    platforms::tab_links(query.trim(), &enabled_platforms.unwrap_or_default(), group.as_deref().unwrap_or("general"))
}

#[tauri::command]
async fn browser_close_tab(app: tauri::AppHandle, tab_id: String) -> Result<(), String> {
    let label = browser_label(&tab_id)?;
    if let Some(webview) = app.get_webview(&label) {
        webview.close().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
fn search_history(
    state: tauri::State<'_, DbState>,
    case_id: i64,
    filters: Option<history::HistoryFilters>,
    page: Option<i64>,
    page_size: Option<i64>,
) -> Result<history::HistoryPage, String> {
    let conn = get_connection(&state.db_path)?;
    history::search(
        &conn,
        case_id,
        &filters.unwrap_or_default(),
        page.unwrap_or(0),
        page_size.unwrap_or(25),
    )
}

#[tauri::command]
fn inspect_source(
    state: tauri::State<'_, DbState>,
    case_id: i64,
    source_id: i64,
) -> Result<history::Inspection, String> {
    let conn = get_connection(&state.db_path)?;
    let inspection = history::inspect(&conn, source_id, &archive_dir_for(&state.db_path))?;
    if inspection.record.case_id != case_id {
        return Err("A forrás másik ügyhöz tartozik.".to_string());
    }
    log_action(
        &state.db_path,
        inspection.record.case_id,
        "source_inspected",
        &inspection.record.url,
        &format!("Rekordvizsgálat. Integritás: {}.", inspection.integrity.state),
    )?;
    Ok(inspection)
}

#[tauri::command]
fn export_sources(
    state: tauri::State<'_, DbState>,
    case_id: i64,
    format: String,
    filters: Option<history::HistoryFilters>,
) -> Result<String, String> {
    let conn = get_connection(&state.db_path)?;
    let filters = filters.unwrap_or_default();
    let total = history::count_records(&conn, case_id, &filters)?;
    let records = history::query_records(&conn, case_id, &filters, export::EXPORT_CAP as i64, 0)?;
    let case_title: String = conn
        .query_row("SELECT title FROM cases WHERE id = ?1", params![case_id], |row| row.get(0))
        .map_err(|e| format!("Az ügy nem található: {e}"))?;
    let metadata = export::ExportMetadata {
        generated_at: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        case_title,
        total: total as usize,
        exported: records.len(),
        truncated: (total as usize) > records.len(),
        filters: filters.describe(),
    };
    let (content, extension) = export::render(format.trim(), &records, &metadata)?;

    let dir = Path::new(&state.db_path)
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("exports");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let file_path = dir.join(format!(
        "irbr_export_{case_id}_{}.{extension}",
        Local::now().format("%Y%m%d_%H%M%S_%3f")
    ));
    fs::write(&file_path, content).map_err(|e| e.to_string())?;
    let path_str = file_path.to_string_lossy().into_owned();

    log_action(
        &state.db_path,
        case_id,
        "sources_exported",
        &path_str,
        &format!(
            "Forrásexport ({}): {} rekord. Szűrők: {}.",
            format.trim(),
            records.len(),
            metadata.filters
        ),
    )?;
    Ok(path_str)
}

#[tauri::command]
fn compare_search_runs(
    state: tauri::State<'_, DbState>,
    case_id: i64,
    run_a: i64,
    run_b: i64,
) -> Result<history::RunDelta, String> {
    let conn = get_connection(&state.db_path)?;
    history::compare_runs(&conn, case_id, run_a, run_b)
}

#[tauri::command]
fn save_report(
    state: tauri::State<'_, DbState>,
    case_id: i64,
    report_content: String,
) -> Result<String, String> {
    let reports_dir = Path::new(&state.db_path)
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("reports");

    if !reports_dir.exists() {
        fs::create_dir_all(&reports_dir).map_err(|e| e.to_string())?;
    }

    let file_name = format!(
        "irbr_tervezet_{case_id}_{}.md",
        Local::now().format("%Y%m%d_%H%M%S_%3f")
    );
    let file_path = reports_dir.join(file_name);
    // a szabadon szerkeszthető export mindig tervezetként van jelölve (a végleges kiadás külön, jóváhagyással készül)
    fs::write(&file_path, release::mark_draft(&report_content)).map_err(|e| e.to_string())?;
    let path_str = file_path.to_string_lossy().into_owned();

    log_action(
        &state.db_path,
        case_id,
        "report_draft_saved",
        &path_str,
        "Riport-tervezet mentve Markdown formátumban (nem végleges kiadás).",
    )?;

    Ok(path_str)
}

/// Végleges kiadás: mentett, véglegesített ügyállapotból, a szakértő nevével jóváhagyva, verziózva.
#[tauri::command]
fn approve_final_report(
    state: tauri::State<'_, DbState>,
    case_id: i64,
    approver_name: String,
    report_content: String,
) -> Result<release::VersionInfo, String> {
    let conn = get_connection(&state.db_path)?;
    let reports_dir = Path::new(&state.db_path)
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("reports");
    let now = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let info = release::approve(
        &conn,
        &archive_dir_for(&state.db_path),
        &reports_dir,
        case_id,
        &approver_name,
        &report_content,
        &now,
    )?;
    log_action(
        &state.db_path,
        case_id,
        "final_report_approved",
        &info.file_path,
        &format!(
            "Végleges riport kiadva: v{}, jóváhagyta: {}, pillanatkép SHA-256: {}.",
            info.version, info.approved_by, info.snapshot_hash
        ),
    )?;
    Ok(info)
}

#[tauri::command]
fn get_report_versions(
    state: tauri::State<'_, DbState>,
    case_id: i64,
) -> Result<Vec<release::VersionInfo>, String> {
    let conn = get_connection(&state.db_path)?;
    release::list_versions(&conn, case_id)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let app_data_dir = app
                .path()
                .app_data_dir()
                .map_err(|e| format!("AppData eleresi utvonal hiba: {e}"))?;

            fs::create_dir_all(&app_data_dir)
                .map_err(|e| format!("AppData mappa letrehozasi hiba: {e}"))?;

            let db_path = app_data_dir.join("irbr_database.db");
            app.manage(DbState {
                db_path: db_path.to_string_lossy().into_owned(),
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            init_db,
            get_cases,
            create_case,
            update_case_opinions,
            delete_case,
            get_sources,
            delete_source,
            get_audit_logs,
            get_search_runs,
            record_search_run,
            update_source_review,
            archive_source,
            browser_open_tab,
            browser_set_bounds,
            browser_set_visible,
            browser_hide_all,
            browser_navigate,
            browser_action,
            browser_close_tab,
            browser_capture_text,
            browser_tab_links,
            search_history,
            list_platforms,
            inspect_source,
            export_sources,
            compare_search_runs,
            save_report,
            approve_final_report,
            get_report_versions,
            browser_crop_start,
            archive_screenshot,
            archive_pdf,
            list_source_files,
            export_source_file,
            verify_evidence,
            timestamp_evidence,
            export_evidence,
            sign_evidence_with_card,
            verify_card_signatures
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugify_folds_hungarian_accents() {
        assert_eq!(slugify("Árvíztűrő tükörfúrógép ügy!"), "arvizturo-tukorfurogep-ugy");
        assert_eq!(slugify("???"), "nevtelen");
    }

    #[test]
    fn source_files_listed_and_copied_safely() {
        let dir = std::env::temp_dir().join(format!("irbr_sf_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let archive = dir.join("archive");
        fs::create_dir_all(&archive).unwrap();
        let db = dir.join("x.db").to_string_lossy().to_string();
        let txt = archive.join("src_1_1.txt");
        fs::write(&txt, "a").unwrap();
        fs::write(archive.join("src_1_1.pdf"), "pdf").unwrap();
        let txt_s = txt.to_string_lossy().to_string();
        let files = source_files_for(&db, &txt_s);
        assert_eq!(files.iter().map(|f| f.kind.as_str()).collect::<Vec<_>>(), vec!["pdf", "szoveg"]);
        let out = dir.join("masolat.pdf");
        copy_source_file(&db, &txt_s, "pdf", &out.to_string_lossy()).unwrap();
        assert_eq!(fs::read_to_string(&out).unwrap(), "pdf");
        assert!(copy_source_file(&db, &txt_s, "kivagas", &out.to_string_lossy()).is_err());
        assert!(copy_source_file(&db, &txt_s, "pdf", &archive.join("y.pdf").to_string_lossy()).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn is_within_archive_allows_only_archive_files() {
        use std::fs;
        let base = std::env::temp_dir().join(format!("irbr_sec3_test_{}", std::process::id()));
        let archive = base.join("archive");
        fs::create_dir_all(&archive).unwrap();
        let db_path = base.join("irbr_database.db");
        fs::write(&db_path, b"x").unwrap();
        let inside = archive.join("src_1.txt");
        fs::write(&inside, b"a").unwrap();
        let outside = base.join("titok.txt");
        fs::write(&outside, b"b").unwrap();

        let db = db_path.to_string_lossy().into_owned();
        assert!(is_within_archive(&db, &inside.to_string_lossy()));
        assert!(!is_within_archive(&db, &outside.to_string_lossy()));
        let traversal = archive.join("..").join("titok.txt");
        assert!(!is_within_archive(&db, &traversal.to_string_lossy()));
        assert!(!is_within_archive(&db, &archive.join("nincs.txt").to_string_lossy()));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn add_column_if_missing_adds_then_is_idempotent() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute("CREATE TABLE cases (id INTEGER PRIMARY KEY, title TEXT)", [])
            .unwrap();
        assert!(!table_has_column(&conn, "cases", "report_status").unwrap());
        add_column_if_missing(&conn, "cases", "report_status", "TEXT NOT NULL DEFAULT 'tervezet'")
            .unwrap();
        assert!(table_has_column(&conn, "cases", "report_status").unwrap());
        // második hívás no-op, hibamentes
        add_column_if_missing(&conn, "cases", "report_status", "TEXT NOT NULL DEFAULT 'tervezet'")
            .unwrap();
    }

    #[test]
    fn add_column_if_missing_propagates_real_errors() {
        let conn = Connection::open_in_memory().unwrap();
        // nem létező tábla -> valódi hiba, NEM elnyelve
        assert!(add_column_if_missing(&conn, "nem_letezo_tabla", "x", "TEXT").is_err());
    }

    #[test]
    fn migrate_adds_v2_columns_to_a_v1_database() {
        let conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        // v1 állapot szimulálása
        conn.pragma_update(None, "user_version", 1).unwrap();
        migrate_schema(&conn).unwrap();
        assert!(table_has_column(&conn, "sources", "published_at").unwrap());
        assert!(table_has_column(&conn, "sources", "time_source").unwrap());
        assert!(table_has_column(&conn, "search_runs", "health").unwrap());
        let n: i64 = conn.query_row("SELECT COUNT(*) FROM run_results", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
    }

    fn temp_db(tag: &str) -> (std::path::PathBuf, String) {
        let dir = std::env::temp_dir().join(format!("irbr_lib_{tag}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let db = dir.join("irbr.db");
        let path = db.to_string_lossy().into_owned();
        let conn = get_connection(&path).unwrap();
        init_schema(&conn).unwrap();
        (dir, path)
    }

    fn make_case(path: &str, title: &str) -> i64 {
        let conn = get_connection(path).unwrap();
        conn.execute("INSERT INTO cases (title) VALUES (?1)", params![title]).unwrap();
        conn.last_insert_rowid()
    }

    fn make_run(path: &str, case_id: i64) -> i64 {
        let conn = get_connection(path).unwrap();
        conn.execute(
            "INSERT INTO search_runs (case_id, created_at, summary, base_query, engine, tier_filter, plan_count, result_count)
             VALUES (?1, 't', 's', 'q', 'e', 0, 1, 1)",
            params![case_id],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    fn input(case_id: i64, run: Option<i64>, content: &str) -> ArchiveInput {
        ArchiveInput {
            case_id,
            search_run_id: run,
            title: "Cikk".into(),
            url: "https://example.hu/a".into(),
            tier: 3,
            content: content.into(),
            published_at: None,
            modified_at: None,
            time_source: None,
            capture_kind: Some("kijelolt_szoveg".into()),
            capture_truncated: false,
        }
    }

    #[test]
    fn archive_refuses_another_cases_run_and_leaves_no_orphan_file() {
        // az audit 1. hibája: A ügy futama + B ügy azonosítója
        let (dir, path) = temp_db("cross");
        let a = make_case(&path, "A ügy");
        let b = make_case(&path, "B ügy");
        let run_a = make_run(&path, a);

        let error = store_source(&path, input(b, Some(run_a), "A ügy találata")).unwrap_err();
        assert!(error.contains("másik ügyhöz"), "{error}");
        let files = fs::read_dir(dir.join("archive")).map(|d| d.count()).unwrap_or(0);
        assert_eq!(files, 0, "nem maradhat fájl rekord nélkül");
        let rows: i64 = get_connection(&path).unwrap().query_row("SELECT COUNT(*) FROM sources", [], |r| r.get(0)).unwrap();
        assert_eq!(rows, 0);

        // nem létező ügy és nem létező futam is elutasítva
        assert!(store_source(&path, input(99, None, "x")).is_err());
        assert!(store_source(&path, input(a, Some(999), "x")).is_err());

        // a saját futama rendben, a rögzítés módja megmarad
        let saved = store_source(&path, input(a, Some(run_a), "kijelölt részlet")).unwrap();
        assert_eq!((saved.case_id, saved.search_run_id), (a, Some(run_a)));
        assert_eq!(saved.capture_kind, "kijelolt_szoveg");
        assert!(Path::new(&saved.file_path).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn archive_never_overwrites_files_created_in_the_same_millisecond() {
        let (dir, path) = temp_db("unique");
        let a = make_case(&path, "A");
        let first = store_source(&path, input(a, None, "egy")).unwrap();
        let mut paths = vec![first.file_path.clone()];
        for i in 0..20 {
            paths.push(store_source(&path, input(a, None, &format!("tartalom {i}"))).unwrap().file_path);
        }
        let unique: std::collections::HashSet<_> = paths.iter().collect();
        assert_eq!(unique.len(), paths.len(), "minden forrásnak saját fájlja van");
        assert_eq!(fs::read_to_string(&first.file_path).unwrap(), "egy");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn archiving_writes_a_verifiable_signed_chain_and_it_goes_with_the_case() {
        let (dir, path) = temp_db("evidence");
        let a = make_case(&path, "A");
        let b = make_case(&path, "B");
        let run = make_run(&path, a);
        let first = store_source(&path, input(a, Some(run), "első")).unwrap();
        store_source(&path, input(a, None, "második")).unwrap();
        store_source(&path, input(b, None, "másik ügy")).unwrap();
        let conn = get_connection(&path).unwrap();
        let report = evidence::verify(&conn, a).unwrap();
        assert!(report.ok && report.entries == 2, "{:?}", report.problems);
        assert_eq!(evidence::verify(&conn, b).unwrap().entries, 1, "az ügyek láncai külön élnek");
        // az archivált fájl utólagos átírását a lánc-ellenőrzés kimutatja
        fs::write(&first.file_path, "átírt").unwrap();
        assert!(!evidence::verify(&conn, a).unwrap().ok);
        drop(conn);
        remove_case(&path, a).unwrap();
        let conn = get_connection(&path).unwrap();
        let left: i64 = conn.query_row("SELECT COUNT(*) FROM evidence_log WHERE case_id = ?1", params![a], |r| r.get(0)).unwrap();
        assert_eq!(left, 0);
        assert_eq!(evidence::verify(&conn, b).unwrap().entries, 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn screenshot_is_archived_with_hashes_files_and_chain_entry_and_goes_with_the_case() {
        use image::ImageEncoder;
        let (dir, path) = temp_db("shot");
        let a = make_case(&path, "A");
        let img = image::RgbaImage::from_fn(400, 200, |x, y| image::Rgba([(x % 256) as u8, (y % 256) as u8, 9, 255]));
        let mut full = Vec::new();
        image::codecs::png::PngEncoder::new(&mut full).write_image(img.as_raw(), 400, 200, image::ExtendedColorType::Rgba8).unwrap();
        let crop = shot::CropPayload { x: 10.0, y: 10.0, w: 100.0, h: 60.0, vw: 200.0, vh: 100.0, dpr: 2.0, scroll_x: 0.0, scroll_y: 0.0, url: "https://a.hu/x".into(), title: "Oldal".into(), user_agent: "UA".into() };
        let source = store_screenshot(&path, a, None, Some("óradíj".into()), Some("Google".into()), crop, full.clone()).unwrap();
        assert_eq!(source.url, "https://a.hu/x");
        let (view, cut) = shot::sibling_paths(&source.file_path);
        assert_eq!(fs::read(&view).unwrap(), full);
        assert!(fs::metadata(&cut).unwrap().len() > 0);
        let conn = get_connection(&path).unwrap();
        let kind: String = conn.query_row("SELECT capture_kind FROM sources WHERE id = ?1", params![source.id], |r| r.get(0)).unwrap();
        assert_eq!(kind, "kepkivagas");
        let report = evidence::verify(&conn, a).unwrap();
        assert!(report.ok && report.entries == 2, "{:?}", report.problems);
        // a kivágás utólagos átírását a lánc-ellenőrzés kimutatja
        fs::write(&cut, "hamis").unwrap();
        assert!(evidence::verify(&conn, a).unwrap().problems.iter().any(|p| p.contains("kivágás képe megváltozott")));
        // túl kicsi kijelölés nem hoz létre forrást
        let tiny = shot::CropPayload { x: 0.0, y: 0.0, w: 2.0, h: 2.0, vw: 200.0, vh: 100.0, dpr: 1.0, scroll_x: 0.0, scroll_y: 0.0, url: "https://a.hu".into(), title: String::new(), user_agent: String::new() };
        assert!(store_screenshot(&path, a, None, None, None, tiny, full).is_err());
        drop(conn);
        remove_case(&path, a).unwrap();
        assert!(!Path::new(&view).exists() && !Path::new(&cut).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pdf_is_archived_with_token_hash_file_and_chain_entry_and_goes_with_the_case() {
        let (dir, path) = temp_db("pdf");
        let a = make_case(&path, "A");
        let meta = pdfcap::PageMeta { url: "https://a.hu/cikk".into(), title: "Cikk".into(), user_agent: "UA".into(), last_modified: String::new() };
        let pdf = b"%PDF-1.7 teszt tartalom".to_vec();
        let source = store_pdf(&path, a, None, Some("óradíj".into()), Some("Google".into()), meta, pdf.clone(), "IRBR-1-TOKEN".into(), "2026-12-08T21:30:05Z".into()).unwrap();
        assert!(source.content.contains("IRBR-1-TOKEN") && source.content.contains(&shot::sha256_hex(&pdf)));
        let file = pdfcap::pdf_path(&source.file_path);
        assert_eq!(fs::read(&file).unwrap(), pdf);
        let conn = get_connection(&path).unwrap();
        let report = evidence::verify(&conn, a).unwrap();
        assert!(report.ok && report.entries == 2, "{:?}", report.problems);
        fs::write(&file, b"%PDF-1.7 atirt").unwrap();
        assert!(evidence::verify(&conn, a).unwrap().problems.iter().any(|p| p.contains("PDF-je megváltozott")));
        drop(conn);
        remove_case(&path, a).unwrap();
        assert!(!Path::new(&file).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    fn fake_signer(data: &[u8]) -> Result<(Vec<u8>, cardsign::SignerInfo), String> {
        let mut sig = b"CMS:".to_vec();
        sig.extend_from_slice(shot::sha256_hex(data).as_bytes());
        Ok((sig, cardsign::SignerInfo { subject: "Dr. Teszt".into(), issuer: "Teszt CA".into(), cert_sha256: "aa".into() }))
    }

    fn fake_verifier(data: &[u8], signature: &[u8]) -> Result<cardsign::SignerInfo, String> {
        let mut expected = b"CMS:".to_vec();
        expected.extend_from_slice(shot::sha256_hex(data).as_bytes());
        if signature == expected.as_slice() {
            Ok(cardsign::SignerInfo { subject: "Dr. Teszt".into(), issuer: "Teszt CA".into(), cert_sha256: "aa".into() })
        } else {
            Err("Az aláírás érvénytelen.".into())
        }
    }

    // FIGYELEM: a tesztek soha nem hívhatják a valódi cardsign függvényeket: Windows alatt azok
    // tanúsítvány-választó ablakot nyitnak, és a CI-ban örökre várnának.
    #[test]
    fn card_signing_requires_a_valid_chain_and_the_signature_is_logged_and_checked() {
        let (dir, path) = temp_db("cardsign");
        let a = make_case(&path, "A");
        // üres naplóval nincs mit aláírni
        assert!(sign_log_with_card(&path, a, &fake_signer, &fake_verifier).unwrap_err().contains("nincs naplózott"));
        store_source(&path, input(a, None, "tartalom")).unwrap();
        // ha az aláíró hibát ad (pl. nincs kiválasztott tanúsítvány), semmi nem marad félig
        let refused = sign_log_with_card(&path, a, &|_: &[u8]| Err("Nem választottál tanúsítványt.".to_string()), &fake_verifier).unwrap_err();
        assert!(refused.contains("tanúsítványt"));
        let conn = get_connection(&path).unwrap();
        assert_eq!(check_card_signatures(&conn, a, &fake_verifier).unwrap().len(), 0);
        // sikeres aláírás
        let result = sign_log_with_card(&path, a, &fake_signer, &fake_verifier).unwrap();
        assert_eq!(result.signer.subject, "Dr. Teszt");
        assert!(Path::new(&result.signature_path).exists());
        let report = evidence::verify(&conn, a).unwrap();
        assert!(report.ok && report.entries == 2, "{:?}", report.problems);
        let checks = check_card_signatures(&conn, a, &fake_verifier).unwrap();
        assert!(checks.len() == 1 && checks[0].ok, "{:?}", checks.iter().map(|c| c.message.clone()).collect::<Vec<_>>());
        // az aláírt export vagy az aláírás átírása kiderül
        fs::write(&result.signature_path, "hamis").unwrap();
        let tampered = check_card_signatures(&conn, a, &fake_verifier).unwrap();
        assert!(!tampered[0].ok && tampered[0].message.contains("aláírásfájl megváltozott"), "{}", tampered[0].message);
        assert!(evidence::verify(&conn, a).unwrap().problems.iter().any(|p| p.contains("aláírásfájlja megváltozott")));
        // sérült lánccal nem ír alá
        conn.execute_batch("DROP TRIGGER trg_evidence_log_no_update; UPDATE evidence_log SET payload = '{}' WHERE seq = 1;").unwrap();
        assert!(sign_log_with_card(&path, a, &fake_signer, &fake_verifier).unwrap_err().contains("eltérést"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn delete_case_removes_run_results_and_issued_versions_with_their_files() {
        let (dir, path) = temp_db("delete");
        let a = make_case(&path, "Törlendő");
        let b = make_case(&path, "Megmaradó");
        let run_a = make_run(&path, a);
        let run_b = make_run(&path, b);
        let conn = get_connection(&path).unwrap();
        conn.execute("INSERT INTO run_results (run_id, url_key, url) VALUES (?1, 'k', 'https://a.hu')", params![run_a]).unwrap();
        conn.execute("INSERT INTO run_results (run_id, url_key, url) VALUES (?1, 'k', 'https://b.hu')", params![run_b]).unwrap();
        let report = dir.join("reports").join("v1.md");
        fs::create_dir_all(report.parent().unwrap()).unwrap();
        fs::write(&report, "kiadott").unwrap();
        conn.execute(
            "INSERT INTO report_versions (case_id, version, approved_by, approved_at, final_opinion, snapshot, snapshot_hash, content, content_hash, file_path)
             VALUES (?1, 1, 'Dr. T', 't', 'k', '{}', 'h', 'c', 'h', ?2)",
            params![a, report.to_string_lossy()],
        )
        .unwrap();
        // kiadott verzió élő ügynél nem törölhető
        assert!(conn.execute("DELETE FROM report_versions WHERE case_id = ?1", params![a]).is_err());
        drop(conn);

        remove_case(&path, a).unwrap();
        let conn = get_connection(&path).unwrap();
        let count = |sql: &str| -> i64 { conn.query_row(sql, [], |r| r.get(0)).unwrap() };
        assert_eq!(count("SELECT COUNT(*) FROM run_results WHERE url = 'https://a.hu'"), 0, "nem maradhat árva futam-találat");
        assert_eq!(count("SELECT COUNT(*) FROM run_results WHERE url = 'https://b.hu'"), 1, "a másik ügy érintetlen");
        assert_eq!(count("SELECT COUNT(*) FROM report_versions"), 0);
        assert!(!report.exists(), "a kiadott fájl is törlődik");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn two_sample_cases_stay_separate_through_archive_and_final_release() {
        // az audit javasolt mintaügyei: két ügy, ügyenként saját kereséssel és felismerhető melléklettel
        let (dir, path) = temp_db("samples");
        let metszes = make_case(&path, "Ültetvény metszése");
        let takaritas = make_case(&path, "Takarítási díj");
        let run_m = make_run(&path, metszes);
        let run_t = make_run(&path, takaritas);

        let m = store_source(&path, input(metszes, Some(run_m), "MUNKANAPLÓ: 12 óra metszés")).unwrap();
        let t = store_source(&path, input(takaritas, Some(run_t), "DÍJJEGYZÉK: 2 500 Ft/óra")).unwrap();
        // keresztbe nem menthető
        assert!(store_source(&path, input(metszes, Some(run_t), "idegen")).is_err());
        assert!(store_source(&path, input(takaritas, Some(run_m), "idegen")).is_err());

        let conn = get_connection(&path).unwrap();
        for id in [m.id, t.id] {
            conn.execute(
                "UPDATE sources SET source_status = 'validalt', usability_decision = 'felhasznalhato', proof_summary = 'alátámasztja', reviewer_name = 'Dr. Minta', reviewed_at = '2026-02-01' WHERE id = ?1",
                params![id],
            )
            .unwrap();
        }
        conn.execute(
            "UPDATE cases SET report_status = 'veglegesitett', finalizable = 'igen', final_opinion = 'A metszés értéke 480 000 Ft.', open_questions = '' WHERE id = ?1",
            params![metszes],
        )
        .unwrap();

        let reports = dir.join("reports");
        let info = release::approve(&conn, &archive_dir_for(&path), &reports, metszes, "Dr. Minta Szakértő", "# Riport\nA metszés értéke 480 000 Ft.\n", "2026-03-01 09:00:00").unwrap();
        let issued = fs::read_to_string(&info.file_path).unwrap();
        assert!(issued.contains("MUNKANAPLÓ") || issued.contains(&m.hash), "a saját melléklet szerepel a záradékban");
        assert!(issued.contains(&m.hash));
        assert!(!issued.contains(&t.hash), "a másik ügy melléklete nem kerülhet a kiadásba");
        // a másik ügy nem véglegesített, tehát nem adható ki
        assert!(release::approve(&conn, &archive_dir_for(&path), &reports, takaritas, "Dr. Minta Szakértő", "# Riport", "2026-03-01 09:00:00").is_err());
        assert!(release::list_versions(&conn, takaritas).unwrap().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn migration_v3_lists_legacy_mismatches_and_reinstalls_guards() {
        let (dir, path) = temp_db("migrate");
        let a = make_case(&path, "A");
        let b = make_case(&path, "B");
        let run_a = make_run(&path, a);
        let conn = get_connection(&path).unwrap();
        // v2 állapot szimulálása: nincsenek triggerek, és van egy régi, ellentmondó rekord
        for name in ["trg_sources_run_same_case_ins", "trg_sources_run_same_case_upd"] {
            conn.execute(&format!("DROP TRIGGER {name}"), []).unwrap();
        }
        conn.execute("INSERT INTO sources (case_id, search_run_id, title) VALUES (?1, ?2, 'régi idegen')", params![b, run_a]).unwrap();
        conn.pragma_update(None, "user_version", 2).unwrap();

        migrate_schema(&conn).unwrap();

        let (case, action): (i64, String) = conn
            .query_row("SELECT case_id, action_type FROM audit_logs WHERE action_type = 'integrity_legacy_mismatch'", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
        assert_eq!((case, action.as_str()), (b, "integrity_legacy_mismatch"));
        let kept: i64 = conn.query_row("SELECT case_id FROM sources WHERE title = 'régi idegen'", [], |r| r.get(0)).unwrap();
        assert_eq!(kept, b, "a régi rekord nem módosul");
        // az új ellentmondó mentés már nem megy át
        assert!(conn.execute("INSERT INTO sources (case_id, search_run_id, title) VALUES (?1, ?2, 'új idegen')", params![b, run_a]).is_err());
        // és a lépés ismételhető
        conn.pragma_update(None, "user_version", 2).unwrap();
        migrate_schema(&conn).unwrap();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn migrate_schema_upgrades_legacy_db_and_preserves_data() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute(
            "CREATE TABLE cases (id INTEGER PRIMARY KEY AUTOINCREMENT, title TEXT NOT NULL, description TEXT, deadline TEXT, status TEXT, created_at TEXT)",
            [],
        )
        .unwrap();
        conn.execute("CREATE TABLE sources (id INTEGER PRIMARY KEY, case_id INTEGER)", [])
            .unwrap();
        conn.execute("CREATE TABLE search_runs (id INTEGER PRIMARY KEY, case_id INTEGER)", [])
            .unwrap();
        conn.execute(
            "INSERT INTO cases (title, description) VALUES ('Teszt ügy', 'leiras')",
            [],
        )
        .unwrap();

        migrate_schema(&conn).unwrap();

        assert!(table_has_column(&conn, "cases", "report_status").unwrap());
        assert!(table_has_column(&conn, "sources", "missing_points").unwrap());
        assert!(table_has_column(&conn, "search_runs", "note").unwrap());
        let version: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let title: String = conn
            .query_row("SELECT title FROM cases WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(title, "Teszt ügy");
    }

    #[test]
    fn migrate_schema_is_idempotent() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute("CREATE TABLE cases (id INTEGER PRIMARY KEY)", []).unwrap();
        conn.execute("CREATE TABLE sources (id INTEGER PRIMARY KEY)", []).unwrap();
        conn.execute("CREATE TABLE search_runs (id INTEGER PRIMARY KEY)", []).unwrap();
        migrate_schema(&conn).unwrap();
        migrate_schema(&conn).unwrap(); // no-op a user_version kapun
        let version: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
    }

    #[test]
    fn detect_archive_metadata_parses_wayback_snapshot() {
        let (original, archived, snapshot) =
            detect_archive_metadata("https://web.archive.org/web/20200101000000/https://example.com/page");
        assert_eq!(original, "https://example.com/page");
        assert_eq!(archived, "https://web.archive.org/web/20200101000000/https://example.com/page");
        assert_eq!(snapshot, "20200101000000");
    }

    #[test]
    fn detect_archive_metadata_passes_live_urls_through() {
        let (original, archived, snapshot) = detect_archive_metadata("https://example.com/page");
        assert_eq!(original, "https://example.com/page");
        assert!(archived.is_empty());
        assert!(snapshot.is_empty());
    }

}
