//! Google's secret for the sign-in of the desktop app: from UGOT_GOOGLE_SECRET, or from the file .env.google next to Cargo.lock,
//! which is not in git. Without one the app builds all the same, and Gmail asks for an app password.
fn main() {
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../.env.google");
    println!("cargo:rerun-if-env-changed=UGOT_GOOGLE_SECRET");
    println!("cargo:rerun-if-changed={file}");
    let given = std::env::var("UGOT_GOOGLE_SECRET").ok().filter(|s| !s.trim().is_empty());
    let secret = given.or_else(|| std::fs::read_to_string(file).ok()).unwrap_or_default();
    println!("cargo:rustc-env=UGOT_GOOGLE_SECRET={}", secret.trim());
}
