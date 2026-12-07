//! Market data — Rust port of yulu0131/optshare's eastmoney futsseapi
//! JSONP endpoints, plus the tencent qt.gtimg.cn quote mirror fallback
//! (GBK-encoded) for index levels.

use crate::calendar::Calendar;
use chrono::{Datelike, NaiveDate};
use reqwest::Client;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0 Safari/537.36";

pub const COMMODITY_EXCHANGES: &[(&str, &[&str])] = &[
    ("shfe", &["cu", "ru", "au", "al", "zn", "rb", "ag"]),
    ("ine", &["sc", "nr", "lu"]),
    ("dce", &["m", "c", "i", "pg", "pp", "v", "l", "p", "a", "b", "y"]),
    ("czce", &["SR", "CF", "MA", "TA", "RM", "ZC", "OI", "PK"]),
];
pub const CFFEX_UNDERLYINGS: &[&str] = &["000300", "000852", "000016"];

pub const NAMES: &[(&str, &str)] = &[
    ("cu", "Copper"), ("ru", "Rubber"), ("au", "Gold"), ("al", "Aluminium"),
    ("zn", "Zinc"), ("rb", "Rebar"), ("ag", "Silver"), ("sc", "Crude Oil"),
    ("nr", "20# Rubber"), ("lu", "LU Fuel"), ("m", "Soymeal"), ("c", "Corn"),
    ("i", "Iron Ore"), ("pg", "LPG"), ("pp", "PP"), ("v", "PVC"), ("l", "LLDPE"),
    ("p", "Palm Oil"), ("a", "Soybean No.1"), ("b", "Soybean No.2"),
    ("y", "Soy Oil"), ("SR", "Sugar"), ("CF", "Cotton"), ("MA", "Methanol"),
    ("TA", "PTA"), ("RM", "Rapeseed Meal"), ("ZC", "Thermal Coal"),
    ("OI", "Rapeseed Oil"), ("PK", "Peanut"),
    ("000300", "CSI 300"), ("000852", "CSI 1000"), ("000016", "SSE 50"),
    ("000001", "SSE Composite"), ("399001", "SZSE Component"),
    ("399006", "ChiNext"), ("510050", "50ETF"), ("510300", "300ETF"),
    ("510500", "500ETF"), ("588000", "STAR 50ETF"), ("159915", "ChiNext ETF"),
    ("159919", "300ETF SZ"), ("159922", "500ETF SZ"),
];

pub fn display_name(code: &str) -> &str {
    NAMES
        .iter()
        .find(|(k, _)| *k == code)
        .map(|(_, v)| *v)
        .unwrap_or(code)
}

/// 8-second TTL cache, mirrors market_svc._cached.
pub struct Cache {
    map: Mutex<HashMap<String, (Instant, Value)>>,
}

impl Cache {
    pub fn new() -> Cache {
        Cache { map: Mutex::new(HashMap::new()) }
    }

    pub fn get(&self, key: &str) -> Option<Value> {
        let map = self.map.lock().unwrap();
        map.get(key).and_then(|(t, v)| {
            if t.elapsed().as_secs_f64() < 8.0 {
                Some(v.clone())
            } else {
                None
            }
        })
    }

    pub fn put(&self, key: &str, v: Value) {
        self.map.lock().unwrap().insert(key.to_string(), (Instant::now(), v));
    }
}

fn client() -> Client {
    Client::builder()
        // futsseapi commodity paths 400 on reqwest's HTTP/2 fingerprint;
        // HTTP/1.1 works across all endpoints.
        .http1_only()
        .timeout(std::time::Duration::from_secs(20))
        .pool_max_idle_per_host(16)
        .build()
        .expect("reqwest client")
}

async fn browser_get(url: &str) -> Result<String, String> {
    let rt_client = client();
    let resp = rt_client
        .get(url)
        .header("User-Agent", UA)
        .header("Referer", "https://quote.eastmoney.com/")
        .header("Accept", "*/*")
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let text = resp.text().await.map_err(|e| e.to_string())?;
    Ok(text)
}

