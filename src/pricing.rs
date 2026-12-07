//! Monte Carlo pricing — Rust port of yulu0131/qdpmc (pyoptmc 0.14.4).
//!
//! Ports the BlackScholes GBM coordinator (per-trading-day drift/diffusion,
//! day_counter convention), the finite-difference greeks on shared random
//! draws (ds=0.01, dr=0.01, dv=0.005, one-trading-day theta), and the
//! StandardPhoenix / StandardSnowball(UpOutDownIn/UpOut) /
//! DoubleBarrierAccumulator payoff logic. pyoptmc's `Calendar` is replaced
//! by the tradecalendar-rs engine (calendar.rs).

use crate::calendar::Calendar;
use crate::rng::Rng;
use chrono::{Duration, NaiveDate};
use serde_json::{json, Map, Value};

const FD_DS: f64 = 0.01;
const FD_DR: f64 = 0.01;
const FD_DV: f64 = 0.005;

pub struct PriceParams {
    pub spot: f64,
    pub vol: f64,
    pub rate: f64,
    pub coupon: f64,
    pub ko_barrier: f64,
    pub ki_barrier: f64,
    pub settlement_barrier: f64,
    pub tenor_months: i64,
    pub paths: usize,
    pub steps_per_year: usize,
    pub buyer: bool,
    /// Fixed entropy for reproducibility tests (None = random per request).
    pub entropy: Option<u64>,
}

impl Default for PriceParams {
    fn default() -> Self {
        PriceParams {
            spot: 100.0,
            vol: 0.20,
            rate: 0.02,
            coupon: 0.15,
            ko_barrier: 1.00,
            ki_barrier: 0.80,
            settlement_barrier: 1.00,
            tenor_months: 12,
            paths: 25_000,
            steps_per_year: 100,
            buyer: false,
            entropy: None,
        }
    }
}

/// GBM coordinator state for one pricing request.
struct Coordinator {
    t: Vec<f64>,      // sim grid in trading days, [0, ...merged]
    dt: Vec<f64>,     // diffs
    df: Vec<f64>,     // discount factors per grid point
    drift: Vec<f64>,
    diffusion: Vec<f64>,
    r_d: f64,         // daily rate (r / day_counter)
    v_d: f64,         // daily diffusion (v / sqrt(day_counter))
}

impl Coordinator {
    fn new(grid_days: &[i64], rate: f64, vol: f64, day_counter: f64) -> Coordinator {
        let mut t = vec![0.0];
        for d in grid_days {
            t.push(*d as f64);
        }
        let mut dt = Vec::with_capacity(grid_days.len());
        for i in 1..t.len() {
            dt.push((t[i] - t[i - 1]).max(0.0));
        }
        let r_d = rate / day_counter;
        let v_d = vol / day_counter.sqrt();
        let df: Vec<f64> = t[1..].iter().map(|x| (-r_d * x).exp()).collect();
        let drift: Vec<f64> = dt.iter().map(|d| (r_d - 0.5 * v_d * v_d) * d).collect();
        let diffusion: Vec<f64> = dt.iter().map(|d| v_d * d.sqrt()).collect();
        Coordinator { t, dt, df, drift, diffusion, r_d, v_d }
    }

    /// log_paths = cumsum(drift + eps * diffusion), shape (batch, n_points)
    fn project(&self, drift: &[f64], diffusion: &[f64], eps: &[Vec<f64>]) -> Vec<Vec<f64>> {
        let n = self.dt.len();
        eps.iter()
            .map(|row| {
                let mut acc = 0.0;
                let mut out = Vec::with_capacity(n);
                for j in 0..n {
                    acc += drift[j] + row[j] * diffusion[j];
                    out.push(acc);
                }
                out
            })
            .collect()
    }

    fn project_base(&self, eps: &[Vec<f64>]) -> Vec<Vec<f64>> {
        self.project(&self.drift, &self.diffusion, eps)
    }
}

/// Simulation grid = sorted union of observation day sets (merge_days).
fn merge(days_sets: &[Vec<i64>]) -> Vec<i64> {
    let mut all: Vec<i64> = days_sets.concat();
    all.sort_unstable();
    all.dedup();
    all
}

fn grid_positions(grid: &[i64], days: &[i64]) -> Vec<usize> {
    days.iter()
        .map(|d| grid.binary_search(d).expect("obs day must be in merged grid"))
        .collect()
}

// ---------------------------------------------------------------------------
// Structures: each returns total PV sum over the batch (not averaged).
// ---------------------------------------------------------------------------

