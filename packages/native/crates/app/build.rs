//! Windows executable resources: icon and version info. GPUI embeds the manifest,
//! and a second one fails to link.
//!
//! The resource compiler needs the Windows SDK (`rc.exe`) or MinGW
//! (`windres`). A machine without either still builds the app, just without
//! resources, so a failed compile is a warning here, never an error.

fn main() {
    embed();
}

#[cfg(windows)]
fn embed() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    embed_windows();
}

#[cfg(not(windows))]
fn embed() {}

#[cfg(windows)]
fn embed_windows() {
    let manifest_dir = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let four = version_four(&version);

    let mut resource = winresource::WindowsResource::new();
    resource.set("ProductName", "BanyanCode Native");
    resource.set("FileDescription", "BanyanCode Native (preview)");
    resource.set("OriginalFilename", "banyancode-desktop.exe");
    resource.set("CompanyName", "BanyanCode");
    resource.set("InternalName", "banyancode-desktop");
    resource.set("FileVersion", &four);
    resource.set("ProductVersion", &four);
    let encoded = encode_version(&four);
    resource.set_version_info(winresource::VersionInfo::FILEVERSION, encoded);
    resource.set_version_info(winresource::VersionInfo::PRODUCTVERSION, encoded);

    // The Electron app icon file is the canonical icon in this repository.
    // A sparse checkout may not carry it, so a missing file only loses the icon.
    let icon = manifest_dir.join("../../../desktop/icons/prod/icon.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    if icon.is_file() {
        resource.set_icon(&icon.to_string_lossy());
    } else {
        println!("cargo:warning=banyancode-desktop: icon not found at {}; building without an icon", icon.display());
    }

    if let Err(error) = resource.compile() {
        println!(
            "cargo:warning=banyancode-desktop: skipping Windows resources ({error}); \
             install the Windows SDK (rc.exe) or MinGW windres to embed them"
        );
    }
}

/// `0.1.0` padded to the four numeric parts a version resource holds.
#[cfg(windows)]
fn version_four(version: &str) -> String {
    let mut parts: Vec<u64> = version
        .split(|c: char| !c.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .take(4)
        .map(|part| part.parse().unwrap_or(0))
        .collect();
    while parts.len() < 4 {
        parts.push(0);
    }
    parts.iter().map(|part| part.to_string()).collect::<Vec<String>>().join(".")
}

#[cfg(windows)]
fn encode_version(four: &str) -> u64 {
    let mut encoded: u64 = 0;
    for part in four.split('.') {
        encoded = (encoded << 16) | (part.parse::<u64>().unwrap_or(0) & 0xffff);
    }
    encoded
}
