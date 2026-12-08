//! Képkivágás: a böngészőfül teljes látható nézetének képe és a belőle kijelölt kivágás.
//! A teljes nézet az eredeti (változatlan) bizonyíték; a kivágás ebből származik, a koordinátákat
//! a bizonyíték-napló rögzíti, így a kivágás utólag újra előállítható és ellenőrizhető.

use base64::Engine;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::io::Cursor;

/// Az oldalba injektált kijelölő szkript visszaküldött adata (CSS pixelben, a nézethez képest).
#[derive(Debug, Clone, Deserialize)]
pub struct CropPayload {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub vw: f64,
    pub vh: f64,
    #[serde(default)]
    pub dpr: f64,
    #[serde(default)]
    pub scroll_x: f64,
    #[serde(default)]
    pub scroll_y: f64,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub user_agent: String,
}

pub struct Cropped {
    pub png: Vec<u8>,
    pub image_w: u32,
    pub image_h: u32,
    /// A kivágás a teljes nézet képén, pixelben: x, y, szélesség, magasság.
    pub px: (u32, u32, u32, u32),
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

/// A DevTools `Page.captureScreenshot` válaszából (JSON, `data` mező base64) a PNG bájtjai.
pub fn decode_cdp_png(json: &str) -> Result<Vec<u8>, String> {
    let value: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("A képernyőkép-válasz nem értelmezhető: {e}"))?;
    let data = value.get("data").and_then(|d| d.as_str()).ok_or("A böngésző nem adott vissza képet.")?;
    base64::engine::general_purpose::STANDARD
        .decode(data)
        .map_err(|e| format!("A képadat hibás: {e}"))
}

pub fn crop_png(full: &[u8], rect: &CropPayload) -> Result<Cropped, String> {
    if rect.vw < 1.0 || rect.vh < 1.0 {
        return Err("A nézet mérete ismeretlen.".into());
    }
    let image = image::load_from_memory_with_format(full, image::ImageFormat::Png).map_err(|e| format!("A képernyőkép nem olvasható: {e}"))?;
    let (iw, ih) = (image.width(), image.height());
    // a kijelölést a nézeten belülre szorítjuk
    let x0 = rect.x.max(0.0).min(rect.vw);
    let y0 = rect.y.max(0.0).min(rect.vh);
    let x1 = (rect.x + rect.w).max(0.0).min(rect.vw);
    let y1 = (rect.y + rect.h).max(0.0).min(rect.vh);
    if x1 - x0 < 5.0 || y1 - y0 < 5.0 {
        return Err("A kijelölt terület túl kicsi (legalább 5×5 képpont kell).".into());
    }
    let sx = iw as f64 / rect.vw;
    let sy = ih as f64 / rect.vh;
    let px = (x0 * sx).round() as u32;
    let py = (y0 * sy).round() as u32;
    let pw = (((x1 - x0) * sx).round() as u32).max(1).min(iw.saturating_sub(px));
    let ph = (((y1 - y0) * sy).round() as u32).max(1).min(ih.saturating_sub(py));
    if pw == 0 || ph == 0 {
        return Err("A kijelölt terület a képen kívül esik.".into());
    }
    let cropped = image.crop_imm(px, py, pw, ph);
    let mut png = Vec::new();
    cropped
        .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|e| format!("A kivágás nem menthető: {e}"))?;
    Ok(Cropped { png, image_w: iw, image_h: ih, px: (px, py, pw, ph) })
}

/// A forrás szövegfájlja melletti két képfájl útja (teljes nézet, kivágás).
pub fn sibling_paths(source_file: &str) -> (String, String) {
    let stem = source_file.strip_suffix(".txt").unwrap_or(source_file);
    (format!("{stem}_nezet.png"), format!("{stem}_kivagas.png"))
}

pub fn write_new(path: &str, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(path).map_err(|e| e.to_string())?;
    file.write_all(bytes).map_err(|e| {
        let _ = std::fs::remove_file(path);
        e.to_string()
    })
}