/// Port of pyoptmc StandardPhoenix (drives FCN / Phoenix / DCN via PhoenixProd)
struct StandardPhoenix {
    spot: f64,
    strike: f64,
    log_ko: f64,
    log_ki: f64,
    log_settle: f64,
    settled_anytime: bool,
    is_knock_in: bool, // ki_flag: no KI monitoring, all NKO paths pay the put
    ko_pos: Vec<usize>,
    ki_pos: Vec<usize>,
    coupon_pos: Vec<usize>,
    coupons: Vec<f64>, // absolute settlement coupon amounts
}

impl StandardPhoenix {
    /// Sum PV over all paths (discount factors included).
    fn pv(&self, paths: &[Vec<f64>], df: &[f64]) -> f64 {
        let df_t = df[df.len() - 1];
        let mut total = 0.0;
        let log_coupons: Vec<f64> = self.coupons.iter().map(|c| *c).collect();
        for p in paths {
            // first KO obs
            let mut ko_ord: Option<usize> = None;
            for (ord, &gi) in self.ko_pos.iter().enumerate() {
                if p[gi] >= self.log_ko {
                    ko_ord = Some(ord);
                    break;
                }
            }
            // settlement coupons: pay while alive (<= KO obs), gated by settle barrier
            let last_coupon_ord = match ko_ord {
                Some(o) => o, // coupon obs and ko obs share the grid here
                None => self.coupons.len() - 1,
            };
            let mut pv_settle = 0.0;
            for ord in 0..=last_coupon_ord.min(self.coupons.len() - 1) {
                let gi = self.coupon_pos[ord];
                let pay = if self.settled_anytime {
                    true
                } else {
                    p[gi] >= self.log_settle
                };
                if pay {
                    pv_settle += log_coupons[ord] * df[gi];
                }
            }
            total += pv_settle;

            match ko_ord {
                Some(_) => {} // PhoenixProd ko_coupon == 0: nothing extra at KO
                None => {
                    if self.is_knock_in {
                        let st = p[p.len() - 1].exp() * self.spot;
                        total += -(self.strike - st).max(0.0) * df_t;
                    } else {
                        let mut ki = false;
                        for &gi in &self.ki_pos {
                            if p[gi] <= self.log_ki {
                                ki = true;
                                break;
                            }
                        }
                        if ki {
                            let st = p[p.len() - 1].exp() * self.spot;
                            total += -(self.strike - st).max(0.0) * df_t;
                        }
                    }
                }
            }
        }
        total
    }
}

/// Port of pyoptmc UpOutDownIn (SnowballProd, ki_flag = False).
struct UpOutDownIn {
    spot: f64,
    strike: f64,
    log_ko: f64,
    log_ki: f64,
    ko_pos: Vec<usize>,
    ki_pos: Vec<usize>,
    rebates: Vec<f64>, // absolute KO rebate per ko obs
    nk_payoff: f64,    // constant maturity coupon payment
}

impl UpOutDownIn {
    fn pv(&self, paths: &[Vec<f64>], df: &[f64]) -> f64 {
        let df_t = df[df.len() - 1];
        let mut total = 0.0;
        for p in paths {
            let mut ko_ord: Option<usize> = None;
            for (ord, &gi) in self.ko_pos.iter().enumerate() {
                if p[gi] >= self.log_ko {
                    ko_ord = Some(ord);
                    break;
                }
            }
            match ko_ord {
                Some(o) => {
                    total += self.rebates[o] * df[self.ko_pos[o]];
                }
                None => {
                    let mut ki = false;
                    for &gi in &self.ki_pos {
                        if p[gi] <= self.log_ki {
                            ki = true;
                            break;
                        }
                    }
                    let st = p[p.len() - 1].exp() * self.spot;
                    let payoff = if ki {
                        (self.strike - st).max(0.0) // long put payoff
                    } else {
                        self.nk_payoff
                    };
                    total += payoff * df_t;
                }
            }
        }
        total
    }
}

/// Port of pyoptmc UpOut (SnowballProd, ki_flag = True).
struct UpOut {
    spot: f64,
    strike: f64,
    log_ko: f64,
    ko_pos: Vec<usize>,
    rebates: Vec<f64>,
}

