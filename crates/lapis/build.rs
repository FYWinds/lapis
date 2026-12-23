use std::{env, fs, path::Path};

/// Makes the functions of what is said, and gives the program its icon, and the name and the version the system shows.
fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    lapis_text::generate::generate("zh-CN");
    println!("cargo::rerun-if-changed=assets/lapis.ico");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let of = |name: &str| env::var(name).expect("cargo sets it for every build script");
    let icon = Path::new(&of("CARGO_MANIFEST_DIR")).join("assets/lapis.ico");
    let icon = icon.display().to_string().replace('\\', "/");
    let version = of("CARGO_PKG_VERSION");
    let numbers = ["MAJOR", "MINOR", "PATCH"].map(|part| of(&format!("CARGO_PKG_VERSION_{part}")));
    let numbers = numbers.join(",");
    // 1 is where gpui looks for the icon of its windows. 0x40004 and 1 say that
    // this is a program for Windows; 0x409 and 1200 that the texts are Unicode.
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
    fs::write(&path, script).expect("the folder of the build can be written to");
    embed_resource::compile(&path, embed_resource::NONE)
        .manifest_required()
        .expect("the resource compiler of the Windows SDK takes it");
}