/// optshare variety numbering (1-based index within each exchange list).
fn variety_no(symbol: &str) -> Option<&'static str> {
    let table: &[(&str, &[&str])] = &[
        ("shfe", &["cu", "ru", "au", "al", "zn", "rb", "ag"]),
        ("dce", &["m", "c", "i", "pg", "pp", "v", "l", "p", "a", "b", "y"]),
        ("czce", &["SR", "CF", "MA", "TA", "RM", "ZC", "OI", "PK"]),
    ];
    for (_, syms) in table {
        if let Some(pos) = syms.iter().position(|s| *s == symbol) {
            return Some(match pos {
                0 => "1",
                1 => "2",
                2 => "3",
                3 => "4",
                4 => "5",
                5 => "6",
                6 => "7",
                7 => "8",
                8 => "9",
                9 => "10",
                10 => "11",
                _ => return None,
            });
        }
    }
    None
}

/// futsseapi list URL given exchange or underlying symbol (optshare logic).
fn futsse_url(exchange: &str, symbol: Option<&str>) -> Result<String, String> {
    const BASE: &str = "https://futsseapi.eastmoney.com/list/";
    match symbol {
        None => match exchange {
            "shfe" | "dce" | "czce" | "ine" => {
                Ok(format!("{}{}OPTION", BASE, exchange.to_uppercase()))
            }
            _ => Err(format!("unsupported exchange {}", exchange)),
        },
        Some(sym) => {
            if sym == "sc" {
                return Ok(format!("{}variety/INEOPTION/1", BASE));
            }
            match variety_no(sym) {
                Some(no) => {
                    if ["cu", "ru"].contains(&sym) {
                        Ok(format!("{}variety/SHFEOPTION/{}", BASE, no))
                    } else if ["au", "al", "zn", "rb", "ag"].contains(&sym) {
                        Ok(format!("{}variety/151/{}", BASE, no))
                    } else if ["SR", "CF", "MA", "TA", "RM", "ZC", "OI", "PK"].contains(&sym) {
                        Ok(format!("{}variety/CZCEOPTION/{}", BASE, no))
                    } else {
                        Ok(format!("{}variety/DCEOPTION/{}", BASE, no))
                    }
                }
                None => Err(format!("unsupported symbol {}", symbol)),
            }
        }
    }
}

/// Strip JSONP wrapper: text from first '{' to matching end (optshare does
/// text[find('{'):-1]).
fn parse_jsonp(text: &str) -> Result<Value, String> {
    let start = text.find('{').ok_or("no json in response")?;
    let inner = &text[start..];
    // trim trailing non-json chars (e.g. ");")
    let v: Value = serde_json::from_str(inner).or_else(|_| {
        let end = inner
            .rfind('}')
            .ok_or_else(|| "no json end".to_string())?;
        serde_json::from_str(&inner[..=end]).map_err(|e| e.to_string())
    })?;
    Ok(v)
}

/// One eastmoney option row -> optshare-shaped record (Chinese column keys).
fn row_from_em(item: &Value) -> Map<String, Value> {
    let get = |k: &str| item.get(k).cloned().unwrap_or(Value::Null);
    let mut m = Map::new();
    m.insert("代码".into(), get("dm"));
    m.insert("名称".into(), get("name"));
    m.insert("最新价".into(), get("p").as_f64().map(|v| json!(v)).unwrap_or(Value::Null));
    m.insert("涨跌额".into(), get("zde"));
    // optshare leaves 涨跌幅 as a raw number; market_svc._rows strips "%"
    // into a float so the frontend can colour and sign-format it.
    m.insert("涨跌幅".into(), get("zdf"));
    m.insert("成交量".into(), get("np"));
    m.insert("成交额".into(), get("cje"));
    m.insert("持仓量".into(), get("ccl"));
    m.insert("行权价".into(), get("xqj"));
    m.insert("剩余日".into(), get("syr"));
    m.insert("日增".into(), get("rz"));
    m.insert("昨结".into(), get("zjsj"));
    m.insert("今开".into(), get("o"));
    m
}

fn is_finite_opt(v: &Value) -> bool {
    match v {
        Value::Number(n) => n.as_f64().map(|f| f.is_finite()).unwrap_or(false),
        _ => true,
    }
}