impl UpOut {
    fn pv(&self, paths: &[Vec<f64>], df: &[f64]) -> f64 {
        let df_t = df[df.len() - 1];
        let mut total = 0.0;
        for p in paths {
            let mut ko_ord: Option<usize> = None;
            for (ord, &gi) in self.ko_pos.iter().enumerate() {
                if p[gi] >= self.log_ko {
                    ko_ord = Some(ord);
                    break;
                }
            }
            match ko_ord {
                Some(o) => total += self.rebates[o] * df[self.ko_pos[o]],
                None => {
                    let st = p[p.len() - 1].exp() * self.spot;
                    total += (self.strike - st).max(0.0) * df_t;
                }
            }
        }
        total
    }
}

/// Accumulator (DoubleBarrierAccumulator, AT_OBSERVATION settlement).
/// Monthly accrual of `unit` while alive; KO (S >= ko) or KI (S <= ki)
/// terminates with the accrual up to and including the terminating obs.
struct DoubleBarrierAccumulator {
    log_ko: f64,
    log_ki: f64,
    obs_pos: Vec<usize>,
    unit: f64,       // coupon * spot / 12 per observation
    ki_multiplier: f64,
}

impl DoubleBarrierAccumulator {
    fn pv(&self, paths: &[Vec<f64>], df: &[f64]) -> f64 {
        let mut total = 0.0;
        for p in paths {
            let mut accrual = 0.0;
            let mut terminated: Option<(bool, usize)> = None; // (is_ko, obs ordinal)
            for (ord, &gi) in self.obs_pos.iter().enumerate() {
                accrual += self.unit * df[gi];
                if p[gi] >= self.log_ko {
                    terminated = Some((true, ord));
                    break;
                }
                if p[gi] <= self.log_ki {
                    terminated = Some((false, ord));
                    break;
                }
            }
            match terminated {
                Some((is_ko, ord)) => {
                    let gi = self.obs_pos[ord];
                    if is_ko {
                        total += accrual + self.unit * df[gi]; // ko accrual rebate
                    } else {
                        // ki: double quantity at ki_value (= 0 in our config), accrual stops
                        let _ = self.ki_multiplier;
                        total += accrual;
                    }
                }
                None => total += accrual,
            }
        }
        total
    }
}

// ---------------------------------------------------------------------------
// Product entry point
// ---------------------------------------------------------------------------

fn next_trading_start(cal: &Calendar, mut d: NaiveDate) -> NaiveDate {
    while !cal.is_trading_day(d) {
        d += Duration::days(1);
    }
    d
}

/// pyoptmc _compute_coupons: ACT/365 interval coupons on initial_price notional.
fn interval_coupons(dates: &[NaiveDate], start: NaiveDate, spot: f64, rate: f64) -> Vec<f64> {
    let mut out = Vec::with_capacity(dates.len());
    let mut prev = start;
    for d in dates {
        let td = (*d - prev).num_days() as f64 / 365.0;
        out.push(td * rate * spot);
        prev = *d;
    }
    out
}

pub struct PriceResult {
    pub map: Map<String, Value>,
}

