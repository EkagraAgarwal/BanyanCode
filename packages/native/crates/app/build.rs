//! Windows executable resources: icon and version info. GPUI embeds the manifest,
//! and a second one fails to link.
//!
//! The resource compiler needs the Windows SDK (`rc.exe`) or MinGW
//! (`windres`). A machine without either still builds the app, just without
//! resources, so a failed compile is a warning here, never an error.

fn main() {
    println!("cargo:rerun-if-env-changed=BANYANCODE_VERSION");
    let release = std::env::var("BANYANCODE_VERSION").unwrap_or_default();
    let cargo = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let version = resolve_app_version(&release, &cargo);
    // The settings view reads CARGO_PKG_VERSION. Setting it here puts the
    // release version in the app without a second source for the display.
    println!("cargo:rustc-env=CARGO_PKG_VERSION={version}");
    println!("cargo:rustc-env=BANYANCODE_APP_VERSION={version}");
    embed(&version);
}

/// The full version text. A release build passes BANYANCODE_VERSION. A dev
/// build without it is marked as dev, so it cannot be mistaken for a release.
fn resolve_app_version(release: &str, cargo: &str) -> String {
    let release = release.trim().trim_start_matches(['v', 'V']);
    if !release.is_empty() {
        return release.to_string();
    }
    let cargo = cargo.trim().trim_start_matches(['v', 'V']);
    if cargo.is_empty() {
        return "0.1.0-dev".to_string();
    }
    if cargo.contains('-') {
        return cargo.to_string();
    }
    format!("{cargo}-dev")
}

/// The four numeric parts a Windows file version holds. Only the numeric core
/// before any `-` or `+` counts, so `26.12.9-dev.a976ec0` gives `26.12.9.0`.
fn file_version_parts(version: &str) -> [u16; 4] {
    let core = version.trim().trim_start_matches(['v', 'V']).split(['-', '+']).next().unwrap_or("");
    let mut parts = [0u16; 4];
    for (index, part) in core.split('.').take(4).enumerate() {
        let digits: String = part.chars().take_while(|c| c.is_ascii_digit()).collect();
        parts[index] = digits.parse::<u32>().unwrap_or(0).min(65_535) as u16;
    }
    parts
}

fn file_version(version: &str) -> String {
    file_version_parts(version).iter().map(|part| part.to_string()).collect::<Vec<String>>().join(".")
}

#[cfg(test)]
mod tests {
    use super::{file_version, file_version_parts, resolve_app_version};

    #[test]
    fn release_version_wins() {
        assert_eq!(resolve_app_version("26.12.9", "0.1.0"), "26.12.9");
        assert_eq!(resolve_app_version(" v26.12.9 ", "0.1.0"), "26.12.9");
    }

    #[test]
    fn dev_build_is_marked() {
        assert_eq!(resolve_app_version("", "0.1.0"), "0.1.0-dev");
        assert_eq!(resolve_app_version("  ", ""), "0.1.0-dev");
        assert_eq!(resolve_app_version("", "1.2.3-beta.1"), "1.2.3-beta.1");
    }

    #[test]
    fn file_version_uses_the_numeric_core() {
        assert_eq!(file_version("26.12.9"), "26.12.9.0");
        assert_eq!(file_version("26.12.9-dev.a976ec0"), "26.12.9.0");
        assert_eq!(file_version("v26.12.9-rc.1+build"), "26.12.9.0");
        assert_eq!(file_version_parts("1.2"), [1, 2, 0, 0]);
        assert_eq!(file_version_parts("1.2.3.4.5"), [1, 2, 3, 4]);
        assert_eq!(file_version_parts("70000.1.2"), [65_535, 1, 2, 0]);
        assert_eq!(file_version_parts(""), [0, 0, 0, 0]);
    }
}

#[cfg(windows)]
fn embed(version: &str) {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    embed_windows(version);
}

#[cfg(not(windows))]
fn embed(_version: &str) {}

#[cfg(windows)]
fn embed_windows(version: &str) {
    let manifest_dir = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    let four = file_version(version);

    let mut resource = winresource::WindowsResource::new();
    resource.set("ProductName", "BanyanCode Native");
    resource.set("FileDescription", "BanyanCode Native (preview)");
    resource.set("OriginalFilename", "banyancode-desktop.exe");
    resource.set("CompanyName", "BanyanCode");
    resource.set("InternalName", "banyancode-desktop");
    resource.set("FileVersion", &four);
    resource.set("ProductVersion", version);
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

#[cfg(windows)]
fn encode_version(four: &str) -> u64 {
    let mut encoded: u64 = 0;
    for part in four.split('.') {
        encoded = (encoded << 16) | (part.parse::<u64>().unwrap_or(0) & 0xffff);
    }
    encoded
}
