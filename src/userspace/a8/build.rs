// SPDX-License-Identifier: GPL-2.0-or-later
//! Links the two C libraries when building for the router. Paths come from build.sh.
fn main() {
    for v in [
        "A8_LIBS",
        "A8_VERSION",
        "A8_BUILD_TIME",
        "A8_UPDATE_KEY",
        "A8_ROOTS",
    ] {
        println!("cargo:rerun-if-env-changed={v}")
    }
    println!("cargo:rerun-if-changed=../www");
    let out = std::env::var("OUT_DIR").expect("OUT_DIR");
    for name in ["index.html", "icon.svg", "app.js", "app.css"] {
        println!("cargo:rerun-if-changed=../www/{name}");
    }
    for name in ["app.js", "app.css"] {
        let src = format!("../www/{name}");
        let dst = format!("{out}/{name}.gz");
        let data = std::process::Command::new("gzip")
            .args(["-9nc", &src])
            .output()
            .expect("gzip failed")
            .stdout;
        std::fs::write(&dst, data).expect("write gz");
    }
    if let Ok(d) = std::env::var("A8_LIBS") {
        println!("cargo:rustc-link-search=native={d}")
    }
    println!("cargo:rustc-link-lib=static=a8c");
}
