//! Puts the icon, the version and the manifest into the program.

use std::path::PathBuf;
use std::{env, fs};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let folder = root.join("../../packaging/windows");
    for file in ["word-flow.ico", "word-flow.manifest"] {
        println!("cargo:rerun-if-changed={}", folder.join(file).display());
    }
    let path = |file: &str| folder.join(file).display().to_string().replace('\\', "/");
    let version = env::var("CARGO_PKG_VERSION").unwrap();
    let numbers = version.split(['.', '-']).take(3).collect::<Vec<_>>().join(",");
    let resources = format!(
        r#"#pragma code_page(65001)
1 ICON "{icon}"
1 24 "{manifest}"
1 VERSIONINFO
FILEVERSION {numbers},0
PRODUCTVERSION {numbers},0
FILEOS 0x40004
FILETYPE 1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "Mahdi Ghaharian"
      VALUE "FileDescription", "Word Flow"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "word-flow"
      VALUE "LegalCopyright", "Copyright 2026 Mahdi Ghaharian. Apache License 2.0"
      VALUE "OriginalFilename", "word-flow.exe"
      VALUE "ProductName", "Word Flow"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x0409, 0x04B0
  END
END
"#,
        icon = path("word-flow.ico"),
        manifest = path("word-flow.manifest"),
    );
    let file = PathBuf::from(env::var("OUT_DIR").unwrap()).join("word-flow.rc");
    fs::write(&file, resources).unwrap();
    embed_resource::compile_for(file, ["word-flow"], embed_resource::NONE).manifest_required().unwrap();
}
