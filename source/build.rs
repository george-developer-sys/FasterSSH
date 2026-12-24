//! 把应用图标与版本信息编进 exe 的 PE 资源。
//!
//! 没有资源段的话，Windows 只能给文件一个通用图标——桌面快捷方式和资源管理器里
//! 看到的就是那张占位图。rc.exe 不在 VS 目录里而在 Windows SDK 下，所以自己找。
//! 找不到（非 Windows、没装 SDK）就跳过，构建照常成功，只是没有图标。

use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../installer/res/fasterssh.ico");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }
    let ico = match PathBuf::from("../installer/res/fasterssh.ico").canonicalize() {
        Ok(p) => p,
        Err(_) => return,
    };
    let Some(rc) = find_rc() else {
        eprintln!("cargo:warning=没找到 rc.exe（Windows SDK），exe 将没有文件图标");
        return;
    };

    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let script = out.join("app.rc");
    let res = out.join("app.res");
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
            VALUE "CompanyName", "george-developer-sys\0"
            VALUE "FileDescription", "FasterSSH SSH \0"
            VALUE "FileVersion", "{version}.0\0"
            VALUE "InternalName", "FasterSSH\0"
            VALUE "LegalCopyright", "MIT License\0"
            VALUE "OriginalFilename", "FasterSSH.exe\0"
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
    if !ok || !res.exists() {
        eprintln!("cargo:warning=rc.exe 编译资源失败，exe 将没有文件图标");
        return;
    }
    // link.exe 接受 .res 作为输入文件
    println!("cargo:rustc-link-arg={}", res.display());
}

/// `1.2.3-rc1` → `[1, 2, 3]`
fn parse_version(v: &str) -> [u32; 3] {
    let mut out = [0u32; 3];
    for (slot, seg) in out.iter_mut().zip(v.split('.')) {
        let digits: String = seg.chars().take_while(|c| c.is_ascii_digit()).collect();
        *slot = digits.parse().unwrap_or(0);
    }
    out
}

/// 在常见的 SDK 位置里找 rc.exe。
fn find_rc() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("RC_PATH") {
        let p = PathBuf::from(p);
        if p.is_file() {
            return Some(p);
        }
    }
    let mut roots: Vec<PathBuf> = Vec::new();
    for r in std::env::vars_os().filter(|(k, _)| k.eq_ignore_ascii_case("programfiles(x86)") || k.eq_ignore_ascii_case("programfiles")).map(|(_, v)| PathBuf::from(v)) {
        roots.push(r.join(r"Windows Kits\10\bin"));
    }
    if let Some(d) = std::env::var_os("SYSTEMDRIVE") {
        roots.push(PathBuf::from(d).join(r"Program Files (x86)\Windows Kits\10\bin"));
    }
    roots.push(PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin"));
    roots.push(PathBuf::from(r"E:\Windows Kits\10\bin"));
    for root in roots.iter().filter(|r| r.is_dir()) {
        let mut vers: Vec<PathBuf> = std::fs::read_dir(root)
            .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect())
            .unwrap_or_default();
        vers.sort();
        vers.reverse(); // 高版本优先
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
