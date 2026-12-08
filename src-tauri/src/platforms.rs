//! Platformok és platformra igazított lekérdezések. Egy kérés minden bekapcsolt
//! platformon lefut, de mindenhol a platform saját szintaxisára alakítva: pl. a Google
//! operátorait kapja, az X dátumhatárokat (`since:`/`until:`), a Scholar évszűrő
//! paramétereket, a Facebook és a Reddit operátormentes keresőszöveget.

#[derive(Debug, Default, Clone, PartialEq)]
pub struct ParsedQuery {
    pub must: Vec<String>,
    pub phrases: Vec<String>,
    /// Minden csoportból legalább egy szónak szerepelnie kell ("(a OR b)").
    pub any: Vec<Vec<String>>,
    pub exclude: Vec<String>,
    pub site: Vec<String>,
    pub year_from: Option<i32>,
    pub year_to: Option<i32>,
}

fn is_year(token: &str) -> Option<i32> {
    if token.len() == 4 && token.chars().all(|c| c.is_ascii_digit()) {
        let year: i32 = token.parse().ok()?;
        if (1900..=2100).contains(&year) {
            return Some(year);
        }
    }
    None
}

/// Idézőjeleket és zárójeleket tiszteletben tartó darabolás: a zárójeles csoport egy token.
fn tokenize(query: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_quote = false;
    let mut depth = 0;
    for c in query.chars() {
        match c {
            '"' => {
                in_quote = !in_quote;
                current.push(c);
            }
            '(' if !in_quote => {
                depth += 1;
                current.push(c);
            }
            ')' if !in_quote => {
                depth = (depth - 1).max(0);
                current.push(c);
            }
            c if c.is_whitespace() && !in_quote && depth == 0 => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            c => current.push(c),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn unquote(token: &str) -> String {
    token.trim_matches('"').trim().to_string()
}

fn update_years(parsed: &mut ParsedQuery, from: Option<i32>, to: Option<i32>) {
    if let Some(f) = from {
        parsed.year_from = Some(parsed.year_from.map_or(f, |old| old.min(f)));
    }
    if let Some(t) = to {
        parsed.year_to = Some(parsed.year_to.map_or(t, |old| old.max(t)));
    }
}

pub fn parse_query(query: &str) -> ParsedQuery {
    let mut parsed = ParsedQuery::default();
    for token in tokenize(query) {
        let lower = token.to_ascii_lowercase();

        if let Some(rest) = lower.strip_prefix("site:") {
            let domain = rest.trim_matches(|c| c == '(' || c == ')').to_string();
            if !domain.is_empty() {
                parsed.site.push(domain);
            }
            continue;
        }
        if let Some(year) = lower.strip_prefix("after:").and_then(is_year) {
            update_years(&mut parsed, Some(year), None);
            continue;
        }
        if let Some(year) = lower.strip_prefix("before:").and_then(is_year) {
            update_years(&mut parsed, None, Some(year));
            continue;
        }
        if let Some((a, b)) = token.split_once("..") {
            if let (Some(from), Some(to)) = (is_year(a), is_year(b)) {
                update_years(&mut parsed, Some(from), Some(to));
                continue;
            }
        }
        if token.starts_with('(') {
            let inner = token.trim_start_matches('(').trim_end_matches(')');
            let words: Vec<String> = tokenize(inner)
                .into_iter()
                .filter(|w| !w.eq_ignore_ascii_case("or"))
                .map(|w| unquote(&w))
                .filter(|w| !w.is_empty())
                .collect();
            if !words.is_empty() && words.iter().all(|w| is_year(w).is_some()) {
                let years: Vec<i32> = words.iter().filter_map(|w| is_year(w)).collect();
                update_years(&mut parsed, years.iter().min().copied(), years.iter().max().copied());
            } else if !words.is_empty() {
                parsed.any.push(words);
            }
            continue;
        }
        if token.eq_ignore_ascii_case("or") || token.eq_ignore_ascii_case("and") {
            continue;
        }
        if let Some(rest) = token.strip_prefix('-') {
            let word = unquote(rest);
            if !word.is_empty() {
                parsed.exclude.push(word);
            }
            continue;
        }
        if token.starts_with('"') {
            let phrase = unquote(&token);
            if !phrase.is_empty() {
                parsed.phrases.push(phrase);
            }
            continue;
        }
        if is_year(&token).is_some() && (parsed.year_from.is_some() || parsed.year_to.is_some()) {
            continue;
        }
        parsed.must.push(token);
    }
    parsed
}

impl ParsedQuery {
    /// Operátormentes keresőszöveg: kötelező szavak, idézett kifejezések, a csoportok szavai.
    pub fn plain(&self) -> String {
        let mut parts: Vec<String> = self.must.clone();
        parts.extend(self.phrases.iter().map(|p| format!("\"{p}\"")));
        for group in &self.any {
            parts.push(group.join(" "));
        }
        parts.join(" ").trim().to_string()
    }

    /// Google-szerű operátoros szöveg (site és évhatár nélkül).
    pub fn with_operators(&self) -> String {
        let mut parts: Vec<String> = self.must.clone();
        parts.extend(self.phrases.iter().map(|p| format!("\"{p}\"")));
        for group in &self.any {
            parts.push(format!("({})", group.join(" OR ")));
        }
        parts.extend(self.exclude.iter().map(|e| format!("-{e}")));
        parts.join(" ").trim().to_string()
    }

}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    /// Kereső vagy közösségi keresőoldal: a lekérdezés a saját keresőjében nyílik meg.
    Engine,
    /// Platform, amelynek a keresése domainre szűkített Google-keresésen át nyílik.
    Site,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Native {
    None,
    Google,
    Bing,
    Ddg,
    Scholar,
    GoogleNews,
    Facebook,
    Reddit,
    YouTube,
    PubMed,
    EuropePmc,
    SemanticScholar,
    Base,
    Core,
    Arxiv,
}

pub struct Platform {
    pub id: &'static str,
    pub label: &'static str,
    pub kind: Kind,
    pub domains: &'static [&'static str],
    pub native: Native,
    /// Melyik böngészőfülhöz tartozik: "general" (Böngésző) vagy "science" (Tudományos kutatás).
    pub group: &'static str,
    /// Útvonal a domain alatt (pl. "/hu/jogegysegi-hatarozatok-hatalyos"): a `site:` szűrő ezt is tartalmazza.
    pub path: &'static str,
    /// A platform saját, kézzel kereshető oldala; keresőkártyaként is megjelenik.
    pub landing: &'static str,
}

pub const PLATFORMS: &[Platform] = &[
    Platform { id: "google", label: "Google", kind: Kind::Engine, domains: &[], native: Native::Google, group: "general", path: "", landing: "" },
    Platform { id: "google_hirek", label: "Google Hírek", kind: Kind::Engine, domains: &[], native: Native::GoogleNews, group: "general", path: "", landing: "" },
    Platform { id: "bing", label: "Bing", kind: Kind::Engine, domains: &[], native: Native::Bing, group: "general", path: "", landing: "" },
    Platform { id: "duckduckgo", label: "DuckDuckGo", kind: Kind::Engine, domains: &[], native: Native::Ddg, group: "general", path: "", landing: "" },
    Platform { id: "pubmed", label: "PubMed", kind: Kind::Engine, domains: &[], native: Native::PubMed, group: "science", path: "", landing: "" },
    Platform { id: "europepmc", label: "Europe PMC", kind: Kind::Engine, domains: &[], native: Native::EuropePmc, group: "science", path: "", landing: "" },
    Platform { id: "semantic_scholar", label: "Semantic Scholar", kind: Kind::Engine, domains: &[], native: Native::SemanticScholar, group: "science", path: "", landing: "" },
    Platform { id: "base", label: "BASE (Bielefeld)", kind: Kind::Engine, domains: &[], native: Native::Base, group: "science", path: "", landing: "" },
    Platform { id: "core", label: "CORE (nyílt hozzáférés)", kind: Kind::Engine, domains: &[], native: Native::Core, group: "science", path: "", landing: "" },
    Platform { id: "arxiv", label: "arXiv", kind: Kind::Engine, domains: &[], native: Native::Arxiv, group: "science", path: "", landing: "" },
    Platform { id: "mtmt", label: "MTMT (magyar tudományos művek)", kind: Kind::Site, domains: &["mtmt.hu"], native: Native::None, group: "science", path: "", landing: "" },
    Platform { id: "real_j", label: "REAL-J (MTA folyóiratok)", kind: Kind::Site, domains: &["real-j.mtak.hu"], native: Native::None, group: "science", path: "", landing: "" },
    Platform { id: "scholar", label: "Google Scholar", kind: Kind::Engine, domains: &[], native: Native::Scholar, group: "science", path: "", landing: "" },
    Platform { id: "youtube", label: "YouTube", kind: Kind::Engine, domains: &[], native: Native::YouTube, group: "general", path: "", landing: "" },
    Platform { id: "facebook", label: "Facebook", kind: Kind::Site, domains: &["facebook.com"], native: Native::Facebook, group: "general", path: "", landing: "" },
    Platform { id: "reddit", label: "Reddit", kind: Kind::Site, domains: &["reddit.com"], native: Native::Reddit, group: "general", path: "", landing: "" },
    Platform { id: "magyar_kozlony", label: "Magyar Közlöny", kind: Kind::Site, domains: &["magyarkozlony.hu"], native: Native::None, group: "general", path: "", landing: "" },
    Platform { id: "jogszabaly", label: "Nemzeti Jogszabálytár", kind: Kind::Site, domains: &["njt.hu"], native: Native::None, group: "general", path: "", landing: "" },
    Platform { id: "ksh", label: "KSH", kind: Kind::Site, domains: &["ksh.hu"], native: Native::None, group: "general", path: "", landing: "" },
    Platform { id: "birosag", label: "Bíróságok (birosag.hu)", kind: Kind::Site, domains: &["birosag.hu"], native: Native::None, group: "general", path: "", landing: "" },
    Platform { id: "eakta", label: "Anonimizált bírósági határozatok", kind: Kind::Site, domains: &["eakta.birosag.hu"], native: Native::None, group: "general", path: "/anonimizalt-hatarozatok", landing: "https://eakta.birosag.hu/anonimizalt-hatarozatok" },
    Platform { id: "kuria_jogegyseg", label: "Kúria jogegységi határozatok", kind: Kind::Site, domains: &["kuria-birosag.hu"], native: Native::None, group: "general", path: "/hu/jogegysegi-hatarozatok-hatalyos", landing: "https://kuria-birosag.hu/hu/jogegysegi-hatarozatok-hatalyos" },
    Platform { id: "kozbeszerzes", label: "Közbeszerzési Értesítő", kind: Kind::Site, domains: &["kozbeszerzes.hu"], native: Native::None, group: "general", path: "", landing: "" },
];

pub fn enabled(enabled_ids: &[String], id: &str) -> bool {
    enabled_ids.is_empty() || enabled_ids.iter().any(|e| e == id)
}

fn enc(value: &str) -> String {
    crate::url_encode(value)
}

/// A platform saját keresőjének URL-je, a platformra igazított lekérdezéssel.
pub fn native_url(native: Native, original: &str, parsed: &ParsedQuery) -> Option<String> {
    let ops = parsed.with_operators();
    let plain = parsed.plain();
    Some(match native {
        Native::None => return None,
        Native::Google => format!("https://www.google.com/search?q={}", enc(original)),
        Native::Bing => format!("https://www.bing.com/search?q={}", enc(&with_site(&ops, parsed))),
        Native::Ddg => format!("https://duckduckgo.com/?q={}", enc(&with_site(&ops, parsed))),
        Native::GoogleNews => format!(
            "https://www.google.com/search?q={}&tbm=nws&hl=hu&gl=hu",
            enc(original)
        ),
        Native::Scholar => {
            let mut url = format!("https://scholar.google.com/scholar?hl=hu&q={}", enc(&ops));
            if let Some(from) = parsed.year_from {
                url.push_str(&format!("&as_ylo={from}"));
            }
            if let Some(to) = parsed.year_to {
                url.push_str(&format!("&as_yhi={to}"));
            }
            url
        }
        Native::PubMed => {
            let mut url = format!("https://pubmed.ncbi.nlm.nih.gov/?term={}", enc(&plain));
            if let (Some(from), Some(to)) = (parsed.year_from, parsed.year_to) {
                url.push_str(&format!("&filter=dates.{from}/01/01-{to}/12/31"));
            } else if let Some(from) = parsed.year_from {
                url.push_str(&format!("&filter=dates.{from}/01/01-3000/12/31"));
            }
            url
        }
        Native::EuropePmc => format!("https://europepmc.org/search?query={}", enc(&plain)),
        Native::SemanticScholar => {
            let mut url = format!("https://www.semanticscholar.org/search?q={}", enc(&plain));
            match (parsed.year_from, parsed.year_to) {
                (Some(a), Some(b)) => url.push_str(&format!("&year%5B0%5D={a}&year%5B1%5D={b}")),
                (Some(a), None) => url.push_str(&format!("&year%5B0%5D={a}&year%5B1%5D=2100")),
                _ => {}
            }
            url
        }
        Native::Base => format!("https://www.base-search.net/Search/Results?lookfor={}&type=all", enc(&plain)),
        Native::Core => format!("https://core.ac.uk/search?q={}", enc(&plain)),
        Native::Arxiv => format!("https://arxiv.org/search/?query={}&searchtype=all", enc(&plain)),
        Native::Facebook => format!("https://www.facebook.com/search/posts/?q={}", enc(&plain)),
        Native::Reddit => format!("https://www.reddit.com/search/?q={}", enc(&plain)),
        Native::YouTube => format!("https://www.youtube.com/results?search_query={}", enc(&plain)),
    })
}

fn with_site(ops: &str, parsed: &ParsedQuery) -> String {
    match parsed.site.as_slice() {
        [] => ops.to_string(),
        sites => format!("{ops} {}", sites.iter().map(|s| format!("site:{s}")).collect::<Vec<_>>().join(" OR ")),
    }
}

/// Domainre szűkített Google-keresés URL-je (site:), operátorokkal és évhatárral.
fn site_tokens(platform: &Platform) -> Vec<String> {
    platform
        .domains
        .iter()
        .map(|d| format!("site:{d}{}", platform.path))
        .collect()
}

/// Az évhatár Google-szintaxissal (" 2020..2022", " after:2020", " before:2022", " 2021").
pub fn google_years(parsed: &ParsedQuery) -> String {
    match (parsed.year_from, parsed.year_to) {
        (Some(f), Some(t)) if f == t => format!(" {f}"),
        (Some(f), Some(t)) => format!(" {f}..{t}"),
        (Some(f), None) => format!(" after:{f}"),
        (None, Some(t)) => format!(" before:{t}"),
        (None, None) => String::new(),
    }
}

pub fn google_site_url(platform: &Platform, parsed: &ParsedQuery) -> String {
    let sites = site_tokens(platform)
        .into_iter()
        .collect::<Vec<_>>()
        .join(" OR ");
    let mut query = format!("{} ({sites})", parsed.with_operators());
    query.push_str(&google_years(parsed));
    format!("https://www.google.com/search?q={}", enc(query.trim()))
}

/// Böngészőfülben nyitandó cím egy platformhoz. A bejelentkezést kérő platformok (Facebook)
/// domainre szűkített Google-keresésen át nyílnak, így a találatok bejelentkezés nélkül is látszanak.
pub fn tab_url(platform: &Platform, original: &str, parsed: &ParsedQuery) -> Option<String> {
    match platform.id {
        "facebook" => {
            let sites = platform.domains.iter().map(|d| format!("site:{d}")).collect::<Vec<_>>().join(" OR ");
            let query = format!("{} ({sites}){}", parsed.with_operators(), google_years(parsed));
            Some(format!("https://www.google.com/search?q={}&hl=hu&gl=hu", enc(query.trim())))
        }
        _ => match platform.kind {
            Kind::Engine => native_url(platform.native, original, parsed),
            Kind::Site => native_url(platform.native, original, parsed)
                .or_else(|| Some(google_site_url(platform, parsed))),
        },
    }
}

/// Minden bekapcsolt platform böngészőfüle (és a saját keresőoldalak) a megadott sorrendben.
pub fn tab_links(original: &str, enabled_ids: &[String], group: &str) -> Vec<PlatformLink> {
    let parsed = parse_query(original);
    let mut out = Vec::new();
    for platform in PLATFORMS {
        if platform.group != group || !enabled(enabled_ids, platform.id) {
            continue;
        }
        if let Some(url) = tab_url(platform, original, &parsed) {
            out.push(PlatformLink {
                id: platform.id.to_string(),
                label: platform.label.to_string(),
                url,
                query: parsed.with_operators(),
            });
        }
        if !platform.landing.is_empty() {
            out.push(PlatformLink {
                id: format!("{}_oldal", platform.id),
                label: format!("{} – saját keresőoldal", platform.label),
                url: platform.landing.to_string(),
                query: parsed.plain(),
            });
        }
    }
    out
}

#[derive(serde::Serialize, Clone, Debug)]
pub struct PlatformLink {
    pub id: String,
    pub label: String,
    pub url: String,
    pub query: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_operators_phrases_groups_and_years() {
        let p = parse_query("óradíj \"szakértői díj\" (házi OR otthoni) -hirdetés site:ksh.hu 2020..2024 háztartás");
        assert_eq!(p.must, vec!["óradíj", "háztartás"]);
        assert_eq!(p.phrases, vec!["szakértői díj"]);
        assert_eq!(p.any, vec![vec!["házi".to_string(), "otthoni".to_string()]]);
        assert_eq!(p.exclude, vec!["hirdetés"]);
        assert_eq!(p.site, vec!["ksh.hu"]);
        assert_eq!((p.year_from, p.year_to), (Some(2020), Some(2024)));
    }

    #[test]
    fn year_or_list_and_after_before() {
        let p = parse_query("bér (2020 OR 2021 OR 2022)");
        assert_eq!((p.year_from, p.year_to), (Some(2020), Some(2022)));
        assert!(p.any.is_empty());
        let p = parse_query("bér after:2019 before:2023");
        assert_eq!((p.year_from, p.year_to), (Some(2019), Some(2023)));
        assert_eq!(p.must, vec!["bér"]);
    }

    #[test]
    fn native_urls_are_adapted_per_platform() {
        let original = "óradíj \"szakértői díj\" -hirdetés 2020..2022";
        let p = parse_query(original);
        let scholar = native_url(Native::Scholar, original, &p).unwrap();
        assert!(scholar.contains("as_ylo=2020") && scholar.contains("as_yhi=2022"));
        let fb = native_url(Native::Facebook, original, &p).unwrap();
        assert!(!fb.contains("2020") && !fb.contains("hirdet"), "{fb}");
        let google = native_url(Native::Google, original, &p).unwrap();
        assert!(google.contains("2020..2022") || google.contains("2020%2E%2E2022"), "{google}");
        let bing = native_url(Native::Bing, original, &p).unwrap();
        assert!(!bing.contains("2020"), "{bing}");
        assert!(native_url(Native::None, original, &p).is_none());
    }

    #[test]
    fn operator_rendering_and_court_paths() {
        let p = parse_query("óradíj \"szakértői díj\" (házi OR otthoni) -hirdetés 2021..2023");
        assert_eq!(p.with_operators(), "óradíj \"szakértői díj\" (házi OR otthoni) -hirdetés");
        let eakta = PLATFORMS.iter().find(|x| x.id == "eakta").unwrap();
        let url = google_site_url(eakta, &p);
        assert!(url.contains("site%3Aeakta.birosag.hu%2Fanonimizalt-hatarozatok"), "{url}");
        assert!(url.contains("2021") && url.contains("2023"), "{url}");
        let kuria = tab_links("kártérítés", &["kuria_jogegyseg".to_string()], "general");
        assert!(kuria.iter().any(|l| l.url.contains("kuria-birosag.hu%2Fhu%2Fjogegysegi-hatarozatok-hatalyos")));
        assert!(kuria.iter().any(|l| l.url == "https://kuria-birosag.hu/hu/jogegysegi-hatarozatok-hatalyos"));
    }

    #[test]
    fn tab_links_use_google_site_search_for_login_walled_platforms() {
        let tabs = tab_links("takarítás eger órabér 2020..2022", &[], "general");
        let by_id = |id: &str| tabs.iter().find(|t| t.id == id).map(|t| t.url.clone()).unwrap_or_default();
        let fb = by_id("facebook");
        assert!(fb.contains("google.com/search") && fb.contains("site%3Afacebook.com"), "{fb}");
        assert!(!tabs.iter().any(|t| t.id == "x"));
        assert!(by_id("google_hirek").contains("tbm=nws"));
        assert!(by_id("reddit").contains("reddit.com/search"));
        assert!(by_id("magyar_kozlony").contains("magyarkozlony.hu"));
        assert!(by_id("eakta_oldal").starts_with("https://eakta.birosag.hu/"));
        assert!(!tabs.iter().any(|t| t.id == "hu_rss"));
        // a sorrend a platform-táblát követi: az első a Google
        assert_eq!(tabs[0].id, "google");
        assert!(!tabs.iter().any(|t| t.id == "scholar" || t.id == "pubmed"));
        let science = tab_links("sleep apnea 2020..2022", &[], "science");
        let ids: Vec<&str> = science.iter().map(|t| t.id.as_str()).collect();
        assert!(ids.contains(&"scholar") && ids.contains(&"pubmed") && ids.contains(&"arxiv") && ids.contains(&"mtmt"), "{ids:?}");
        assert!(!ids.contains(&"google"));
        assert!(science.iter().find(|t| t.id == "pubmed").unwrap().url.contains("pubmed.ncbi.nlm.nih.gov/?term=sleep+apnea"));
        assert!(science.iter().find(|t| t.id == "mtmt").unwrap().url.contains("google.com/search"));
        assert_eq!(tab_links("x", &["facebook".to_string()], "general").len(), 1);
    }

}