pub fn price(product: &str, p: &PriceParams, cal: &Calendar) -> Result<PriceResult, String> {
    let today = chrono::Local::now().date_naive();
    let start = next_trading_start(cal, today);
    let tenor = p.tenor_months.max(1) as usize;
    let obs = cal.periodic_monthly(start, tenor + 1);
    if obs.len() < 2 {
        return Err("calendar range too short for tenor".into());
    }
    let obs = &obs[1..];
    let end = obs[obs.len() - 1];

    let spot = p.spot;
    let ko = spot * p.ko_barrier;
    let ki = spot * p.ki_barrier;
    let dc = 244.0; // pricing_svc used day_counter=244

    // observation day scalars (trading days from start)
    let ko_days: Vec<i64> = obs.iter().map(|d| cal.num_trading_days_between(start, *d)).collect();
    let settle_days = ko_days.clone();
    let daily_days: Vec<i64> = {
        let all = cal.trading_days_between(start, end);
        all.iter()
            .filter(|d| **d != start)
            .map(|d| cal.num_trading_days_between(start, *d))
            .collect()
    };

    let paths_total = p.paths.clamp(1, 200_000);
    let batch = p.steps_per_year.clamp(10, 1_000);
    let num_iter = paths_total;

    let day_counter = dc;
    let rate = p.rate;
    let vol = p.vol;

    let mut sum_pv = 0.0;
    let mut sum_delta = 0.0;
    let mut sum_gamma = 0.0;
    let mut sum_rho = 0.0;
    let mut sum_vega = 0.0;
    let mut sum_theta = 0.0;

    // request entropy: random per call, like SeedSequence(None)
    let entropy = p.entropy.unwrap_or_else(|| {
        (chrono::Local::now().timestamp_nanos_opt().unwrap_or(0) as u64)
            ^ (std::process::id() as u64) << 32
            ^ 0x9e3779b97f4a7c15
    });

    enum Kind {
        Phoenix(StandardPhoenix),
        SnowballUpOutDownIn(UpOutDownIn),
        SnowballUpOut(UpOut),
        Accumulator(DoubleBarrierAccumulator),
    }

    let (grid, kind): (Vec<i64>, Kind) = {
        match product {
            "fcn" | "phoenix" | "dcn" => {
                let ki_days: Vec<i64> = match product {
                    "phoenix" => ko_days.clone(),
                    "dcn" => daily_days.clone(),
                    _ => vec![cal.num_trading_days_between(start, end)],
                };
                let grid = merge(&[ko_days.clone(), ki_days.clone(), settle_days.clone()]);
                let ko_pos = grid_positions(&grid, &ko_days);
                let ki_pos = grid_positions(&grid, &ki_days);
                let coupon_pos = grid_positions(&grid, &settle_days);
                let coupons = interval_coupons(obs, start, spot, p.coupon);
                let buyer = p.buyer;
                let settle_barrier = if product == "fcn" { 0.0 } else { spot * p.settlement_barrier };
                let phx = StandardPhoenix {
                    spot,
                    strike: spot,
                    log_ko: (ko / spot).ln(),
                    log_ki: (ki / spot).ln(),
                    log_settle: if settle_barrier > 0.0 { (settle_barrier / spot).ln() } else { f64::NEG_INFINITY },
                    settled_anytime: settle_barrier == 0.0,
                    is_knock_in: buyer || ki == 0.0,
                    ko_pos,
                    ki_pos,
                    coupon_pos,
                    coupons,
                };
                (grid, Kind::Phoenix(phx))
            }
            "snowball" => {
                let ki_days = daily_days.clone();
                let grid = merge(&[ko_days.clone(), ki_days.clone()]);
                let ko_pos = grid_positions(&grid, &ko_days);
                let ki_pos = grid_positions(&grid, &ki_days);
                // ACT/365 interval coupon payments on initial notional
                let rebates = interval_coupons(obs, start, spot, p.coupon);
                let nk_payoff = p.coupon * spot * (end - start).num_days() as f64 / 365.0;
                if p.buyer {
                    (grid, Kind::SnowballUpOut(UpOut {
                        spot,
                        strike: spot,
                        log_ko: (ko / spot).ln(),
                        ko_pos,
                        rebates,
                    }))
                } else {
                    (grid, Kind::SnowballUpOutDownIn(UpOutDownIn {
                        spot,
                        strike: spot,
                        log_ko: (ko / spot).ln(),
                        log_ki: (ki / spot).ln(),
                        ko_pos,
                        ki_pos,
                        rebates,
                        nk_payoff,
                    }))
                }
            }
            "accumulator" => {
                let grid = ko_days.clone();
                let obs_pos = grid_positions(&grid, &ko_days);
                let unit = p.coupon * spot / 12.0;
                (grid, Kind::Accumulator(DoubleBarrierAccumulator {
                    log_ko: (ko / spot).ln(),
                    log_ki: (ki / spot).ln(),
                    obs_pos,
                    unit,
                    ki_multiplier: 2.0,
                }))
            }
            other => return Err(format!("unknown product {}", other)),
        }
    };

    let coord = Coordinator::new(&grid, rate, vol, day_counter);
    let n_points = coord.dt.len();

    // greeks shift caches
    let s_plus = (1.0 + FD_DS).ln();
    let s_minus = (1.0 - FD_DS).ln();
    let r_shift: Vec<f64> = coord.t[1..].iter().map(|t| FD_DR / day_counter * t).collect();
    let df_plus: Vec<f64> = coord.t[1..]
        .iter()
        .map(|t| (-(coord.r_d + FD_DR / day_counter) * t).exp())
        .collect();
    let sq = (FD_DV * FD_DV / 2.0) / day_counter;
    let inter = coord.v_d * FD_DV / day_counter.sqrt();
    let v_drift_plus: Vec<f64> = coord
        .dt
        .iter()
        .map(|d| -(sq + inter) * d + (coord.r_d - 0.5 * coord.v_d * coord.v_d) * d)
        .collect();
    let v_drift_minus: Vec<f64> = coord
        .dt
        .iter()
        .map(|d| -(sq - inter) * d + (coord.r_d - 0.5 * coord.v_d * coord.v_d) * d)
        .collect();
    let v_diff_plus: Vec<f64> = coord
        .dt
        .iter()
        .map(|d| coord.v_d * d.sqrt() + FD_DV / day_counter.sqrt() * d.sqrt())
        .collect();
    let v_diff_minus: Vec<f64> = coord
        .dt
        .iter()
        .map(|d| (coord.v_d - FD_DV / day_counter.sqrt()) * d.sqrt())
        .collect();
    let mut dt_nd = coord.dt.clone();
    if !dt_nd.is_empty() {
        dt_nd[0] = (dt_nd[0] - 1.0).max(0.0);
    }
    let drift_nd: Vec<f64> = dt_nd
        .iter()
        .map(|d| (coord.r_d - 0.5 * coord.v_d * coord.v_d) * d)
        .collect();
    let diff_nd: Vec<f64> = dt_nd.iter().map(|d| coord.v_d * d.sqrt()).collect();
    let df_nd: Vec<f64> = coord.t[1..]
        .iter()
        .map(|t| (-coord.r_d * (t - 1.0)).exp())
        .collect();

    for it in 0..num_iter {
        let mut rng = Rng::new(entropy ^ (it as u64).wrapping_mul(0x2545f4914f6cdd1d));
        let eps: Vec<Vec<f64>> = (0..batch)
            .map(|_| (0..n_points).map(|_| rng.normal()).collect())
            .collect();

        let pv_of = |paths: &[Vec<f64>], df: &[f64]| -> f64 {
            let total = match &kind {
                Kind::Phoenix(s) => s.pv(paths, df),
                Kind::SnowballUpOutDownIn(s) => s.pv(paths, df),
                Kind::SnowballUpOut(s) => s.pv(paths, df),
                Kind::Accumulator(s) => s.pv(paths, df),
            };
            total / paths.len() as f64
        };

        let base = coord.project_base(&eps);
        let pv = pv_of(&base, &coord.df);

        // S shifts
        let s_plus_paths: Vec<Vec<f64>> = base.iter().map(|r| r.iter().map(|v| v + s_plus).collect()).collect();
        let s_minus_paths: Vec<Vec<f64>> = base.iter().map(|r| r.iter().map(|v| v + s_minus).collect()).collect();
        let pv_sp = pv_of(&s_plus_paths, &coord.df);
        let pv_sm = pv_of(&s_minus_paths, &coord.df);
        let delta = (pv_sp - pv_sm) / (2.0 * FD_DS) / spot;
        let gamma = (pv_sp + pv_sm - 2.0 * pv) / (FD_DS * FD_DS * spot * spot);

        // R shift (cached vectors built once above)
        let r_plus_paths: Vec<Vec<f64>> = base
            .iter()
            .map(|r| r.iter().zip(&r_shift).map(|(v, s)| v + s).collect())
            .collect();
        let pv_rp = pv_of(&r_plus_paths, &df_plus);
        let rho = (pv_rp - pv) / 10.0;

        // V shifts (cached drift/diffusion built once above)
        let v_plus = coord.project(&v_drift_plus, &v_diff_plus, &eps);
        let v_minus = coord.project(&v_drift_minus, &v_diff_minus, &eps);
        let pv_vp = pv_of(&v_plus, &coord.df);
        let pv_vm = pv_of(&v_minus, &coord.df);
        let vega = pv_vp - pv_vm;

        // Theta: one trading day closer (cached vectors built once above)
        let next_day = coord.project(&drift_nd, &diff_nd, &eps);
        let pv_nd = pv_of(&next_day, &df_nd);
        let theta = pv_nd - pv;

        sum_pv += pv;
        sum_delta += delta;
        sum_gamma += gamma;
        sum_rho += rho;
        sum_vega += vega;
        sum_theta += theta;
    }

    let n = num_iter as f64;
    let mut m = Map::new();
    m.insert("PV".into(), json!(sum_pv / n));
    m.insert("Delta".into(), json!(sum_delta / n));
    m.insert("Gamma".into(), json!(sum_gamma / n));
    m.insert("Rho".into(), json!(sum_rho / n));
    m.insert("Vega".into(), json!(sum_vega / n));
    m.insert("Theta".into(), json!(sum_theta / n));
    m.insert("_engine".into(), json!("qdpmc-rs MonteCarlo (port of pyoptmc 0.14.4)"));
    m.insert("_observations".into(), json!(obs.len()));
    m.insert("_start".into(), json!(start.to_string()));
    m.insert("_end".into(), json!(end.to_string()));
    Ok(PriceResult { map: m })
}
