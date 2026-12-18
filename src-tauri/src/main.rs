#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use adb_manager_core::server::{self, Config};

fn main() {
    // The whole core (ADB client + HTTP/WS daemon + embedded UI) runs in-process
    // on an ephemeral loopback port; the webview simply loads that URL.
    let running = match server::run_in_background(Config::ephemeral()) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("failed to start adb-manager core: {e}");
            std::process::exit(1);
        }
    };
    let url = format!("http://{}/", running.addr);

    tauri::Builder::default()
        .setup(move |app| {
            let parsed: tauri::Url = url.parse().expect("core url");
            tauri::WebviewWindowBuilder::new(app, "main", tauri::WebviewUrl::External(parsed))
                .title("ADB Manager")
                .inner_size(1200.0, 800.0)
                .min_inner_size(920.0, 620.0)
                .build()?;
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running ADB Manager");
}
