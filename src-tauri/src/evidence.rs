//! Bizonyíték-napló: aláírt, láncolt (hash-lánc) rögzítési napló és RFC 3161 időbélyeg.
//!
//! Mit ad: minden rögzítés (forrás archiválása, keresési futam) egy bejegyzés, amely az
//! előző bejegyzés hash-ét is tartalmazza, és ed25519-kulccsal alá van írva. Utólagos
//! módosítás, törlés vagy átrendezés a lánc ellenőrzésekor kiderül. A lánc fejére külső
//! időbélyeg-szolgáltatótól (TSA) kérhető időbélyeg.
//!
//! Mit nem ad: a helyi kulcs integritást igazol, aláíró személyazonosságot nem. A TSA
//! aláírását az alkalmazás nem ellenőrzi tanúsítványlánccal (azt az exportált .tsr fájlon
//! `openssl ts -verify` végzi); a lánc és a TSA által aláírt hash egyezését igen.

use chrono::{Local, SecondsFormat, Utc};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::Path;

pub const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";

const SCHEMA: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS evidence_keys (
        key_id TEXT PRIMARY KEY,
        public_key TEXT NOT NULL,
        created_at TEXT NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS evidence_log (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        case_id INTEGER NOT NULL,
        seq INTEGER NOT NULL,
        ts_utc TEXT NOT NULL,
        ts_local TEXT NOT NULL,
        event_type TEXT NOT NULL,
        source_id INTEGER,
        payload TEXT NOT NULL,
        payload_hash TEXT NOT NULL,
        prev_hash TEXT NOT NULL,
        entry_hash TEXT NOT NULL,
        key_id TEXT NOT NULL,
        signature TEXT NOT NULL,
        UNIQUE (case_id, seq)
    )",
    "CREATE TABLE IF NOT EXISTS evidence_timestamps (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        case_id INTEGER NOT NULL,
        head_seq INTEGER NOT NULL,
        head_hash TEXT NOT NULL,
        tsa_url TEXT NOT NULL,
        gen_time TEXT NOT NULL,
        requested_at TEXT NOT NULL,
        token BLOB NOT NULL
    )",
    "CREATE INDEX IF NOT EXISTS idx_evidence_log_case ON evidence_log(case_id, seq)",
    // csak hozzáfűzhető: módosítás tilos, törlés csak az ügy törlésével együtt
    "CREATE TRIGGER IF NOT EXISTS trg_evidence_log_no_update BEFORE UPDATE ON evidence_log
     BEGIN SELECT RAISE(ABORT, 'A bizonyíték-napló nem módosítható.'); END",
    "CREATE TRIGGER IF NOT EXISTS trg_evidence_log_no_delete BEFORE DELETE ON evidence_log
     WHEN EXISTS (SELECT 1 FROM cases WHERE id = OLD.case_id)
     BEGIN SELECT RAISE(ABORT, 'A bizonyíték-napló nem törölhető (csak az ügy törlésével együtt).'); END",
    "CREATE TRIGGER IF NOT EXISTS trg_evidence_ts_no_update BEFORE UPDATE ON evidence_timestamps
     BEGIN SELECT RAISE(ABORT, 'Az időbélyeg nem módosítható.'); END",
    "CREATE TRIGGER IF NOT EXISTS trg_evidence_ts_no_delete BEFORE DELETE ON evidence_timestamps
     WHEN EXISTS (SELECT 1 FROM cases WHERE id = OLD.case_id)
     BEGIN SELECT RAISE(ABORT, 'Az időbélyeg nem törölhető (csak az ügy törlésével együtt).'); END",
    "CREATE TRIGGER IF NOT EXISTS trg_evidence_keys_no_update BEFORE UPDATE ON evidence_keys
     BEGIN SELECT RAISE(ABORT, 'A nyilvános kulcs nem módosítható.'); END",
    "CREATE TRIGGER IF NOT EXISTS trg_evidence_keys_no_delete BEFORE DELETE ON evidence_keys
     BEGIN SELECT RAISE(ABORT, 'A nyilvános kulcs nem törölhető.'); END",
];

pub fn install_schema(conn: &Connection) -> Result<(), String> {
    for sql in SCHEMA {
        conn.execute(sql, []).map_err(|e| format!("Bizonyíték-napló séma hiba: {e}"))?;
    }
    Ok(())
}

