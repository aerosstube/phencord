use std::process::Command;

fn main() {
    println!("cargo:rerun-if-env-changed=PHENCORD_BUILD_CHANNEL");
    println!("cargo:rerun-if-env-changed=PHENCORD_BUILD_COMMIT");

    let channel = std::env::var("PHENCORD_BUILD_CHANNEL")
        .ok()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| matches!(s.as_str(), "stable" | "beta" | "nightly"))
        .unwrap_or_else(|| "stable".to_owned());

    let commit = std::env::var("PHENCORD_BUILD_COMMIT")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty() && s.len() <= 40 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .or_else(|| {
            let out = Command::new("git")
                .args(["rev-parse", "--short=7", "HEAD"])
                .output()
                .ok()?;
            if !out.status.success() {
                return None;
            }
            let sha = String::from_utf8(out.stdout).ok()?.trim().to_owned();
            if !sha.is_empty() && sha.len() <= 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()) {
                Some(sha)
            } else {
                None
            }
        })
        .unwrap_or_default();

    println!("cargo:rustc-env=PHENCORD_BUILD_CHANNEL={channel}");
    println!("cargo:rustc-env=PHENCORD_BUILD_COMMIT={commit}");
}