/// A kijelölő szkript: sötétített réteg, húzással kijelölt téglalap, Esc a mégse.
/// A réteg a küldés előtt eltűnik, hogy ne kerüljön a képre.
pub const CROP_SCRIPT: &str = r#"(function () {
  if (window.__irbrCrop) return;
  window.__irbrCrop = true;
  var overlay = document.createElement("div");
  overlay.style.cssText = "position:fixed;inset:0;z-index:2147483647;cursor:crosshair;background:rgba(15,23,42,.28);user-select:none;";
  var box = document.createElement("div");
  box.style.cssText = "position:fixed;display:none;border:2px solid #38bdf8;background:rgba(56,189,248,.14);pointer-events:none;box-sizing:border-box;";
  var tip = document.createElement("div");
  tip.textContent = "Húzd végig a rögzítendő területet · Esc: mégse";
  tip.style.cssText = "position:fixed;top:12px;left:50%;transform:translateX(-50%);background:#0f172a;color:#fff;font:600 13px system-ui,sans-serif;padding:8px 14px;border-radius:999px;pointer-events:none;";
  overlay.appendChild(box);
  overlay.appendChild(tip);
  document.documentElement.appendChild(overlay);
  var sx = 0, sy = 0, dragging = false, rect = null;
  function send(data) {
    location.href = "https://irbr-scrape.invalid/#" + encodeURIComponent(JSON.stringify(data));
  }
  function done(data) {
    document.removeEventListener("keydown", onKey, true);
    overlay.remove();
    window.__irbrCrop = false;
    // két képkocka várakozás: a réteg a képernyőkép előtt biztosan eltűnik
    requestAnimationFrame(function () { requestAnimationFrame(function () { send(data); }); });
  }
  function onKey(e) {
    if (e.key === "Escape") { e.preventDefault(); done({ irbr_kind: "crop", cancelled: true }); }
  }
  document.addEventListener("keydown", onKey, true);
  overlay.addEventListener("mousedown", function (e) {
    e.preventDefault();
    dragging = true; sx = e.clientX; sy = e.clientY;
    box.style.display = "block";
  });
  overlay.addEventListener("mousemove", function (e) {
    if (!dragging) return;
    var x = Math.min(sx, e.clientX), y = Math.min(sy, e.clientY);
    rect = { x: x, y: y, w: Math.abs(e.clientX - sx), h: Math.abs(e.clientY - sy) };
    box.style.left = x + "px"; box.style.top = y + "px";
    box.style.width = rect.w + "px"; box.style.height = rect.h + "px";
  });
  overlay.addEventListener("mouseup", function (e) {
    e.preventDefault();
    if (!dragging) return;
    dragging = false;
    if (!rect || rect.w < 5 || rect.h < 5) { done({ irbr_kind: "crop", cancelled: true }); return; }
    done({
      irbr_kind: "crop",
      x: Math.round(rect.x), y: Math.round(rect.y), w: Math.round(rect.w), h: Math.round(rect.h),
      vw: window.innerWidth, vh: window.innerHeight, dpr: window.devicePixelRatio || 1,
      scroll_x: Math.round(window.pageXOffset || 0), scroll_y: Math.round(window.pageYOffset || 0),
      url: location.href, title: document.title || "", user_agent: navigator.userAgent
    });
  });
})();"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_png(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbaImage::from_fn(w, h, |x, y| image::Rgba([(x % 256) as u8, (y % 256) as u8, 7, 255]));
        let mut out = Vec::new();
        image::DynamicImage::ImageRgba8(img).write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    }

    fn rect(x: f64, y: f64, w: f64, h: f64, vw: f64, vh: f64) -> CropPayload {
        CropPayload { x, y, w, h, vw, vh, dpr: 2.0, scroll_x: 0.0, scroll_y: 40.0, url: "https://a.hu".into(), title: "T".into(), user_agent: "UA".into() }
    }

    #[test]
    fn crop_scales_css_pixels_to_image_pixels() {
        // 400×200 CSS px nézet, 2× pixelsűrűség → 800×400 képpont
        let full = sample_png(800, 400);
        let cropped = crop_png(&full, &rect(10.0, 20.0, 100.0, 50.0, 400.0, 200.0)).unwrap();
        assert_eq!(cropped.px, (20, 40, 200, 100));
        let out = image::load_from_memory(&cropped.png).unwrap().to_rgba8();
        assert_eq!((out.width(), out.height()), (200, 100));
        // a kivágás bal felső képpontja az eredeti (20, 40) képpont
        assert_eq!(out.get_pixel(0, 0).0, [20, 40, 7, 255]);
        assert_eq!(out.get_pixel(5, 3).0, [25, 43, 7, 255]);
    }

    #[test]
    fn crop_is_clamped_and_tiny_or_outside_areas_are_rejected() {
        let full = sample_png(400, 200);
        let clamped = crop_png(&full, &rect(350.0, 150.0, 200.0, 200.0, 400.0, 200.0)).unwrap();
        assert_eq!(clamped.px, (350, 150, 50, 50));
        assert!(crop_png(&full, &rect(10.0, 10.0, 3.0, 40.0, 400.0, 200.0)).is_err());
        assert!(crop_png(&full, &rect(500.0, 10.0, 40.0, 40.0, 400.0, 200.0)).is_err());
        assert!(crop_png(b"nem png", &rect(0.0, 0.0, 50.0, 50.0, 400.0, 200.0)).is_err());
    }

    #[test]
    fn cdp_response_is_decoded() {
        let png = sample_png(4, 4);
        let json = format!("{{\"data\":\"{}\"}}", base64::engine::general_purpose::STANDARD.encode(&png));
        assert_eq!(decode_cdp_png(&json).unwrap(), png);
        assert!(decode_cdp_png("{}").is_err());
        assert!(decode_cdp_png("{\"data\":\"***\"}").is_err());
    }

    #[test]
    fn sibling_paths_follow_the_source_file() {
        let (a, b) = sibling_paths("/x/archive/src_3_100.txt");
        assert_eq!((a.as_str(), b.as_str()), ("/x/archive/src_3_100_nezet.png", "/x/archive/src_3_100_kivagas.png"));
    }
}