/// Az ügy törlésekor: a napló sorai az ügy sorának törlése után törölhetők.
pub fn delete_case_rows(conn: &Connection, case_id: i64) -> Result<(), String> {
    conn.execute("DELETE FROM evidence_timestamps WHERE case_id = ?1", params![case_id])
        .map_err(|e| e.to_string())?;
    conn.execute("DELETE FROM evidence_log WHERE case_id = ?1", params![case_id])
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

pub fn key_id_of(key: &VerifyingKey) -> String {
    sha256_hex(key.as_bytes())[..16].to_string()
}

/// A kulcsfájl az adatbázis mellett él; ha nincs, létrejön. A fájl titkos kulcsot tartalmaz:
/// aki másolja, a nevünkben írhat alá, ezért a gépen kell maradnia.
pub fn load_or_create_key(db_path: &str) -> Result<SigningKey, String> {
    let path = Path::new(db_path).with_file_name("irbr_signing.key");
    if let Ok(text) = std::fs::read_to_string(&path) {
        let bytes = hex::decode(text.trim()).map_err(|_| "A kulcsfájl sérült.".to_string())?;
        let array: [u8; 32] = bytes.try_into().map_err(|_| "A kulcsfájl hossza hibás.".to_string())?;
        return Ok(SigningKey::from_bytes(&array));
    }
    let mut secret = [0u8; 32];
    rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut secret);
    let key = SigningKey::from_bytes(&secret);
    std::fs::write(&path, hex::encode(key.to_bytes())).map_err(|e| format!("A kulcsfájl nem írható: {e}"))?;
    Ok(key)
}

fn register_key(conn: &Connection, key: &SigningKey) -> Result<String, String> {
    let verifying = key.verifying_key();
    let id = key_id_of(&verifying);
    conn.execute(
        "INSERT OR IGNORE INTO evidence_keys (key_id, public_key, created_at) VALUES (?1, ?2, ?3)",
        params![id, hex::encode(verifying.as_bytes()), Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)],
    )
    .map_err(|e| e.to_string())?;
    Ok(id)
}

fn entry_hash_of(case_id: i64, seq: i64, ts_utc: &str, event_type: &str, prev_hash: &str, payload_hash: &str) -> String {
    sha256_hex(format!("IRBR-EVIDENCE-v1\n{case_id}\n{seq}\n{ts_utc}\n{event_type}\n{prev_hash}\n{payload_hash}").as_bytes())
}

/// Új bejegyzés a lánc végére. A payload kulcsai rendezettek (serde_json BTreeMap), így a
/// szöveges alak és a hash determinisztikus.
pub fn append(
    conn: &Connection,
    key: &SigningKey,
    case_id: i64,
    event_type: &str,
    source_id: Option<i64>,
    mut payload: Value,
) -> Result<i64, String> {
    let key_id = register_key(conn, key)?;
    if let Value::Object(map) = &mut payload {
        map.insert("app_version".into(), json!(env!("CARGO_PKG_VERSION")));
        map.insert("os".into(), json!(std::env::consts::OS));
        map.insert("local_time".into(), json!(Local::now().format("%Y-%m-%d %H:%M:%S %z").to_string()));
    }
    let payload_text = serde_json::to_string(&payload).map_err(|e| e.to_string())?;
    let payload_hash = sha256_hex(payload_text.as_bytes());
    let ts_utc = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    let ts_local = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();

    conn.execute_batch("BEGIN IMMEDIATE").map_err(|e| e.to_string())?;
    let result = (|| -> Result<i64, String> {
        let last: Option<(i64, String)> = conn
            .query_row(
                "SELECT seq, entry_hash FROM evidence_log WHERE case_id = ?1 ORDER BY seq DESC LIMIT 1",
                params![case_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let (seq, prev_hash) = match last {
            Some((seq, hash)) => (seq + 1, hash),
            None => (1, GENESIS.to_string()),
        };
        let entry_hash = entry_hash_of(case_id, seq, &ts_utc, event_type, &prev_hash, &payload_hash);
        let signature = hex::encode(key.sign(entry_hash.as_bytes()).to_bytes());
        conn.execute(
            "INSERT INTO evidence_log (case_id, seq, ts_utc, ts_local, event_type, source_id, payload, payload_hash, prev_hash, entry_hash, key_id, signature)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![case_id, seq, ts_utc, ts_local, event_type, source_id, payload_text, payload_hash, prev_hash, entry_hash, key_id, signature],
        )
        .map_err(|e| e.to_string())?;
        Ok(seq)
    })();
    match result {
        Ok(seq) => {
            conn.execute_batch("COMMIT").map_err(|e| e.to_string())?;
            Ok(seq)
        }
        Err(error) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(error)
        }
    }
}

#[derive(Serialize, Clone, Debug)]
pub struct TimestampInfo {
    pub id: i64,
    pub head_seq: i64,
    pub head_hash: String,
    pub tsa_url: String,
    pub gen_time: String,
    pub requested_at: String,
}

#[derive(Serialize, Debug)]
pub struct VerifyReport {
    pub ok: bool,
    pub entries: i64,
    pub head_hash: String,
    pub problems: Vec<String>,
    pub timestamps: Vec<TimestampInfo>,
    /// Az utolsó időbélyeg után rögzített, még időbélyeg nélküli bejegyzések száma.
    pub untimestamped: i64,
    pub key_ids: Vec<String>,
}

fn sha256_file(path: &str) -> Option<String> {
    std::fs::read(path).ok().map(|bytes| sha256_hex(&bytes))
}

fn timestamps(conn: &Connection, case_id: i64) -> Result<Vec<TimestampInfo>, String> {
    let mut stmt = conn
        .prepare("SELECT id, head_seq, head_hash, tsa_url, gen_time, requested_at FROM evidence_timestamps WHERE case_id = ?1 ORDER BY id")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![case_id], |r| {
            Ok(TimestampInfo { id: r.get(0)?, head_seq: r.get(1)?, head_hash: r.get(2)?, tsa_url: r.get(3)?, gen_time: r.get(4)?, requested_at: r.get(5)? })
        })
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
}

