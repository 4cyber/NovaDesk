// Temporary test helper (not committed): runs only the Internet proxy and logs the path.
#[tokio::main]
async fn main() {
    let p = client_lib::internet::proxy().await.unwrap();
    println!("PROXY {} {}", p.port, p.token);
    let id = std::env::args().nth(1).unwrap_or_default();
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        if let Some(l) = client_lib::internet::link_info(&id) {
            println!("LINK direct={} rtt={}", l.direct, l.rtt_ms);
        }
    }
}
