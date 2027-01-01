//! Gives the Windows program its icon, version and manifest. `app.res` is
//! ready-made, so no resource compiler is needed.

fn main() {
    println!("cargo:rerun-if-changed=assets/windows/app.res");
    let is = |name: &str, value: &str| std::env::var(name).is_ok_and(|v| v == value);
    if is("CARGO_CFG_TARGET_OS", "windows") {
        let root = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
        // The other compiler's linker takes the same thing as an object.
        let file = if is("CARGO_CFG_TARGET_ENV", "msvc") { "app.res" } else { "app.o" };
        let path = std::path::Path::new(&root).join("assets").join("windows").join(file);
        if path.exists() {
            println!("cargo:rustc-link-arg-bins={}", path.display());
        }
        if is("CARGO_CFG_TARGET_ENV", "msvc") {
            // The manifest is in app.res already.
            println!("cargo:rustc-link-arg-bins=/MANIFEST:NO");
        }
    }
}
