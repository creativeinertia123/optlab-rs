//! Trading calendar — Rust-native port of shawn666liu/tradecalendar-rs
//! (https://github.com/shawn666liu/tradecalendar-rs).
//!
//! The upstream crate carries odbc-api/sqlx/clickhouse for database backends;
//! this port keeps the calendar engine semantics (tday_shift 19:30, session
//! windows, fail-safe working-day fallback) and loads the same calendar data,
//! with zero native dependencies.

use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, NaiveTime};
use serde_json::{json, Map, Value};

#[derive(Clone, Debug)]
pub struct TradingDay {
    pub date: NaiveDate,
    pub morning: bool,
    pub trading: bool,
    pub night: bool,
    pub next: NaiveDate,
}

pub struct Calendar {
    full: Vec<TradingDay>,
    trading: Vec<TradingDay>,
}

/// TradingCheckConfig defaults from upstream.
const TDAY_SHIFT: NaiveTime = NaiveTime::from_hms_opt(19, 30, 0).unwrap();
const NIGHT_BEGIN: NaiveTime = NaiveTime::from_hms_opt(20, 30, 0).unwrap();
const NIGHT_END: NaiveTime = NaiveTime::from_hms_opt(2, 31, 0).unwrap();
const DAY_BEGIN: NaiveTime = NaiveTime::from_hms_opt(8, 30, 0).unwrap();
const DAY_END: NaiveTime = NaiveTime::from_hms_opt(15, 30, 0).unwrap();

fn is_working_day(d: NaiveDate) -> bool {
    let wd = d.weekday();
    wd != chrono::Weekday::Sat && wd != chrono::Weekday::Sun && !(d.month() == 1 && d.day() == 1)
}

fn next_working_day(from: NaiveDate, num: usize) -> NaiveDate {
    let mut d = from;
    let mut n = num;
    while n > 0 {
        d += Duration::days(1);
        if is_working_day(d) {
            n -= 1;
        }
    }
    d
}

fn prev_working_day(from: NaiveDate, num: usize) -> NaiveDate {
    let mut d = from;
    let mut n = num;
    while n > 0 {
        d -= Duration::days(1);
        if is_working_day(d) {
            n -= 1;
        }
    }
    d
}

fn parse_csv(data: &str) -> Vec<TradingDay> {
    let mut out = Vec::new();
    for (i, line) in data.lines().enumerate() {
        if i == 0 || line.trim().is_empty() {
            continue;
        }
        let f: Vec<&str> = line.split(',').collect();
        if f.len() < 5 {
            continue;
        }
        let date = match NaiveDate::parse_from_str(f[0], "%Y-%m-%d") {
            Ok(d) => d,
            Err(_) => continue,
        };
        let next = NaiveDate::parse_from_str(f[4], "%Y-%m-%d").unwrap_or(date);
        out.push(TradingDay {
            date,
            morning: f[1] == "true",
            trading: f[2] == "true",
            night: f[3] == "true",
            next,
        });
    }
    out
}

impl Calendar {
    pub fn load_embedded() -> Calendar {
        // Per-year files, each with its own header row (skipped by parse_csv).
        // 2023+ covers every live query: the engine only ever looks back one
        // trading day and forward across the pricing tenor.
        let data = concat!(
            include_str!("../data/cal_2023.csv"),
            include_str!("../data/cal_2024.csv"),
            include_str!("../data/cal_2025.csv"),
            include_str!("../data/cal_2026.csv"),
            include_str!("../data/cal_2027.csv"),
        );
        let full = parse_csv(data);
        let trading = full.iter().filter(|t| t.trading).cloned().collect();
        Calendar { full, trading }
    }

    pub fn clone_for_pricing(&self) -> Calendar {
        Calendar {
            full: self.full.clone(),
            trading: self.trading.clone(),
        }
    }

    /// Binary search mirroring upstream `search_days`: returns
    /// (left_index, mid_index, right_index) with -1 for invalid.
    fn search_days(list: &[TradingDay], day: NaiveDate) -> (isize, isize, isize) {
        if list.is_empty() {
            return (-1, -1, -1);
        }
        let mut found = false;
        let mut first = 0usize;
        let mut len = list.len();
        while len > 0 {
            let half = len >> 1;
            let mid = first + half;
            match list[mid].date.cmp(&day) {
                std::cmp::Ordering::Less => {
                    first = mid + 1;
                    len -= half + 1;
                }
                std::cmp::Ordering::Equal => {
                    len = half;
                    found = true;
                }
                _ => len = half,
            }
        }
        let mid = first as isize;
        let left = mid - 1;
        let mut right = -1isize;
        if found {
            if mid < list.len() as isize - 1 {
                right = mid + 1;
            }
        } else {
            if mid < list.len() as isize {
                right = mid;
            }
        }
        (left, if found { mid } else { -1 }, right)
    }

