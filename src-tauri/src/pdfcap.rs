//! PDF-mentés: az aktuális oldal PDF-je a megjelenített (képernyő) nézetből, minden oldalon
//! fejléccel (URL, cím) és lábléccel (egyedi rögzítési token, UTC idő, oldalszám). A token és a PDF
//! SHA-256 hash-ének összekötését a bizonyíték-napló aláírt bejegyzése adja.

use base64::Engine;
use chrono::{DateTime, Utc};
use serde::Deserialize;

/// Egyedi rögzítési azonosító: ügy, UTC idő, véletlen rész. Nem titok és nem aláírás: a PDF-ben
/// látható, a naplóban a PDF hash-éhez kötődik.
pub fn make_token(case_id: i64, at: DateTime<Utc>, random: u32) -> String {
    format!("IRBR-{case_id}-{}-{random:08X}", at.format("%Y%m%dT%H%M%SZ"))
}

fn html_escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// `Page.printToPDF` paraméterei (JSON szöveg). A fejléc a Chrome saját `url`/`title` mezőit
/// használja, így az az oldal tényleges címét mutatja.
pub fn print_params(token: &str, captured_utc: &str) -> String {
    let style = "font-size:7px;font-family:Arial,sans-serif;color:#334155;width:100%;padding:0 12mm;box-sizing:border-box;display:flex;gap:8px;justify-content:space-between;";
    let header = format!(
        "<div style=\"{style}\"><span class=\"url\" style=\"max-width:70%;overflow:hidden;white-space:nowrap;text-overflow:ellipsis\"></span><span class=\"title\" style=\"max-width:30%;overflow:hidden;white-space:nowrap;text-overflow:ellipsis\"></span></div>"
    );
    let footer = format!(
        "<div style=\"{style}\"><span>IRBR rögzítés · {} · {}</span><span><span class=\"pageNumber\"></span>/<span class=\"totalPages\"></span></span></div>",
        html_escape(token),
        html_escape(captured_utc)
    );
    serde_json::json!({
        "printBackground": true,
        "displayHeaderFooter": true,
        "preferCSSPageSize": false,
        "paperWidth": 8.27,
        "paperHeight": 11.69,
        "marginTop": 0.55,
        "marginBottom": 0.55,
        "marginLeft": 0.4,
        "marginRight": 0.4,
        "headerTemplate": header,
        "footerTemplate": footer,
    })
    .to_string()
}

#[derive(Debug, Deserialize, Default)]
pub struct PageMeta {
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub user_agent: String,
    #[serde(default)]
    pub last_modified: String,
}

/// A `Runtime.evaluate` (returnByValue) válaszából az oldal adatai.
pub fn parse_meta(json: &str) -> Result<PageMeta, String> {
    let value: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let text = value
        .pointer("/result/value")
        .and_then(|v| v.as_str())
        .ok_or("Az oldal adatai nem olvashatók ki.")?;
    serde_json::from_str(text).map_err(|e| format!("Az oldal adatai hibásak: {e}"))
}

pub const META_EXPRESSION: &str = "JSON.stringify({url: location.href, title: document.title || '', user_agent: navigator.userAgent, last_modified: document.lastModified || ''})";

/// A `Page.printToPDF` válaszából (JSON, `data` mező base64) a PDF bájtjai.
pub fn decode_pdf(json: &str) -> Result<Vec<u8>, String> {
    let value: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let data = value.get("data").and_then(|d| d.as_str()).ok_or("A böngésző nem adott vissza PDF-et.")?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(data).map_err(|e| format!("A PDF-adat hibás: {e}"))?;
    if !bytes.starts_with(b"%PDF") {
        return Err("A kapott adat nem PDF.".into());
    }
    Ok(bytes)
}

/// A forrás szövegfájlja melletti PDF útja.
pub fn pdf_path(source_file: &str) -> String {
    format!("{}.pdf", source_file.strip_suffix(".txt").unwrap_or(source_file))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn token_is_unique_per_time_and_random_part() {
        let t = Utc.with_ymd_and_hms(2026, 12, 8, 21, 30, 5).unwrap();
        assert_eq!(make_token(4, t, 0xAB12), "IRBR-4-20261208T213005Z-0000AB12");
        assert_ne!(make_token(4, t, 1), make_token(4, t, 2));
    }

    #[test]
    fn print_params_carry_token_and_escape_html() {
        let params = print_params("IRBR-1-x<b>", "2026-12-08T21:30:05Z");
        let v: serde_json::Value = serde_json::from_str(&params).unwrap();
        assert_eq!(v["displayHeaderFooter"], true);
        assert_eq!(v["printBackground"], true);
        let footer = v["footerTemplate"].as_str().unwrap();
        assert!(footer.contains("IRBR-1-x&lt;b&gt;") && footer.contains("2026-12-08T21:30:05Z") && footer.contains("totalPages"));
        assert!(v["headerTemplate"].as_str().unwrap().contains("class=\"url\""));
    }

    #[test]
    fn meta_and_pdf_responses_are_decoded() {
        let inner = serde_json::json!({"url": "https://a.hu", "title": "Cím", "user_agent": "UA", "last_modified": "12/08/2026"}).to_string();
        let eval = serde_json::json!({"result": {"type": "string", "value": inner}}).to_string();
        let meta = parse_meta(&eval).unwrap();
        assert_eq!((meta.url.as_str(), meta.title.as_str()), ("https://a.hu", "Cím"));
        assert!(parse_meta("{}").is_err());
        let ok = format!("{{\"data\":\"{}\"}}", base64::engine::general_purpose::STANDARD.encode(b"%PDF-1.7 teszt"));
        assert!(decode_pdf(&ok).unwrap().starts_with(b"%PDF"));
        let not_pdf = format!("{{\"data\":\"{}\"}}", base64::engine::general_purpose::STANDARD.encode(b"hello"));
        assert!(decode_pdf(&not_pdf).is_err());
        assert!(decode_pdf("{}").is_err());
    }

    #[test]
    fn pdf_path_follows_the_source_file() {
        assert_eq!(pdf_path("/x/archive/src_3_100.txt"), "/x/archive/src_3_100.pdf");
    }
}
