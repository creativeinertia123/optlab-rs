# OPT/LAB (Rust)

Live China derivatives dashboard: trading-calendar engine, option chains from
eastmoney, and Monte Carlo pricing for structured products. Single static
binary, zero native runtime dependencies.

## What it is

A dark-terminal web dashboard for the Chinese listed-options market:

- **Trading calendar engine** — automatic trading-day/session detection
  (tday roll at 19:30, night 20:30–02:31, day 08:30–15:30), ported from
  [shawn666liu/tradecalendar-rs](https://github.com/shawn666liu/tradecalendar-rs)
  with its calendar data vendored under `data/` (per-year files). The upstream crate's
  odbc-api/sqlx/clickhouse database backends are not ported; the calendar
  logic (search, fail-safe working-day fallback, session windows) is a
  faithful reimplementation.
- **Market data** — Rust port of
  [yulu0131/optshare](https://github.com/yulu0131/optshare)'s eastmoney
  `futsseapi` JSONP endpoints: SHFE / INE / DCE / CZCE commodity options and
  CFFEX index options (CSI 300 / CSI 1000 / SSE 50). Commodity contract codes
  are parsed for strike/expiry (DCE/SHFE/INE `YYMM`, CZCE `YMM`) and enriched
  with remaining trading days from the calendar engine. Index quotes fall back
  to the tencent `qt.gtimg.cn` mirror (GBK decoded).
- **Pricing** — Rust port of
  [yulu0131/qdpmc](https://github.com/yulu0131/qdpmc) (pyoptmc 0.14.4):
  Black-Scholes GBM on the merged observation grid (per-trading-day
  drift/diffusion, day_counter 244), finite-difference greeks on shared
  random draws (ds 0.01, dr 0.01, dv 0.005, one-trading-day theta). Products:
  FCN, Phoenix, DCN (StandardPhoenix), Snowball (UpOutDownIn / UpOut), and an
  accumulator (DoubleBarrierAccumulator, AT_OBSERVATION settlement). The
  internal greeks reproduce external finite differences to 4 decimals
  (`cargo run --release --example xval <product>`). pyoptmc's own holiday
  table has no 2027 entries; this port generates observation dates from the
  exchange calendar above, which is the more accurate of the two.

## Run

```sh
cargo build --release
PORT=8000 ./target/release/optlab
# open http://localhost:8000
```

## Docker

```sh
docker build -t optlab .
docker run -p 8000:8000 optlab
```

The runtime image is `debian:bookworm-slim` with a single binary — no ODBC,
no OpenSSL, no Python.

## API

| Endpoint | Description |
| --- | --- |
| `GET /api/health` | liveness |
| `GET /api/session` | trading-day / session state |
| `GET /api/assets` | asset-class registry |
| `GET /api/index` | index quote tape (tencent mirror) |
| `GET /api/chain?asset=commodity&exchange=shfe&symbol=cu` | option chain |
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

MIT. `data/cal_*.csv` and `data/holidays.csv` derive from
shawn666liu/tradecalendar-rs (MIT); pricing semantics follow yulu0131/qdpmc;
market-data endpoints belong to eastmoney/tencent.