    pub fn min_date(&self) -> Option<NaiveDate> {
        self.full.first().map(|t| t.date)
    }
    pub fn max_date(&self) -> Option<NaiveDate> {
        self.full.last().map(|t| t.date)
    }

    pub fn is_trading_day(&self, day: NaiveDate) -> bool {
        let (_, mid, _) = Self::search_days(&self.full, day);
        if mid >= 0 {
            return self.full[mid as usize].trading;
        }
        // out of range: fail-safe working-day semantics (upstream fail_safe)
        is_working_day(day)
    }

    pub fn date_detail(&self, day: NaiveDate) -> Option<&TradingDay> {
        let (_, mid, _) = Self::search_days(&self.full, day);
        if mid >= 0 {
            Some(&self.full[mid as usize])
        } else {
            None
        }
    }

    fn next_trading_day(&self, day: NaiveDate, num: usize) -> Option<NaiveDate> {
        let (_, _, right) = Self::search_days(&self.trading, day);
        if right >= 0 {
            let index = right as usize + num - 1;
            if index < self.trading.len() {
                return Some(self.trading[index].date);
            }
        }
        None
    }

    fn prev_trading_day(&self, day: NaiveDate, num: usize) -> Option<NaiveDate> {
        let (left, _, _) = Self::search_days(&self.trading, day);
        if left >= 0 {
            let index = left + 1 - num as isize;
            if index >= 0 {
                return Some(self.trading[index as usize].date);
            }
        }
        None
    }

    /// Trading days in [start, end] inclusive of both ends if trading.
    pub fn trading_days_between(&self, start: NaiveDate, end: NaiveDate) -> Vec<NaiveDate> {
        let mut out = Vec::new();
        let mut d = start;
        while d <= end {
            if self.is_trading_day(d) {
                out.push(d);
            }
            d += Duration::days(1);
        }
        out
    }

    /// Upstream get_trading_days_count: count of trading days from start to
    /// end inclusive (clamped to range).
    pub fn trading_days_count(&self, start: NaiveDate, end: NaiveDate) -> usize {
        if start > end {
            return 0;
        }
        let (_, mid_s, right_s) = Self::search_days(&self.trading, start);
        let start_index = if mid_s >= 0 { mid_s } else { right_s };
        if start_index < 0 {
            return 0;
        }
        let (left_e, mid_e, _) = Self::search_days(&self.trading, end);
        let end_index = if mid_e >= 0 { mid_e } else { left_e };
        if end_index < 0 {
            return 0;
        }
        (end_index - start_index + 1).max(0) as usize
    }

    /// pyoptmc num_trading_days_between(start, end, count_end=true)
    pub fn num_trading_days_between(&self, start: NaiveDate, end: NaiveDate) -> i64 {
        if start == end {
            return 0;
        }
        self.trading_days_count(start, end) as i64 - 1
    }

    /// pyoptmc periodic(start, "1M", count, "next"): monthly trading dates,
    /// rolling to the next trading day when a date is closed, deduped.
    pub fn periodic_monthly(&self, start: NaiveDate, count: usize) -> Vec<NaiveDate> {
        let mut res = vec![start];
        let mut date = start;
        let mut i = 1;
        while i < count {
            // same day next month, clamped to month end
            let (y, m) = if date.month() == 12 {
                (date.year() + 1, 1)
            } else {
                (date.year(), date.month() + 1)
            };
            let last_day = {
                let nd = NaiveDate::from_ymd_opt(y, m + 1, 1)
                    .unwrap_or_else(|| NaiveDate::from_ymd_opt(y + 1, 1, 1).unwrap())
                    - Duration::days(1);
                nd.day()
            };
            let day = date.day().min(last_day);
            let mut cand = NaiveDate::from_ymd_opt(y, m, day).unwrap_or(start);
            // restore original day-of-month when possible, like pyoptmc
            if let Some(d2) = NaiveDate::from_ymd_opt(y, m, start.day()) {
                if d2.month() == m {
                    cand = d2;
                }
            }
            let o = if self.is_trading_day(cand) {
                cand
            } else {
                self.offset_trading(cand, 1)
            };
            if !res.contains(&o) {
                res.push(o);
            }
            date = o;
            i += 1;
        }
        res
    }

