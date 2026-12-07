// Temporary test helper (not committed): resolves a 9-digit NovaDesk ID.
#[tokio::main]
async fn main() {
    let id = std::env::args().nth(1).unwrap();
    let t = std::time::Instant::now();
    println!("{:?} in {:?}", client_lib::internet::resolve_short_id(&id).await, t.elapsed());
}
