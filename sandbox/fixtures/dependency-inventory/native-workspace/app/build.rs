//! The build script of the fixture.
//!
//! It leaves a marker behind, so that a reader can tell whether a build
//! script ran: the golden script removes the marker before it resolves and
//! refuses a golden whose resolution left one behind.

fn main() {
    let marker = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("build-script-ran")
        .join(env!("CARGO_PKG_NAME"));
    std::fs::create_dir_all(marker.parent().expect("the marker has a parent"))
        .expect("the marker directory can be created");
    std::fs::write(&marker, "the build script of the fixture ran").expect("the marker can be written");
    println!("cargo::warning=the build script of the native fixture ran");
}
