//! Runs the fake adb server for UI demos: `cargo run --example fake_adb -- 15037`

#[tokio::main]
async fn main() {
    let port: u16 = std::env::args()
        .nth(1)
        .and_then(|p| p.parse().ok())
        .unwrap_or(15037);
    if let Err(e) = adb_manager_core::testkit::serve_forever(port).await {
        eprintln!("fake adb failed: {e}");
        std::process::exit(1);
    }
}