/// Újraszámolja a láncot, az aláírásokat, az időbélyegek lánc-hivatkozását és az archivált
/// fájlok hash-ét. A hibákat felsorolja, nem áll meg az elsőnél.
pub fn verify(conn: &Connection, case_id: i64) -> Result<VerifyReport, String> {
    let mut problems = Vec::new();
    let mut stmt = conn
        .prepare("SELECT seq, ts_utc, event_type, source_id, payload, payload_hash, prev_hash, entry_hash, key_id, signature FROM evidence_log WHERE case_id = ?1 ORDER BY seq")
        .map_err(|e| e.to_string())?;
    let rows: Vec<(i64, String, String, Option<i64>, String, String, String, String, String, String)> = stmt
        .query_map(params![case_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?))
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;

    let mut prev = GENESIS.to_string();
    let mut expected_seq = 1;
    let mut key_ids: Vec<String> = Vec::new();
    let mut hashes: std::collections::HashMap<i64, String> = std::collections::HashMap::new();
    for (seq, ts_utc, event_type, source_id, payload, payload_hash, prev_hash, entry_hash, key_id, signature) in &rows {
        if *seq != expected_seq {
            problems.push(format!("A {expected_seq}. sorszámú bejegyzés hiányzik (a következő: {seq})."));
            expected_seq = *seq;
        }
        expected_seq += 1;
        if *prev_hash != prev {
            problems.push(format!("A(z) {seq}. bejegyzés nem az előzőhöz kapcsolódik (a lánc megszakadt)."));
        }
        if sha256_hex(payload.as_bytes()) != *payload_hash {
            problems.push(format!("A(z) {seq}. bejegyzés tartalma nem egyezik a rögzített hash-sel."));
        }
        if entry_hash_of(case_id, *seq, ts_utc, event_type, prev_hash, payload_hash) != *entry_hash {
            problems.push(format!("A(z) {seq}. bejegyzés hash-e nem egyezik."));
        }
        let public: Option<String> = conn
            .query_row("SELECT public_key FROM evidence_keys WHERE key_id = ?1", params![key_id], |r| r.get(0))
            .optional()
            .map_err(|e| e.to_string())?;
        let valid = public
            .and_then(|p| hex::decode(p).ok())
            .and_then(|b| <[u8; 32]>::try_from(b).ok())
            .and_then(|b| VerifyingKey::from_bytes(&b).ok())
            .zip(hex::decode(signature).ok().and_then(|b| <[u8; 64]>::try_from(b).ok()).map(|b| Signature::from_bytes(&b)))
            .map(|(key, sig)| key.verify(entry_hash.as_bytes(), &sig).is_ok())
            .unwrap_or(false);
        if !valid {
            problems.push(format!("A(z) {seq}. bejegyzés aláírása érvénytelen vagy ismeretlen kulccsal készült."));
        }
        if !key_ids.contains(key_id) {
            key_ids.push(key_id.clone());
        }
        // az archivált forrás: a rögzített hash a forrásrekordhoz és a fájlhoz is illeszkedjen
        if let (Some(id), "source_archived") = (source_id, event_type.as_str()) {
            let logged = serde_json::from_str::<Value>(payload)
                .ok()
                .and_then(|v| v.get("content_sha256").and_then(|h| h.as_str().map(str::to_string)));
            let row: Option<(String, String)> = conn
                .query_row("SELECT hash, file_path FROM sources WHERE id = ?1 AND case_id = ?2", params![id, case_id], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()
                .map_err(|e| e.to_string())?;
            match (row, logged) {
                (Some((hash, path)), Some(logged)) => {
                    if hash != logged {
                        problems.push(format!("A(z) {seq}. bejegyzés forrásának hash-e eltér a naplózottól (a forrásrekord megváltozott)."));
                    }
                    match sha256_file(&path) {
                        Some(file_hash) if file_hash == logged => {}
                        Some(_) => problems.push(format!("A(z) {seq}. bejegyzés archivált fájlja megváltozott.")),
                        None => problems.push(format!("A(z) {seq}. bejegyzés archivált fájlja nem található.")),
                    }
                }
                (None, _) => problems.push(format!("A(z) {seq}. bejegyzés forrása már nem létezik az ügyben.")),
                (_, None) => problems.push(format!("A(z) {seq}. bejegyzésből hiányzik a forrás hash-e.")),
            }
        }
        // képkivágás: a teljes nézet és a kivágás fájlja is egyezzen a naplózott hash-sel
        if event_type == "screenshot_captured" {
            if let Ok(value) = serde_json::from_str::<Value>(payload) {
                for (file_key, hash_key, name) in [("full_file", "full_sha256", "teljes nézet képe"), ("crop_file", "crop_sha256", "kivágás képe")] {
                    let path = value.get(file_key).and_then(|v| v.as_str()).unwrap_or("");
                    let logged = value.get(hash_key).and_then(|v| v.as_str()).unwrap_or("");
                    match sha256_file(path) {
                        Some(hash) if hash == logged && !logged.is_empty() => {}
                        Some(_) => problems.push(format!("A(z) {seq}. bejegyzés {name} megváltozott.")),
                        None => problems.push(format!("A(z) {seq}. bejegyzés {name} nem található.")),
                    }
                }
            }
        }
        // PDF-mentés: a PDF fájl hash-e egyezzen a naplózottal
        if event_type == "pdf_captured" {
            if let Ok(value) = serde_json::from_str::<Value>(payload) {
                let path = value.get("pdf_file").and_then(|v| v.as_str()).unwrap_or("");
                let logged = value.get("pdf_sha256").and_then(|v| v.as_str()).unwrap_or("");
                match sha256_file(path) {
                    Some(hash) if hash == logged && !logged.is_empty() => {}
                    Some(_) => problems.push(format!("A(z) {seq}. bejegyzés PDF-je megváltozott.")),
                    None => problems.push(format!("A(z) {seq}. bejegyzés PDF-je nem található.")),
                }
            }
        }
        // kártyás aláírás: az aláírt export és az aláírásfájl hash-e egyezzen a naplózottal
        if event_type == "card_signed" {
            if let Ok(value) = serde_json::from_str::<Value>(payload) {
                for (file_key, hash_key, name) in [("json_file", "json_sha256", "aláírt exportfájlja"), ("signature_file", "signature_sha256", "aláírásfájlja")] {
                    let path = value.get(file_key).and_then(|v| v.as_str()).unwrap_or("");
                    let logged = value.get(hash_key).and_then(|v| v.as_str()).unwrap_or("");
                    match sha256_file(path) {
                        Some(hash) if hash == logged && !logged.is_empty() => {}
                        Some(_) => problems.push(format!("A(z) {seq}. bejegyzés {name} megváltozott.")),
                        None => problems.push(format!("A(z) {seq}. bejegyzés {name} nem található.")),
                    }
                }
            }
        }
        prev = entry_hash.clone();
        hashes.insert(*seq, entry_hash.clone());
    }

    let stamps = timestamps(conn, case_id)?;
    for stamp in &stamps {
        match hashes.get(&stamp.head_seq) {
            Some(hash) if *hash == stamp.head_hash => {}
            _ => problems.push(format!("Az időbélyeg ({}. bejegyzésig) nem illeszkedik a laphoz: a lánc az időbélyegzés után megváltozott.", stamp.head_seq)),
        }
    }
    let stamped_to = stamps.iter().map(|s| s.head_seq).max().unwrap_or(0);
    let last_seq = rows.last().map(|r| r.0).unwrap_or(0);
    Ok(VerifyReport {
        ok: problems.is_empty(),
        entries: rows.len() as i64,
        head_hash: rows.last().map(|r| r.7.clone()).unwrap_or_else(|| GENESIS.to_string()),
        problems,
        timestamps: stamps,
        untimestamped: (last_seq - stamped_to).max(0),
        key_ids,
    })
}

// ---------------------------------------------------------------- RFC 3161 ----

fn der(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    let len = content.len();
    if len < 0x80 {
        out.push(len as u8);
    } else {
        let bytes: Vec<u8> = len.to_be_bytes().iter().copied().skip_while(|b| *b == 0).collect();
        out.push(0x80 | bytes.len() as u8);
        out.extend(bytes);
    }
    out.extend_from_slice(content);
    out
}

const OID_SHA256: &[u8] = &[0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01];
const OID_TSTINFO: &[u8] = &[0x06, 0x0B, 0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x09, 0x10, 0x01, 0x04];

/// TimeStampReq (RFC 3161): SHA-256 lenyomat, egyszeri nonce, a TSA tanúsítványát is kérjük.
pub fn build_request(digest: &[u8; 32], nonce: &[u8; 8]) -> Vec<u8> {
    let alg = der(0x30, &[OID_SHA256, &[0x05, 0x00]].concat());
    let imprint = der(0x30, &[alg, der(0x04, digest)].concat());
    let mut nonce = *nonce;
    nonce[0] = (nonce[0] & 0x7F) | 0x01; // pozitív, minimális hosszú INTEGER
    der(0x30, &[der(0x02, &[1]), imprint, der(0x02, &nonce), der(0x01, &[0xFF])].concat())
}

/// Egy DER elem: (tag, tartalom, a következő elem kezdete).
fn read_tlv(data: &[u8]) -> Option<(u8, &[u8], usize)> {
    let tag = *data.first()?;
    let first = *data.get(1)?;
    let (len, header) = if first < 0x80 {
        (first as usize, 2)
    } else {
        let n = (first & 0x7F) as usize;
        if n == 0 || n > 4 {
            return None;
        }
        let mut len = 0usize;
        for b in data.get(2..2 + n)? {
            len = (len << 8) | *b as usize;
        }
        (len, 2 + n)
    };
    let content = data.get(header..header.checked_add(len)?)?;
    Some((tag, content, header + len))
}

fn children(data: &[u8]) -> Option<Vec<(u8, &[u8])>> {
    let mut out = Vec::new();
    let mut rest = data;
    while !rest.is_empty() {
        let (tag, content, used) = read_tlv(rest)?;
        out.push((tag, content));
        rest = &rest[used..];
    }
    Some(out)
}

fn strip_zeros(bytes: &[u8]) -> &[u8] {
    let skip = bytes.iter().take_while(|b| **b == 0).count();
    &bytes[skip.min(bytes.len().saturating_sub(1))..]
}

#[derive(Debug, PartialEq)]
pub struct ParsedToken {
    pub gen_time: String,
}

/// Ellenőrzi a TSA válaszát: státusz, a TSTInfo lenyomata és nonce-a a mi kérésünkre vonatkozik-e.
/// A CMS-aláírás tanúsítványláncát nem ellenőrzi (lásd a modul leírását).
pub fn parse_response(resp: &[u8], digest: &[u8; 32], nonce: &[u8; 8]) -> Result<ParsedToken, String> {
    let bad = || "A TSA válasza nem értelmezhető.".to_string();
    let (tag, body, _) = read_tlv(resp).ok_or_else(bad)?;
    if tag != 0x30 {
        return Err(bad());
    }
    let top = children(body).ok_or_else(bad)?;
    let status_info = top.first().filter(|(t, _)| *t == 0x30).ok_or_else(bad)?;
    let status = children(status_info.1).and_then(|c| c.first().map(|(_, v)| strip_zeros(v).to_vec())).ok_or_else(bad)?;
    if status != [0] && status != [1] {
        return Err(format!("A TSA elutasította a kérést (státusz: {}).", hex::encode(status)));
    }
    let pos = resp.windows(OID_TSTINFO.len()).position(|w| w == OID_TSTINFO).ok_or("A válaszban nincs időbélyeg-token.")?;
    let after = &resp[pos + OID_TSTINFO.len()..];
    let (tag, explicit, _) = read_tlv(after).ok_or_else(bad)?;
    if tag != 0xA0 {
        return Err(bad());
    }
    let (tag, tst_der, _) = read_tlv(explicit).ok_or_else(bad)?;
    if tag != 0x04 {
        return Err(bad());
    }
    let (tag, tst, _) = read_tlv(tst_der).ok_or_else(bad)?;
    if tag != 0x30 {
        return Err(bad());
    }
    let items = children(tst).ok_or_else(bad)?;
    // version, policy, messageImprint, serial, genTime, [accuracy], [ordering], [nonce]
    let imprint = items.get(2).filter(|(t, _)| *t == 0x30).ok_or_else(bad)?;
    let imprint_items = children(imprint.1).ok_or_else(bad)?;
    let hash = imprint_items.get(1).map(|(_, v)| *v).ok_or_else(bad)?;
    if hash != digest {
        return Err("A TSA nem a mi lenyomatunkat bélyegezte meg.".into());
    }
    let (_, gen) = items.get(4).filter(|(t, _)| *t == 0x18).ok_or_else(bad)?;
    let gen_time = String::from_utf8_lossy(gen).to_string();
    let mut expected = *nonce;
    expected[0] = (expected[0] & 0x7F) | 0x01;
    let got = items.iter().skip(5).find(|(t, _)| *t == 0x02).map(|(_, v)| strip_zeros(v));
    if got != Some(strip_zeros(&expected)) {
        return Err("A TSA válaszának nonce-a nem egyezik (lehetséges visszajátszott válasz).".into());
    }
    Ok(ParsedToken { gen_time })
}

/// Időbélyeget kér a lánc jelenlegi fejére. Csak http:// címet fogad el (az RFC 3161 token
/// maga aláírt, a szolgáltatók jellemzően http-n szolgálnak).
pub fn timestamp_head(conn: &Connection, case_id: i64, tsa_url: &str) -> Result<TimestampInfo, String> {
    if !tsa_url.starts_with("http://") {
        return Err("A TSA címének http://-vel kell kezdődnie.".into());
    }
    let head: Option<(i64, String)> = conn
        .query_row("SELECT seq, entry_hash FROM evidence_log WHERE case_id = ?1 ORDER BY seq DESC LIMIT 1", params![case_id], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()
        .map_err(|e| e.to_string())?;
    let (head_seq, head_hash) = head.ok_or("Az ügyben még nincs naplózott rögzítés.")?;
    let digest: [u8; 32] = hex::decode(&head_hash).map_err(|e| e.to_string())?.try_into().map_err(|_| "Hibás hash.".to_string())?;
    let mut nonce = [0u8; 8];
    rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut nonce);
    let request = build_request(&digest, &nonce);

    let response = ureq::post(tsa_url)
        .set("Content-Type", "application/timestamp-query")
        .timeout(std::time::Duration::from_secs(30))
        .send_bytes(&request)
        .map_err(|e| format!("A TSA nem érhető el: {e}"))?;
    let mut body = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(response.into_reader(), 1_000_000), &mut body).map_err(|e| e.to_string())?;
    let parsed = parse_response(&body, &digest, &nonce)?;

    let requested_at = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    conn.execute(
        "INSERT INTO evidence_timestamps (case_id, head_seq, head_hash, tsa_url, gen_time, requested_at, token) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![case_id, head_seq, head_hash, tsa_url, parsed.gen_time, requested_at, body],
    )
    .map_err(|e| e.to_string())?;
    Ok(TimestampInfo { id: conn.last_insert_rowid(), head_seq, head_hash, tsa_url: tsa_url.to_string(), gen_time: parsed.gen_time, requested_at })
}

