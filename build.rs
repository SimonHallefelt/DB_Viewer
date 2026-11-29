//! Build script: for Windows, embed the application icon and the version
//! information in the .exe files (shown by Explorer and in the file's
//! properties). It uses the resource compiler of MinGW-w64 (`windres`, see
//! packaging/windows/Containerfile) and only the standard library. Builds
//! for other systems are not affected.

use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=images/app_icon.ico");
    println!("cargo:rerun-if-env-changed=WINDRES");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("gnu") {
        println!("cargo:warning=The icon is only embedded in Windows builds made with MinGW-w64.");
        return;
    }
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("set by cargo"));
    let out = PathBuf::from(env::var("OUT_DIR").expect("set by cargo"));
    let icon = manifest.join("images").join("app_icon.ico");
    let version = env::var("CARGO_PKG_VERSION").expect("set by cargo");
    // The numeric version: major, minor, patch and 0.
    let numbers: Vec<u16> = version.split(['.', '-', '+']).take(3).map(|n| n.parse().unwrap_or(0)).collect();
    let (major, minor, patch) = (numbers.first().copied().unwrap_or(0), numbers.get(1).copied().unwrap_or(0), numbers.get(2).copied().unwrap_or(0));
    // The terminal program (feature "console") names itself as such.
    let (description, file_name) = if env::var_os("CARGO_FEATURE_CONSOLE").is_some() {
        ("DB Viewer (command line)", "db_viewer-cli.exe")
    } else {
        ("DB Viewer", "db_viewer.exe")
    };

    let rc = format!(
        r#"#include <winver.h>
1 ICON "{icon}"
1 VERSIONINFO
FILEVERSION {major},{minor},{patch},0
PRODUCTVERSION {major},{minor},{patch},0
FILEOS VOS_NT_WINDOWS32
FILETYPE VFT_APP
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "FileDescription", "{description}"
      VALUE "ProductName", "DB Viewer"
      VALUE "FileVersion", "{version}"
      VALUE "ProductVersion", "{version}"
      VALUE "LegalCopyright", "MIT License"
      VALUE "OriginalFilename", "{file_name}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x0409, 1200
  END
END
"#,
        // Forward slashes work for windres on every build system.
        icon = icon.display().to_string().replace('\\', "/"),
    );
    let rc_file = out.join("db_viewer.rc");
    std::fs::write(&rc_file, rc).expect("the resource script can be written");

    let object = out.join("db_viewer_resources.o");
    let windres = env::var("WINDRES").unwrap_or_else(|_| "x86_64-w64-mingw32-windres".to_owned());
    let status = Command::new(&windres)
        .arg("--input")
        .arg(&rc_file)
        .arg("--output")
        .arg(&object)
        .arg("--output-format=coff")
        .status()
        .unwrap_or_else(|e| panic!("could not start {windres} (the resource compiler of MinGW-w64): {e}"));
    assert!(status.success(), "{windres} failed to compile the resources");
    // Only the programs get the resources (not the test programs).
    println!("cargo:rustc-link-arg-bins={}", object.display());
}
