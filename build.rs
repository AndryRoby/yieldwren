// Puts the icon, VERSIONINFO and the manifest into yieldwren.exe.
// No rc.exe and no crates: src/resfile.rs writes a .res file and the MSVC linker takes it as an input file.
// The company name comes from `authors` in Cargo.toml. The test process yieldwren-testload.exe gets no resources.
use std::path::PathBuf;

#[allow(dead_code)]
#[path = "src/resfile.rs"]
mod resfile;

fn main() {
    for file in ["build.rs", "src/resfile.rs", "assets/yieldwren.ico", "assets/yieldwren.manifest"] {
        println!("cargo:rerun-if-changed={file}");
    }
    let env = |name: &str| std::env::var(name).unwrap_or_default();
    if env("CARGO_CFG_TARGET_OS") != "windows" {
        return;
    }
    if env("CARGO_CFG_TARGET_ENV") != "msvc" {
        println!("cargo:warning=yieldwren: resources (icon, version, manifest) need the MSVC linker; the exe is built without them");
        return;
    }
    let root = PathBuf::from(env("CARGO_MANIFEST_DIR"));
    let out = PathBuf::from(env("OUT_DIR"));
    let ico = std::fs::read(root.join("assets").join("yieldwren.ico")).unwrap_or_else(|e| panic!("cannot read assets/yieldwren.ico: {e}"));
    let manifest =
        std::fs::read_to_string(root.join("assets").join("yieldwren.manifest")).unwrap_or_else(|e| panic!("cannot read assets/yieldwren.manifest: {e}"));
    let version_text = env("CARGO_PKG_VERSION");
    let version = resfile::parse_version(&version_text).unwrap_or_else(|| panic!("the package version {version_text} is not a.b.c"));
    let company = env("CARGO_PKG_AUTHORS");
    if company.is_empty() {
        panic!("Cargo.toml needs `authors`: it is the company name in VERSIONINFO");
    }
    let copyright = format!("Copyright (c) 2026 {company}");
    let (bin, file) = ("yieldwren", "yieldwren.exe");
    let strings = resfile::VersionStrings {
        company: &company,
        description: "yieldwren: you first, background work when you step away",
        internal_name: bin,
        original_filename: file,
        product_name: "yieldwren",
        version: &version_text,
        copyright: &copyright,
    };
    let res = resfile::build_res(&ico, &manifest, version, &strings).unwrap_or_else(|e| panic!("cannot build the resources of {file}: {e}"));
    let path = out.join(format!("{bin}.res"));
    std::fs::write(&path, res).unwrap_or_else(|e| panic!("cannot write {}: {e}", path.display()));
    println!("cargo:rustc-link-arg-bin={bin}={}", path.display());
    // no linker manifest and no side-by-side .exe.manifest: the RT_MANIFEST from the .res is the only one
    println!("cargo:rustc-link-arg-bins=/MANIFEST:NO");
    // reproducible link: the PE time stamp and the debug directory id become a hash of the content instead of the build time,
    // so the same sources give the same exe bytes in any folder
    println!("cargo:rustc-link-arg-bins=/Brepro");
}
