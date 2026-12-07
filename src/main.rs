//! OPT/LAB — live China derivatives dashboard (Rust edition).
//!
//! Serves the embedded static frontend plus JSON APIs:
//!   GET  /api/health
//!   GET  /api/session         trading-day/session engine state
//!   GET  /api/assets          asset-class registry
//!   GET  /api/index           index quote tape (tencent mirror)
//!   GET  /api/chain           option chain (eastmoney futsseapi)
//!   POST /api/price           Monte Carlo structured-product pricing
//!   GET  /pricing/products    product list + defaults

use optlab::calendar;
use optlab::pricing;
mod market;

use axum::extract::{Query, State};
use axum::http::{header, StatusCode, Uri};
use axum::response::{Html, IntoResponse, Json, Response};
use axum::routing::{get, post};
use axum::Router;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::sync::Arc;

use calendar::Calendar;
use market::Cache;

struct AppState {
    cal: Calendar,
    cache: Cache,
}

static INDEX_HTML: &str = include_str!("../static/index.html");
static STYLE_CSS: &str = include_str!("../static/style.css");
static APP_JS: &str = include_str!("../static/app.js");

#[tokio::main]
async fn main() {
    let state = Arc::new(AppState {
        cal: Calendar::load_embedded(),
        cache: Cache::new(),
    });

    let app = Router::new()
        .route("/api/health", get(health))
        .route("/api/session", get(session))
        .route("/api/assets", get(assets))
        .route("/api/index", get(index))
        .route("/api/chain", get(chain))
        .route("/api/price", post(price))
        .route("/pricing/products", get(products))
        .route("/static/style.css", get(style_css))
        .route("/static/app.js", get(app_js))
        .fallback(fallback)
        .with_state(state);

    let port: u16 = std::env::var("PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(8000);
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port))
        .await
        .expect("bind");
    println!("OPT/LAB rust listening on 0.0.0.0:{}", port);
    axum::serve(listener, app).await.unwrap();
}

async fn health() -> Json<Value> {
    Json(json!({ "ok": true }))
}

async fn session(State(st): State<Arc<AppState>>) -> Json<Value> {
    Json(st.cal.session_status(chrono::Local::now()))
}

async fn assets() -> Json<Value> {
    let name_map = |syms: &[&str]| -> Map<String, Value> {
        syms.iter()
            .map(|s| (s.to_string(), json!(market::display_name(s))))
            .collect()
    };
    let commodity: Vec<Value> = market::COMMODITY_EXCHANGES
        .iter()
        .map(|(ex, syms)| {
            json!({
                "exchange": ex,
                "symbols": syms,
                "names": name_map(syms),
            })
        })
        .collect();
    let index: Vec<Value> = [json!({
        "exchange": "cffex",
        "symbols": market::CFFEX_UNDERLYINGS,
        "names": name_map(market::CFFEX_UNDERLYINGS),
    })]
    .to_vec();
    Json(json!({ "commodity": commodity, "index": index }))
}

async fn index(State(st): State<Arc<AppState>>) -> Json<Value> {
    Json(market::current_index(&st.cache).await)
}

#[derive(Deserialize)]
struct ChainQuery {
    asset: Option<String>,
    exchange: Option<String>,
    symbol: Option<String>,
}

async fn chain(
    State(st): State<Arc<AppState>>,
    Query(q): Query<ChainQuery>,
) -> Json<Value> {
    let asset = q.asset.unwrap_or_else(|| "commodity".into());
    let exchange = q.exchange.unwrap_or_else(|| "shfe".into());
    let symbol = q.symbol;

    let result = match asset.as_str() {
        "commodity" => {
            market::commodity_options(&st.cache, &st.cal, &exchange, symbol.as_deref()).await
        }
        "index" => market::cffex_options(&st.cache, symbol.as_deref()).await,
        other => Err(format!("unknown asset {}", other)),
    };

    let base = || {
        let mut m = Map::new();
        m.insert("asset".into(), json!(asset));
        m.insert("exchange".into(), json!(exchange));
        if let Some(s) = &symbol {
            m.insert("symbol".into(), json!(s));
        }
        m
    };

    match result {
        Ok(rows) => {
            let mut m = base();
            m.insert("rows".into(), rows);
            Json(Value::Object(m))
        }
        Err(e) => {
            let mut m = base();
            m.insert("rows".into(), json!([]));
            m.insert("error".into(), json!(e.chars().take(200).collect::<String>()));
            Json(Value::Object(m))
        }
    }
}

#[derive(Deserialize)]
struct PriceRequest {
    product: Option<String>,
    #[serde(default)]
    params: Map<String, Value>,
}

async fn price(
    State(st): State<Arc<AppState>>,
    Json(req): Json<PriceRequest>,
) -> Json<Value> {
    let product = req.product.unwrap_or_else(|| "fcn".into());
    let p = parse_params(&req.params);
    let cal = st.cal.clone_for_pricing();
    let product_c = product.clone();
    let result = tokio::task::spawn_blocking(move || {
        pricing::price(&product_c, &p, &cal)
    })
    .await;
    match result {
        Ok(Ok(r)) => Json(json!({ "ok": true, "result": Value::Object(r.map) })),
        Ok(Err(e)) => Json(json!({ "ok": false, "error": e })),
        Err(e) => Json(json!({ "ok": false, "error": e.to_string() })),
    }
}

fn parse_params(m: &Map<String, Value>) -> pricing::PriceParams {
    let mut d = pricing::PriceParams::default();
    let f = |k: &str| m.get(k).and_then(|v| v.as_f64());
    let i = |k: &str| m.get(k).and_then(|v| v.as_i64());
    if let Some(v) = f("spot") { d.spot = v; }
    if let Some(v) = f("vol") { d.vol = v; }
    if let Some(v) = f("rate") { d.rate = v; }
    if let Some(v) = f("coupon") { d.coupon = v; }
    if let Some(v) = f("ko_barrier") { d.ko_barrier = v; }
    if let Some(v) = f("ki_barrier") { d.ki_barrier = v; }
    if let Some(v) = f("settlement_barrier") { d.settlement_barrier = v; }
    if let Some(v) = i("tenor_months") { d.tenor_months = v; }
    if let Some(v) = i("paths") { d.paths = v.max(1) as usize; }
    if let Some(v) = i("steps_per_year") { d.steps_per_year = v.max(1) as usize; }
    if let Some(v) = m.get("buyer").and_then(|v| v.as_bool()) { d.buyer = v; }
    d
}

async fn products() -> Json<Value> {
    Json(json!({
        "products": ["fcn", "phoenix", "dcn", "accumulator", "snowball"],
        "defaults": {
            "spot": 100.0, "vol": 0.20, "rate": 0.02, "tenor_months": 12,
            "ko_barrier": 1.00, "ki_barrier": 0.80, "settlement_barrier": 1.00,
            "coupon": 0.15, "paths": 25000, "steps_per_year": 100, "buyer": false,
        },
    }))
}

async fn style_css() -> Response {
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        STYLE_CSS,
    )
        .into_response()
}

async fn app_js() -> Response {
    (
        [(header::CONTENT_TYPE, "application/javascript; charset=utf-8")],
        APP_JS,
    )
        .into_response()
}

async fn fallback(uri: Uri) -> Response {
    let path = uri.path();
    if path == "/" || path == "/index.html" {
        return Html(INDEX_HTML).into_response();
    }
    if path == "/style.css" {
        return style_css().await;
    }
    if path == "/app.js" {
        return app_js().await;
    }
    (
        StatusCode::NOT_FOUND,
        Json(json!({ "error": "not found", "path": path })),
    )
        .into_response()
}
