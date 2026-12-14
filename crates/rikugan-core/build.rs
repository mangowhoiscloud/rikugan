use std::fs;

fn main() {
    // The existing native bundle namespace also owns the legacy Keychain entries.
    // Read its declaration as text, never execute the native build.
    let manifest = "../../native/build.sh";
    println!("cargo:rerun-if-changed={manifest}");
    let native = fs::read_to_string(manifest).expect("missing native bundle declarations");
    let namespace = native
        .lines()
        .find(|line| line.trim_start().starts_with("build_app \"RikuganHUD\""))
        .and_then(|line| line.split('"').nth(5))
        .and_then(|id| id.strip_suffix(".hud"))
        .filter(|prefix| prefix.ends_with(".rikugan"))
        .expect("missing RikuganHUD bundle identifier");
    println!("cargo:rustc-env=RIKUGAN_KEYCHAIN_SERVICE={namespace}");
}