    fn offset_trading(&self, date: NaiveDate, n: i64) -> NaiveDate {
        let mut d = date;
        let mut count = 0i64;
        while count < n.abs() {
            d += Duration::days(if n > 0 { 1 } else { -1 });
            if self.is_trading_day(d) {
                count += 1;
            }
        }
        d
    }

    fn check_is_trading_now(time: NaiveTime, tday: &TradingDay) -> bool {
        if time >= NIGHT_BEGIN {
            return tday.night;
        }
        if time <= NIGHT_END {
            return tday.morning;
        }
        if time >= DAY_BEGIN && time <= DAY_END {
            return tday.trading;
        }
        false
    }

    /// Fail-safe Tradingday for out-of-range dates (upstream
    /// fail_safe_tradingday).
    fn fail_safe_tradingday(&self, input: NaiveDate) -> TradingDay {
        let weekday = input.weekday();
        let trading = is_working_day(input);
        let night = trading;
        let mut morning = trading;
        if weekday == chrono::Weekday::Sat {
            morning = true;
        } else if weekday == chrono::Weekday::Mon {
            morning = false;
        }
        if morning {
            let first_day = NaiveDate::from_ymd_opt(input.year(), 1, 1).unwrap();
            let mut theday = input - Duration::days(1);
            let mut has_working = false;
            while theday > first_day {
                if is_working_day(theday) {
                    has_working = true;
                    break;
                }
                theday -= Duration::days(1);
            }
            if !has_working {
                morning = false;
            }
        }
        TradingDay {
            date: input,
            morning,
            trading,
            night,
            next: next_working_day(input, 1),
        }
    }

    /// Full session status payload, mirroring calendar_svc.session_status().
    pub fn session_status(&self, now: DateTime<Local>) -> Value {
        let today = now.date_naive();
        let time = now.time();

        let (calendar, engine_error): (TradingDay, Option<String>) =
            match self.date_detail(today) {
                Some(t) => (t.clone(), None),
                None => {
                    let (min_d, max_d) = (self.min_date(), self.max_date());
                    let msg = match (min_d, max_d) {
                        (Some(min_d), Some(max_d)) => {
                            if today > min_d && today < max_d {
                                format!(
                                    "TradeCalendar: full_days_list ({} ~ {}), missing data {}",
                                    min_d, max_d, today
                                )
                            } else {
                                format!(
                                    "TradeCalendar: full_days_list ({} ~ {}), out of range for {}",
                                    min_d, max_d, today
                                )
                            }
                        }
                        _ => "TradeCalendar: calendar empty".to_string(),
                    };
                    (self.fail_safe_tradingday(today), Some(msg))
                }
            };

        let current_tday = if calendar.trading {
            if calendar.night && time >= TDAY_SHIFT {
                calendar.next
            } else {
                calendar.date
            }
        } else {
            calendar.next
        };

        let prev_t = self
            .prev_trading_day(current_tday, 1)
            .unwrap_or_else(|| prev_working_day(current_tday, 1));
        let next_calc = self.next_trading_day(current_tday, 1);
        let next_t = next_calc.unwrap_or_else(|| next_working_day(current_tday, 1));
        let err = match (engine_error, next_calc) {
            (Some(e), _) => Some(e),
            (None, None) => Some(format!(
                "out of range ({:?} ~ {:?}), when get next for {}. calendar needs update",
                self.min_date(),
                self.max_date(),
                current_tday
            )),
            (None, Some(_)) => None,
        };

        let is_trading_now = Self::check_is_trading_now(time, &calendar);
        let detail_date = calendar.date;

        let mut m = Map::new();
        m.insert("now".into(), json!(now.format("%Y-%m-%d %H:%M:%S").to_string()));
        m.insert("date".into(), json!(today.to_string()));
        m.insert("is_trading_day".into(), json!(calendar.trading));
        m.insert("is_trading_now".into(), json!(is_trading_now));
        m.insert("trading_day".into(), json!(current_tday.to_string()));
        m.insert("prev_trading_day".into(), json!(prev_t.to_string()));
        m.insert("next_trading_day".into(), json!(next_t.to_string()));
        m.insert("morning_session".into(), json!(calendar.morning));
        m.insert("day_session".into(), json!(calendar.trading));
        m.insert("night_session".into(), json!(calendar.night));
        m.insert(
            "calendar_min".into(),
            json!(self.min_date().map(|d| d.to_string())),
        );
        m.insert(
            "calendar_max".into(),
            json!(self.max_date().map(|d| d.to_string())),
        );
        m.insert("engine_error".into(), json!(err));
        // keep detail_date used to avoid any doubt about which day was resolved
        let _ = detail_date;
        Value::Object(m)
    }
}
