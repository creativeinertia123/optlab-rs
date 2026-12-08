//! Internal vs external finite-difference check for the greeks.
use optlab::calendar::Calendar;
use optlab::pricing::{price, PriceParams};

fn run(product: &str, vol: f64, entropy: u64) -> f64 {
    let cal = Calendar::load_embedded();
    let p = PriceParams { vol, entropy: Some(entropy), paths: 25_000, ..Default::default() };
    let r = price(product, &p, &cal).unwrap();
    r.map["PV"].as_f64().unwrap()
}

fn main() {
    let product = std::env::args().nth(1).unwrap_or_else(|| "fcn".into());
    let e = 42u64;
    let pv = run(&product, 0.20, e);
    let vp = run(&product, 0.205, e);
    let vm = run(&product, 0.195, e);
    println!("PV(0.200)={:.4}  PV(0.205)={:.4}  PV(0.195)={:.4}", pv, vp, vm);
    println!("external vega (0.01 span) = {:.4}", vp - vm);

    // now the internal greeks at same seed
    let cal = Calendar::load_embedded();
    let p = PriceParams { vol: 0.20, entropy: Some(e), paths: 25_000, ..Default::default() };
    let r = price(&product, &p, &cal).unwrap();
    println!("internal Vega = {:.4}", r.map["Vega"].as_f64().unwrap());
}
