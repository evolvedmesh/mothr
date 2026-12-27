//! Embeds the web app `bun apps/web/build.ts` left in `assets/web`. Without one the crate still
//! builds, and the server says what is missing: most work on Mothr needs no web app.

use std::path::Path;

fn main() {
    let dir = Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("assets/web");
    println!("cargo::rerun-if-changed={}", dir.display());
    println!("cargo::rerun-if-env-changed=MOTHR_REQUIRE_WEB");
    let files = ["mothr.js.gz", "mothr.wasm.gz"].map(|n| dir.join(n));
    let code = if files.iter().all(|f| f.is_file()) {
        let [js, wasm] = files.map(|f| {
            println!("cargo::rerun-if-changed={}", f.display());
            format!("include_bytes!({:?})", f)
        });
        format!("Some(({js}, {wasm}))")
    } else {
        // Releases set it, so one can't ship without the web app.
        assert!(std::env::var_os("MOTHR_REQUIRE_WEB").is_none(), "no web app in {}: run `bun apps/web/build.ts`", dir.display());
        "None".to_string()
    };
    let out = Path::new(&std::env::var("OUT_DIR").unwrap()).join("web.rs");
    std::fs::write(out, format!("pub const EMBEDDED: Option<(&[u8], &[u8])> = {code};\n")).unwrap();
}
