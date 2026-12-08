#[tokio::main]
async fn main() {
    let url = "https://futsseapi.eastmoney.com/list/variety/SHFEOPTION/1?cb=aaa_callback&orderBy=zdf&sort=desc&pageSize=200000&pageIndex=0&callbackName=aaa_callback&blockName=callback&_=1673576240696";
    // variant 1: http1 only
    let c1 = reqwest::Client::builder().http1_only().timeout(std::time::Duration::from_secs(20)).build().unwrap();
    let t1 = c1.get(url).header("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/126.0").header("Referer", "https://quote.eastmoney.com/").send().await.unwrap().text().await.unwrap();
    println!("http1_only: {} bytes head={:?}", t1.len(), &t1[..t1.len().min(80)]);
    // variant 2: with full accept headers
    let c2 = reqwest::Client::builder().timeout(std::time::Duration::from_secs(20)).build().unwrap();
    let t2 = c2.get(url)
        .header("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36")
        .header("Referer", "https://quote.eastmoney.com/")
        .header("Accept", "*/*")
        .header("Accept-Language", "zh-CN,zh;q=0.9")
        .header("Origin", "https://quote.eastmoney.com")
        .send().await.unwrap().text().await.unwrap();
    println!("full headers: {} bytes head={:?}", t2.len(), &t2[..t2.len().min(80)]);
}
