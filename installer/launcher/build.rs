//! 给 Setup.exe 嵌图标与版本信息（与主程序 build.rs 同一套做法）。

use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../../installer/res/fasterssh.ico");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }
    let ico = match PathBuf::from("../../installer/res/fasterssh.ico").canonicalize() {
        Ok(p) => p,
        Err(_) => return,
    };
    let Some(rc) = find_rc() else { return };
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let script = out.join("setup.rc");
    let res = out.join("setup.res");
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".into());
    let [maj, min, pat] = parse_version(&version);
    let body = format!(
        r#"// 自动生成，别手改（见 build.rs）
#include <windows.h>

1 ICON "{ico}"

VS_VERSION_INFO VERSIONINFO
 FILEVERSION {maj},{min},{pat},0
 PRODUCTVERSION {maj},{min},{pat},0
 FILEFLAGSMASK 0x3fL
 FILEFLAGS 0x0L
 FILEOS VOS_NT_WINDOWS32
 FILETYPE VFT_APP
 FILESUBTYPE 0x0L
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904b0"
        BEGIN
            VALUE "FileDescription", "FasterSSH Setup\0"
            VALUE "FileVersion", "{version}.0\0"
            VALUE "LegalCopyright", "MIT License\0"
            VALUE "OriginalFilename", "FasterSSH-Setup.exe\0"
            VALUE "ProductName", "FasterSSH\0"
            VALUE "ProductVersion", "{version}\0"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x409, 1200
    END
END
"#,
        ico = ico.display().to_string().replace('\\', "\\\\"),
    );
    if std::fs::write(&script, body).is_err() {
        return;
    }
    let ok = std::process::Command::new(&rc)
        .args(["/nologo", "/fo"])
        .arg(&res)
        .arg(&script)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if ok && res.exists() {
        println!("cargo:rustc-link-arg={}", res.display());
    }
}

fn parse_version(v: &str) -> [u32; 3] {
    let mut out = [0u32; 3];
    for (slot, seg) in out.iter_mut().zip(v.split('.')) {
        let digits: String = seg.chars().take_while(|c| c.is_ascii_digit()).collect();
        *slot = digits.parse().unwrap_or(0);
    }
    out
}

fn find_rc() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("RC_PATH") {
        let p = PathBuf::from(p);
        if p.is_file() {
            return Some(p);
        }
    }
    let mut roots: Vec<PathBuf> = Vec::new();
    for (_, v) in std::env::vars_os().filter(|(k, _)| k.eq_ignore_ascii_case("programfiles(x86)")) {
        roots.push(PathBuf::from(v).join(r"Windows Kits\10\bin"));
    }
    roots.push(PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin"));
    roots.push(PathBuf::from(r"E:\Windows Kits\10\bin"));
    for root in roots.iter().filter(|r| r.is_dir()) {
        let mut vers: Vec<PathBuf> = std::fs::read_dir(root)
            .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect())
            .unwrap_or_default();
        vers.sort();
        vers.reverse();
        for ver in vers {
            for arch in ["x64", "x86"] {
                let cand = ver.join(arch).join("rc.exe");
                if cand.is_file() {
                    return Some(cand);
                }
            }
        }
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join("rc.exe")).find(|p| p.is_file())
}
