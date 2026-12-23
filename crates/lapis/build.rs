use std::{env, fs, path::Path};

/// Generates the functions for the interface texts, and embeds the icon and the
/// version information shown by the system.
fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    lapis_text::generate::generate("zh-CN");
    println!("cargo::rerun-if-changed=assets/lapis.ico");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let of = |name: &str| env::var(name).expect("cargo sets this for build scripts");
    let icon = Path::new(&of("CARGO_MANIFEST_DIR")).join("assets/lapis.ico");
    let icon = icon.display().to_string().replace('\\', "/");
    let version = of("CARGO_PKG_VERSION");
    let numbers = ["MAJOR", "MINOR", "PATCH"].map(|part| of(&format!("CARGO_PKG_VERSION_{part}")));
    let numbers = numbers.join(",");
    // gpui loads its window icon from resource 1. FILEOS 0x40004 and FILETYPE 1
    // mean a Windows application; 0x409 and 1200 mean US English and Unicode.
    let script = format!(
        r#"1 ICON "{icon}"
1 VERSIONINFO
FILEVERSION {numbers},0
PRODUCTVERSION {numbers},0
FILEOS 0x40004
FILETYPE 1
{{
  BLOCK "StringFileInfo"
  {{
    BLOCK "040904b0"
    {{
      VALUE "CompanyName", "FYWinds"
      VALUE "FileDescription", "lapis"
      VALUE "ProductName", "lapis"
      VALUE "InternalName", "lapis"
      VALUE "OriginalFilename", "lapis.exe"
      VALUE "FileVersion", "{version}"
      VALUE "ProductVersion", "{version}"
      VALUE "LegalCopyright", "Copyright (c) 2026 FYWinds, GPL-3.0-or-later"
    }}
  }}
  BLOCK "VarFileInfo"
  {{
    VALUE "Translation", 0x409, 1200
  }}
}}
"#
    );
    let path = Path::new(&of("OUT_DIR")).join("lapis.rc");
    fs::write(&path, script).expect("cannot write to OUT_DIR");
    embed_resource::compile(&path, embed_resource::NONE)
        .manifest_required()
        .expect("the resource compiler of the Windows SDK failed");
}
