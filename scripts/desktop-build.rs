#[cfg(windows)]
mod installer_assets;

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() {
    use std::{env, fs, path::PathBuf};
    println!("cargo:rerun-if-changed=../../scripts/desktop-build.rs");
    println!("cargo:rerun-if-changed=../../scripts/installer_assets.rs");
    println!("cargo:rerun-if-changed=../mynote-app/src/backend/icon_art.rs");
    if env::var("CARGO_CFG_TARGET_OS").unwrap() != "windows" {
        return;
    }
    let version = env!("CARGO_PKG_VERSION");
    let name = env!("CARGO_PKG_NAME");
    let title = if name == "mynote" {
        "MyNote"
    } else {
        "MyNote MCP"
    };
    let [a, b, c, d] = installer_assets::numeric(version);
    let flags = if version.contains('-') { 2 } else { 0 };
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    installer_assets::write_ico(&out.join("MyNote.ico"));
    let resource = out.join("desktop.rc");
    fs::write(
        &resource,
        format!(
            r#"
1 ICON "MyNote.ico"
1 VERSIONINFO
FILEVERSION {a},{b},{c},{d}
PRODUCTVERSION {a},{b},{c},{d}
FILEFLAGSMASK 0x3fL
FILEFLAGS {flags}
FILEOS 0x40004L
FILETYPE 1
BEGIN
 BLOCK "StringFileInfo"
 BEGIN
  BLOCK "040904B0"
  BEGIN
   VALUE "CompanyName", "MyNote"
   VALUE "FileDescription", "{title}"
   VALUE "FileVersion", "{a}.{b}.{c}.{d}"
   VALUE "OriginalFilename", "{name}.exe"
   VALUE "ProductName", "MyNote"
   VALUE "ProductVersion", "{version}"
  END
 END
 BLOCK "VarFileInfo"
 BEGIN
  VALUE "Translation", 0x409, 1200
 END
END
"#
        ),
    )
    .unwrap();
    embed_resource::compile(&resource, embed_resource::ParamsIncludeDirs([out]))
        .manifest_required()
        .expect("failed to embed desktop version and icon");
}