/// Külső ellenőrzéshez: JSON a bejegyzésekkel, a nyilvános kulccsal és az időbélyegekkel,
/// valamint az időbélyeg-tokenek (.tsr) külön fájlokban a megadott mappába.
pub fn export_package(conn: &Connection, case_id: i64, dir: &Path) -> Result<String, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let report = verify(conn, case_id)?;
    let mut stmt = conn
        .prepare("SELECT seq, ts_utc, ts_local, event_type, source_id, payload, payload_hash, prev_hash, entry_hash, key_id, signature FROM evidence_log WHERE case_id = ?1 ORDER BY seq")
        .map_err(|e| e.to_string())?;
    let entries: Vec<Value> = stmt
        .query_map(params![case_id], |r| {
            Ok(json!({
                "seq": r.get::<_, i64>(0)?, "ts_utc": r.get::<_, String>(1)?, "ts_local": r.get::<_, String>(2)?,
                "event_type": r.get::<_, String>(3)?, "source_id": r.get::<_, Option<i64>>(4)?,
                "payload": serde_json::from_str::<Value>(&r.get::<_, String>(5)?).unwrap_or(Value::Null),
                "payload_hash": r.get::<_, String>(6)?, "prev_hash": r.get::<_, String>(7)?,
                "entry_hash": r.get::<_, String>(8)?, "key_id": r.get::<_, String>(9)?, "signature": r.get::<_, String>(10)?,
            }))
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    let mut keys = Vec::new();
    for id in &report.key_ids {
        let public: String = conn.query_row("SELECT public_key FROM evidence_keys WHERE key_id = ?1", params![id], |r| r.get(0)).map_err(|e| e.to_string())?;
        keys.push(json!({"key_id": id, "algorithm": "ed25519", "public_key_hex": public}));
    }
    let stamp = Local::now().format("%Y%m%d_%H%M%S");
    let mut stamp_files = Vec::new();
    for info in &report.timestamps {
        let token: Vec<u8> = conn.query_row("SELECT token FROM evidence_timestamps WHERE id = ?1", params![info.id], |r| r.get(0)).map_err(|e| e.to_string())?;
        let name = format!("irbr_idobelyeg_{case_id}_{}_{stamp}.tsr", info.head_seq);
        std::fs::write(dir.join(&name), &token).map_err(|e| e.to_string())?;
        stamp_files.push(json!({"file": name, "head_seq": info.head_seq, "head_hash": info.head_hash, "tsa_url": info.tsa_url, "gen_time": info.gen_time}));
    }
    let doc = json!({
        "format": "IRBR bizonyíték-napló v1",
        "case_id": case_id,
        "exported_at": Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
        "verification": {"ok": report.ok, "problems": report.problems, "untimestamped_entries": report.untimestamped},
        "hash_rule": "entry_hash = SHA-256(\"IRBR-EVIDENCE-v1\\n\" + case_id + \"\\n\" + seq + \"\\n\" + ts_utc + \"\\n\" + event_type + \"\\n\" + prev_hash + \"\\n\" + payload_hash); a payload_hash a payload szöveges (rendezett kulcsú) JSON-jának SHA-256-ja; az aláírás az entry_hash szövegén készült ed25519 aláírás.",
        "keys": keys,
        "entries": entries,
        "timestamps": stamp_files,
        "timestamp_check": "Az .tsr fájl a head_hash (SHA-256) lenyomatára kért RFC 3161 időbélyeg. Ellenőrzés: openssl ts -verify -in <fájl>.tsr -digest <head_hash> -sha256 -CAfile <TSA-tanúsítványlánc.pem>",
    });
    let path = dir.join(format!("irbr_bizonyitek_naplo_{case_id}_{stamp}.json"));
    std::fs::write(&path, serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    Ok(path.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conn() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch("CREATE TABLE cases (id INTEGER PRIMARY KEY); CREATE TABLE sources (id INTEGER PRIMARY KEY, case_id INTEGER, hash TEXT, file_path TEXT);").unwrap();
        c.execute("INSERT INTO cases (id) VALUES (1)", []).unwrap();
        install_schema(&c).unwrap();
        c
    }
    fn key() -> SigningKey {
        SigningKey::from_bytes(&[7u8; 32])
    }

    #[test]
    fn chain_verifies_and_detects_tampering() {
        let c = conn();
        let k = key();
        for i in 0..3 {
            append(&c, &k, 1, "search_run", None, json!({"query": format!("q{i}")})).unwrap();
        }
        let ok = verify(&c, 1).unwrap();
        assert!(ok.ok && ok.entries == 3, "{:?}", ok.problems);
        // a naplósor módosítása és törlése tiltott
        assert!(c.execute("UPDATE evidence_log SET payload = '{}' WHERE seq = 2", []).is_err());
        assert!(c.execute("DELETE FROM evidence_log WHERE seq = 2", []).is_err());
        // a triggerek megkerülése (pl. kézzel szerkesztett adatbázis) a lánc ellenőrzésekor kiderül
        c.execute("DROP TRIGGER trg_evidence_log_no_update", []).unwrap();
        c.execute("DROP TRIGGER trg_evidence_log_no_delete", []).unwrap();
        c.execute("UPDATE evidence_log SET payload = '{\"query\":\"hamis\"}' WHERE seq = 2", []).unwrap();
        let bad = verify(&c, 1).unwrap();
        assert!(!bad.ok && bad.problems.iter().any(|p| p.contains("2. bejegyzés tartalma")), "{:?}", bad.problems);
        c.execute("DELETE FROM evidence_log WHERE seq = 2", []).unwrap();
        let gap = verify(&c, 1).unwrap();
        assert!(gap.problems.iter().any(|p| p.contains("hiányzik")), "{:?}", gap.problems);
    }

    #[test]
    fn forged_signature_is_rejected() {
        let c = conn();
        append(&c, &key(), 1, "search_run", None, json!({"q": "a"})).unwrap();
        c.execute("DROP TRIGGER trg_evidence_log_no_update", []).unwrap();
        // hamis aláíró: ugyanaz az entry_hash, de más kulccsal aláírva
        let other = SigningKey::from_bytes(&[9u8; 32]);
        let entry: String = c.query_row("SELECT entry_hash FROM evidence_log", [], |r| r.get(0)).unwrap();
        c.execute("UPDATE evidence_log SET signature = ?1", params![hex::encode(other.sign(entry.as_bytes()).to_bytes())]).unwrap();
        let report = verify(&c, 1).unwrap();
        assert!(report.problems.iter().any(|p| p.contains("aláírása érvénytelen")), "{:?}", report.problems);
    }

    #[test]
    fn source_file_changes_are_detected() {
        let c = conn();
        let dir = std::env::temp_dir().join(format!("irbr_ev_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("src.txt");
        std::fs::write(&file, "eredeti").unwrap();
        let hash = sha256_hex(b"eredeti");
        c.execute("INSERT INTO sources (id, case_id, hash, file_path) VALUES (5, 1, ?1, ?2)", params![hash, file.to_string_lossy()]).unwrap();
        append(&c, &key(), 1, "source_archived", Some(5), json!({"content_sha256": hash})).unwrap();
        assert!(verify(&c, 1).unwrap().ok);
        std::fs::write(&file, "átírt").unwrap();
        let report = verify(&c, 1).unwrap();
        assert!(report.problems.iter().any(|p| p.contains("fájlja megváltozott")), "{:?}", report.problems);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn fake_response(digest: &[u8; 32], nonce: &[u8; 8], status: u8) -> Vec<u8> {
        let mut n = *nonce;
        n[0] = (n[0] & 0x7F) | 0x01;
        let alg = der(0x30, &[OID_SHA256, &[0x05, 0x00]].concat());
        let imprint = der(0x30, &[alg, der(0x04, digest)].concat());
        let tst = der(0x30, &[der(0x02, &[1]), der(0x06, &[0x2A, 0x03]), imprint, der(0x02, &[0x2A]), der(0x18, b"20261208201500Z"), der(0x02, &n)].concat());
        let econtent = der(0xA0, &der(0x04, &tst));
        let signed = der(0x30, &[der(0x02, &[3]), OID_TSTINFO.to_vec(), econtent].concat());
        let token = der(0x30, &[vec![0x06, 0x01, 0x2A], der(0xA0, &signed)].concat());
        der(0x30, &[der(0x30, &der(0x02, &[status])), token].concat())
    }

    #[test]
    fn timestamp_request_and_response_are_checked() {
        let digest = [3u8; 32];
        let nonce = [0xF1, 2, 3, 4, 5, 6, 7, 8];
        let req = build_request(&digest, &nonce);
        assert_eq!(req[0], 0x30);
        assert!(req.windows(32).any(|w| w == digest));
        let ok = parse_response(&fake_response(&digest, &nonce, 0), &digest, &nonce).unwrap();
        assert_eq!(ok.gen_time, "20261208201500Z");
        assert!(parse_response(&fake_response(&[4u8; 32], &nonce, 0), &digest, &nonce).unwrap_err().contains("lenyomat"));
        assert!(parse_response(&fake_response(&digest, &[9, 9, 9, 9, 9, 9, 9, 9], 0), &digest, &nonce).unwrap_err().contains("nonce"));
        assert!(parse_response(&fake_response(&digest, &nonce, 2), &digest, &nonce).unwrap_err().contains("elutasította"));
        assert!(parse_response(b"\x30\x03abc", &digest, &nonce).is_err());
        assert!(timestamp_head(&conn(), 1, "https://x").unwrap_err().contains("http://"));
    }

    #[test]
    fn timestamp_must_match_chain_head() {
        let c = conn();
        append(&c, &key(), 1, "search_run", None, json!({})).unwrap();
        let head: String = c.query_row("SELECT entry_hash FROM evidence_log", [], |r| r.get(0)).unwrap();
        c.execute("INSERT INTO evidence_timestamps (case_id, head_seq, head_hash, tsa_url, gen_time, requested_at, token) VALUES (1,1,?1,'http://t','x','y',x'00')", params![head]).unwrap();
        append(&c, &key(), 1, "search_run", None, json!({})).unwrap();
        let report = verify(&c, 1).unwrap();
        assert!(report.ok && report.untimestamped == 1, "{:?}", report.problems);
        c.execute("DROP TRIGGER trg_evidence_ts_no_update", []).unwrap();
        c.execute("UPDATE evidence_timestamps SET head_hash = 'aa'", []).unwrap();
        assert!(!verify(&c, 1).unwrap().ok);
    }
}
