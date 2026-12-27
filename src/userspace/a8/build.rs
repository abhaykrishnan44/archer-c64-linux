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
    if let Ok(d) = std::env::var("A8_LIBS") {
        println!("cargo:rustc-link-search=native={d}")
    }
    println!("cargo:rustc-link-lib=static=a8c");
}
