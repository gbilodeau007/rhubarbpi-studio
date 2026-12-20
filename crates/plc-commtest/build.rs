//! On Windows targets, embeds the icon and version details in the .exe
//! (with windres from MinGW, or rc.exe from the Windows SDK). The same as the
//! IDE's build.rs, with CommTest's names.

use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let ico = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../packaging/windows/rhubarbpi-studio.ico");
    println!("cargo:rerun-if-changed={}", ico.display());
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let version = env::var("CARGO_PKG_VERSION").unwrap();
    let mut nums: Vec<u32> = version.split(['.', '-']).filter_map(|p| p.parse().ok()).collect();
    nums.resize(4, 0);
    let commas = format!("{},{},{},{}", nums[0], nums[1], nums[2], nums[3]);
    let ico_path = ico.canonicalize().unwrap_or(ico).display().to_string().replace('\\', "/");
    let rc = format!(
        r#"1 ICON "{ico_path}"
1 VERSIONINFO
FILEVERSION {commas}
PRODUCTVERSION {commas}
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "RhubarbPi Studio"
      VALUE "FileDescription", "RhubarbPi CommTest"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "rhubarbpi-commtest"
      VALUE "OriginalFilename", "rhubarbpi-commtest.exe"
      VALUE "ProductName", "RhubarbPi CommTest"
      VALUE "ProductVersion", "{version}"
      VALUE "LegalCopyright", "MIT License"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
    );
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let rc_file = out.join("app.rc");
    std::fs::write(&rc_file, rc).unwrap();

    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let res = out.join("app.res");
        let ok = Command::new("rc.exe").arg("/nologo").arg("/fo").arg(&res).arg(&rc_file).status().map(|s| s.success()).unwrap_or(false);
        if ok {
            println!("cargo:rustc-link-arg-bins={}", res.display());
        } else {
            println!("cargo:warning=rc.exe not found: the .exe gets no icon");
        }
        return;
    }

    // MinGW: windres turns the script into an object file that is linked in
    let obj = out.join("app-res.o");
    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let candidates = [format!("{arch}-w64-mingw32-windres"), "windres".to_string()];
    let ok = candidates.iter().any(|tool| {
        Command::new(tool).arg("-O").arg("coff").arg("-i").arg(&rc_file).arg("-o").arg(&obj).status().map(|s| s.success()).unwrap_or(false)
    });
    if ok {
        println!("cargo:rustc-link-arg-bins={}", obj.display());
    } else {
        println!("cargo:warning=windres not found: the .exe gets no icon");
    }
}