/// market_svc._enrich_commodity: parse strike/expiry from the contract code
/// (DCE/SHFE/INE: YYMM + 4-digit strike; CZCE: YMM + 3-digit strike), and
/// compute remaining trading days with the calendar engine.
fn enrich_commodity(rows: &mut [Map<String, Value>], cal: &Calendar) {
    let today = chrono::Local::now().date_naive();
    for r in rows.iter_mut() {
        let code = r.get("代码").and_then(|v| v.as_str()).unwrap_or("").to_string();
        // patterns like cu2501C78000, SR501C6000, m2505-P-3000
        let parsed = parse_contract(&code);
        if let Some((strike, expiry)) = parsed {
            if r.get("行权价").map(|v| v.is_null()).unwrap_or(true) {
                r.insert("行权价".into(), json!(strike));
            }
            if !r.contains_key("_expiry") || r.get("_expiry").map(|v| v.is_null()).unwrap_or(true) {
                r.insert("_expiry".into(), json!(expiry));
            }
            if r.get("剩余日").map(|v| v.is_null()).unwrap_or(true) {
                if let Some(days) = remaining_trading_days(cal, today, &expiry) {
                    r.insert("剩余日".into(), json!(days));
                }
            }
        }
        // NaN-safe: replace non-finite numbers with null
        for (_, v) in r.iter_mut() {
            if !is_finite_opt(v) {
                *v = Value::Null;
            }
        }
    }
}

fn parse_contract(code: &str) -> Option<(f64, String)> {
    // strip dashes: m2505-P-3000 -> m2505P3000
    let c: String = code.chars().filter(|ch| *ch != '-' && *ch != '_').collect();
    let b = c.as_bytes();
    // find digits start (after 1-2 letters)
    let mut i = 0;
    while i < b.len() && b[i].is_ascii_alphabetic() {
        i += 1;
    }
    if i == 0 || i > 2 {
        return None;
    }
    let letters = &c[..i];
    let rest = &c[i..];
    // split letters/CP from trailing strike digits
    let cp_pos = rest.find(|ch: char| ch == 'C' || ch == 'P')?;
    let digits = &rest[..cp_pos];
    let after = &rest[cp_pos..];
    if digits.len() != 3 && digits.len() != 4 {
        return None;
    }
    let cp = &after[..1];
    let strike_str = &after[1..];
    if strike_str.is_empty() || !strike_str.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    let strike: f64 = strike_str.parse().ok()?;
    let (year, month) = if digits.len() == 4 {
        (2000 + digits[..2].parse::<i32>().ok()?, digits[2..].parse::<u32>().ok()?)
    } else {
        (2000 + digits[..1].parse::<i32>().ok()?, digits[1..].parse::<u32>().ok()?)
    };
    let _ = letters;
    let _ = cp;
    Some((strike, format!("{:02}{:02}", year % 100, month)))
}

/// Trading days from today to the last trading day of the expiry month.
fn remaining_trading_days(cal: &Calendar, today: NaiveDate, expiry: &str) -> Option<i64> {
    if expiry.len() != 4 {
        return None;
    }
    let y: i32 = 2000 + expiry[..2].parse::<i32>().ok()?;
    let m: u32 = expiry[2..].parse::<u32>().ok()?;
    let mut end = NaiveDate::from_ymd_opt(y, m, 1)?;
    loop {
        let nxt = end + chrono::Duration::days(1);
        if nxt.month() != m || nxt.year() != y {
            break;
        }
        end = nxt;
    }
    while !cal.is_trading_day(end) {
        end -= chrono::Duration::days(1);
    }
    let n = cal.trading_days_count(today, end) as i64;
    Some(n.max(0))
}

pub async fn commodity_options(
    cache: &Cache,
    cal: &Calendar,
    exchange: &str,
    symbol: Option<&str>,
) -> Result<Value, String> {
    let key = format!("comm:{}:{}", exchange, symbol.unwrap_or("all"));
    if let Some(v) = cache.get(&key) {
        return Ok(v);
    }
    let url = futsse_url(exchange, symbol)?;
    let full = format!(
        "{}?cb=aaa_callback&orderBy=zdf&sort=desc&pageSize=200000&pageIndex=0&callbackName=aaa_callback&blockName=callback&_=1673576240696",
        url
    );
    let text = browser_get(&full).await?;
    let data = parse_jsonp(&text)?;
    let list = data
        .get("list")
        .and_then(|l| l.as_array())
        .cloned()
        .unwrap_or_default();
    let mut rows: Vec<Map<String, Value>> = list.iter().map(row_from_em).collect();
    enrich_commodity(&mut rows, cal);
    let v = Value::Array(rows.into_iter().map(Value::Object).collect());
    cache.put(&key, v.clone());
    Ok(v)
}

