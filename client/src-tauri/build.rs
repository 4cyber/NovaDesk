fn main() {
    // Release version (the CI writes it into tauri.conf.json): the host tells viewers
    println!("cargo:rerun-if-changed=tauri.conf.json");
    let conf: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string("tauri.conf.json").expect("tauri.conf.json")).expect("tauri.conf.json valido");
    println!("cargo:rustc-env=NOVADESK_VERSION={}", conf["version"].as_str().unwrap_or("0.0.0"));
    tauri_build::build()
}
