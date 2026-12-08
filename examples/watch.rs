//! Watcher: check shawn666liu/tradecalendar-rs for annual calendar data updates.
//!
//! The vendored data in `data/cal_*.csv` is hand-edited upstream once a year
//! after the State Council holiday announcement. This example compares the
//! embedded calendar against upstream and reports drift.
//!
//! Usage:
//!   cargo run --example watch           full check (needs network to api.github.com)
//!   cargo run --example watch -- --local   report embedded coverage only (offline)
//!
//! Exit codes: 0 = up to date, 1 = new or revised calendar data upstream, 2 = error.

use std::process::ExitCode;

use optlab::calendar::Calendar;

const UPSTREAM: &str = "shawn666liu/tradecalendar-rs";
const VENDOR_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/data");
const FIRST_VENDORED_YEAR: i32 = 2023;
const LAST_VENDORED_YEAR: i32 = 2027;

fn local_csv(year: i32) -> Option<Vec<u8>> {
    std::fs::read(format!("{VENDOR_DIR}/cal_{year}.csv")).ok()
}

fn local_coverage() -> Result<(chrono::NaiveDate, chrono::NaiveDate), String> {
    let cal = Calendar::load_embedded();
    match (cal.min_date(), cal.max_date()) {
        (Some(lo), Some(hi)) => Ok((lo, hi)),
        _ => Err("embedded calendar is empty".into()),
    }
}

/// Normalise line endings so a CRLF re-export upstream does not count as a revision.
fn normalised(bytes: &[u8]) -> Vec<u8> {
    bytes
        .iter()
        .copied()
        .filter(|&b| b != b'\r')
        .collect()
}

struct GhFile {
    path: String,
    year: i32,
}

/// List every cal_YYYY.csv in the upstream default branch, wherever it lives.
async fn upstream_calendar_files(
    client: &reqwest::Client,
    branch: &str,
) -> Result<Vec<GhFile>, String> {
    let url = format!("https://api.github.com/repos/{UPSTREAM}/git/trees/{branch}?recursive=1");
    let text = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("GET {url} failed: {e}"))?
        .text()
        .await
        .map_err(|e| format!("reading tree for {UPSTREAM} failed: {e}"))?;
    let body: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| format!("decoding tree for {UPSTREAM} failed: {e}"))?;
    let mut out = Vec::new();
    if let Some(entries) = body["tree"].as_array() {
        for e in entries {
            let Some(path) = e["path"].as_str() else { continue };
            let file = path.rsplit('/').next().unwrap_or(path);
            if let Some(year) = parse_cal_year(file) {
                out.push(GhFile { path: path.to_string(), year });
            }
        }
    }
    out.sort_by_key(|f| f.year);
    Ok(out)
}

fn parse_cal_year(file_name: &str) -> Option<i32> {
    let stem = file_name.strip_suffix(".csv")?;
    let year = stem.strip_prefix("cal_")?;
    if year.len() == 4 && year.bytes().all(|b| b.is_ascii_digit()) {
        year.parse().ok()
    } else {
        None
    }
}

async fn fetch_upstream(
    client: &reqwest::Client,
    branch: &str,
    path: &str,
) -> Result<Vec<u8>, String> {
    let url = format!("https://raw.githubusercontent.com/{UPSTREAM}/{branch}/{path}");
    let resp = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("GET {url} failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("GET {url} -> {}", resp.status()));
    }
    resp.bytes()
        .await
        .map(|b| b.to_vec())
        .map_err(|e| format!("reading {url} failed: {e}"))
}

#[tokio::main]
async fn main() -> ExitCode {
    let local_only = std::env::args().any(|a| a == "--local");

    let (lo, hi) = match local_coverage() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("ERROR: {e}");
            return ExitCode::from(2);
        }
    };
    println!("vendored coverage: {lo} .. {hi}");

    if local_only {
        return ExitCode::SUCCESS;
    }

    let client = match reqwest::Client::builder()
        .user_agent("optlab-watch (github.com/creativeinertia123/optlab-rs)")
        .timeout(std::time::Duration::from_secs(30))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            eprintln!("ERROR: building http client: {e}");
            return ExitCode::from(2);
        }
    };

    let repo: serde_json::Value = match client
        .get(format!("https://api.github.com/repos/{UPSTREAM}"))
        .send()
        .await
    {
        Ok(r) => {
            let text = match r.text().await {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("ERROR: reading repo metadata: {e}");
                    return ExitCode::from(2);
                }
            };
            match serde_json::from_str(&text) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("ERROR: decoding repo metadata: {e}");
                    return ExitCode::from(2);
                }
            }
        }
        Err(e) => {
            eprintln!("ERROR: fetching repo metadata for {UPSTREAM}: {e}");
            return ExitCode::from(2);
        }
    };
    let branch = match repo["default_branch"].as_str() {
        Some(b) => b.to_string(),
        None => {
            eprintln!("ERROR: no default_branch in repo metadata");
            return ExitCode::from(2);
        }
    };
    println!("upstream default branch: {branch}");

    let files = match upstream_calendar_files(&client, &branch).await {
        Ok(f) => f,
        Err(e) => {
            eprintln!("ERROR: {e}");
            return ExitCode::from(2);
        }
    };
    if files.is_empty() {
        eprintln!("ERROR: no cal_YYYY.csv files found upstream; upstream layout may have changed");
        return ExitCode::from(2);
    }

    let mut drift = false;

    for f in &files {
        if f.year < FIRST_VENDORED_YEAR || f.year > LAST_VENDORED_YEAR {
            println!("NEW YEAR: upstream has {} (outside vendored {FIRST_VENDORED_YEAR}..={LAST_VENDORED_YEAR})", f.path);
            drift = true;
            continue;
        }
        let local = match local_csv(f.year) {
            Some(l) => l,
            None => {
                println!("MISSING LOCALLY: {} exists upstream but data/cal_{}.csv is absent", f.path, f.year);
                drift = true;
                continue;
            }
        };
        match fetch_upstream(&client, &branch, &f.path).await {
            Ok(remote) => {
                if normalised(&remote) != normalised(&local) {
                    println!("REVISED: {} differs from vendored data/cal_{}.csv", f.path, f.year);
                    drift = true;
                }
            }
            Err(e) => {
                eprintln!("ERROR: {e}");
                return ExitCode::from(2);
            }
        }
    }

    if drift {
        println!();
        println!("Re-vendor steps:");
        println!("  1. copy the upstream cal_YYYY.csv files into data/");
        println!("  2. extend the include_str! list in src/calendar.rs if a new year was added");
        println!("  3. update the coverage note in README.md");
        return ExitCode::from(1);
    }

    println!("up to date: no new years, no revisions");
    ExitCode::SUCCESS
}
