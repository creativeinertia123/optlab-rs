Live China derivatives dashboard: trading-calendar engine, option chains from
optshare-compatible quote mirrors, and Monte-Carlo pricing for
structured products (snowball, phoenix, FCN) with full greeks.

## Features

- **Trading calendar engine** — automatic trading-day/session detection
  (tday_shift 19:30 semantics), ported from
  [shawn666liu/tradecalendar-rs](https://github.com/shawn666liu/tradecalendar-rs)
  with its calendar data vendored under `data/` (per-year files). The upstream crate's
  odbc-api/sqlx/clickhouse database backends are not ported; the calendar
  semantics are.
- **Market data** — ETF option chains from eastmoney futsseapi with a tencent
  mirror fallback (port of the optshare approach), with remaining trading days
  from the calendar engine. Index quotes fall back to the tencent mirror when
  eastmoney's index-chain table has no current-year entries; note eastmoney's
  index-chain table has no 2027 entries; this port generates observation dates
  from the exchange calendar above, which is the more accurate of the two.
- **Pricing** — qdpmc-style MC engine ( Sobol-free, xoshiro256** + Box-Muller )
  for snowball / phoenix / FCN, PV + delta + gamma + vega + theta. Cross-check
  `examples/xval.rs` reproduces finite-difference greeks from an external pricer.

## Run

Docker:

```
docker build -t optlab .
docker run -p 8000:8000 optlab
```

or natively: `cargo run --release` then open http://localhost:8000

## API

| Endpoint | Purpose |
|---|---|
| `GET /api/session` | session status + calendar coverage notice |
| `GET /api/chain?asset=etf&exchange=sh&symbol=510050` | ETF option chain |
| `GET /api/chain?asset=index&exchange=cffex&symbol=000300` | CFFEX chain |
| `POST /api/price` | `{"product":"fcn","params":{...}}` → PV + greeks |
| `GET /pricing/products` | product list and defaults |

## Calendar updates

`data/cal_*.csv` covers 2023-01-01 to 2027-12-31 (the window the dashboard
actually queries; the engine only looks back one trading day). The upstream
project hand-edits holidays every year-end after the State Council
announcement; refresh the matching `data/cal_<year>.csv` rows from
[shawn666liu/tradecalendar-rs](https://github.com/shawn666liu/tradecalendar-rs)
when a new year is published. Out-of-range dates fall back to working-day
semantics with an `engine_error` notice on `/api/session`, so the dashboard
degrades visibly rather than silently.

A scheduled watcher covers this: `cargo run --example watch` compares the
vendored files against the upstream default branch (exit 1 on drift) and runs
monthly via `.github/workflows/watch.yml`, opening an issue when new or
revised calendar data appears. `--local` reports embedded coverage offline.

## Layout

```
src/calendar.rs   trading calendar engine (tradecalendar-rs port)
src/market.rs     eastmoney futsseapi + tencent mirror (optshare port)
src/pricing.rs    MC engine + product payoffs (qdpmc port)
src/rng.rs        xoshiro256** + Box-Muller
src/main.rs       axum server, embedded static frontend
data/             cal_*.csv, holidays.csv (vendored from tradecalendar-rs)
static/           dashboard frontend (vanilla JS)
examples/xval.rs   internal-vs-external greeks finite-difference check
examples/watch.rs  upstream calendar-data drift watcher
```

## License

MIT. Calendar data from
shawn666liu/tradecalendar-rs (MIT); pricing semantics follow yulu0131/qdpmc;
market data approach follows yulu0131/optshare. Data feeds belong to their
respective providers; this project is unaffiliated.