/// Synchronous-reqwest shim kept simple: market fetches run inside
/// tokio threads; blocking here is acceptable for the 8s-cached endpoints.
pub async fn cffex_options(
    cache: &Cache,
    underlying: Option<&str>,
) -> Result<Value, String> {
    let key = format!("cffex:{}", underlying.unwrap_or("all"));
    if let Some(v) = cache.get(&key) {
        return Ok(v);
    }
    let url = "https://futsseapi.eastmoney.com/list/option/221";
    let variety = match underlying {
        Some("000300") | None => "1",
        Some("000852") => "2",
        Some("000016") => "3",
        Some(other) => return Err(format!("wrong underlying symbol {}", other)),
    };
    let full = format!(
        "{}?variety={}&cb=aaa_callback&orderBy=zdf&sort=desc&pageSize=200000&pageIndex=0&callbackName=aaa_callback&blockName=callback&_=1673341385434",
        url, variety
    );
    let text = browser_get(&full).await?;
    let data = parse_jsonp(&text)?;
    let list = data
        .get("list")
        .and_then(|l| l.as_array())
        .cloned()
        .unwrap_or_default();
    let rows: Vec<Value> = list.iter().map(|it| Value::Object(row_from_em(it))).collect();
    let v = Value::Array(rows);
    cache.put(&key, v.clone());
    Ok(v)
}

/// tencent qt.gtimg.cn mirror for index quotes (GBK payload).
pub async fn current_index(cache: &Cache) -> Value {
    let key = "index";
    if let Some(v) = cache.get(key) {
        return v;
    }
    let v = match tencent_index().await {
        Ok(rows) => json!({ "rows": rows }),
        Err(e) => json!({ "rows": [], "error": e.chars().take(200).collect::<String>() }),
    };
    cache.put(key, v.clone());
    v
}

async fn tencent_index() -> Result<Vec<Value>, String> {
    const TENCENT_MAP: &[(&str, &str)] = &[
        ("000001", "sh000001"),
        ("000300", "sh000300"),
        ("000852", "sh000852"),
        ("000016", "sh000016"),
        ("399001", "sz399001"),
        ("399006", "sz399006"),
        ("510050", "sh510050"),
        ("510300", "sh510300"),
        ("510500", "sh510500"),
        ("588000", "sh588000"),
        ("159915", "sz159915"),
        ("159919", "sz159919"),
        ("159922", "sz159922"),
    ];
    let syms: Vec<&str> = TENCENT_MAP.iter().map(|(_, s)| *s).collect();
    let url = format!("https://qt.gtimg.cn/q={}", syms.join(","));
    let rt_client = client();
    let bytes = rt_client
        .get(&url)
        .header("User-Agent", UA)
        .header("Referer", "https://gu.qq.com/")
        .send()
        .await
        .map_err(|e| e.to_string())?
        .bytes()
        .await
        .map_err(|e| e.to_string())?;
    let (text, _, _) = encoding_rs::GBK.decode(&bytes);
    let mut rows = Vec::new();
    for line in text.split(';') {
        let line = line.trim();
        if line.is_empty() || !line.contains('=') {
            continue;
        }
        let (lhs, rhs) = line.split_once('=').unwrap();
        let payload = rhs.trim().trim_matches('"');
        let parts: Vec<&str> = payload.split('~').collect();
        if parts.len() < 33 {
            continue;
        }
        let raw_sym = lhs.trim_start_matches("v_");
        let code = TENCENT_MAP
            .iter()
            .find(|(_, s)| *s == raw_sym)
            .map(|(c, _)| *c)
            .unwrap_or(raw_sym);
        let f = |i: usize| -> f64 { parts.get(i).and_then(|s| s.parse().ok()).unwrap_or(0.0) };
        let last = f(3);
        let prev_close = f(4);
        let chg = if prev_close != 0.0 {
            (last - prev_close) / prev_close * 100.0
        } else {
            0.0
        };
        let mut m = Map::new();
        m.insert("代码".into(), json!(code));
        m.insert("名称".into(), json!(parts[1]));
        m.insert("最新价".into(), json!(last));
        m.insert("涨跌幅".into(), json!(format!("{:.2}%", chg)));
        m.insert("涨跌额".into(), json!(((last - prev_close) * 100.0).round() / 100.0));
        m.insert("成交量".into(), json!(f(6)));
        m.insert("成交额".into(), json!(f(37) / 10000.0));
        m.insert("振幅".into(), json!(f(43)));
        m.insert("最高".into(), json!(f(33)));
        m.insert("最低".into(), json!(f(34)));
        m.insert("今开".into(), json!(f(5)));
        m.insert("昨收".into(), json!(prev_close));
        m.insert("量比".into(), Value::Null);
        rows.push(Value::Object(m));
    }
    Ok(rows)
}
