//! FasterSSH Setup.exe：把 MSI 嵌在可执行文件里，运行时释放到临时目录并交给 msiexec。
//! 这样交付的是一个可以直接双击的 .exe，而卸载入口仍然只有“应用和功能”里的 FasterSSH 一项。

use std::io::Write;

const MSI: &[u8] = include_bytes!("../../FasterSSH-0.1.0-win-x64.msi");
const MSI_NAME: &str = "FasterSSH-0.1.0-win-x64.msi";

fn staged() -> std::path::PathBuf {
    std::env::temp_dir().join("FasterSSH-setup").join(MSI_NAME)
}

fn write_msi(path: &std::path::Path) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut f = std::fs::File::create(path)?;
    f.write_all(MSI)?;
    f.flush()
}

fn main() {
    // --extract-only <目标>：只释放内嵌的 MSI，供打包流程自检用
    let args: Vec<String> = std::env::args().collect();
    if args.len() == 3 && args[1] == "--extract-only" {
        let dst = std::path::Path::new(&args[2]);
        write_msi(dst).unwrap_or_else(|e| panic!("释放 {MSI_NAME} 失败: {e}"));
        println!("已释放 {}", dst.display());
        return;
    }

    let path = staged();
    write_msi(&path).unwrap_or_else(|e| panic!("释放 {MSI_NAME} 失败: {e}"));
    // msiexec 只有在拿到绝对路径时才会等待安装结束，相对路径会立刻返回
    let status = std::process::Command::new("msiexec.exe")
        .arg("/i")
        .arg(&path)
        .status()
        .expect("无法启动 Windows 安装程序 (msiexec)");
    let _ = std::fs::remove_file(&path);
    std::process::exit(status.code().unwrap_or(1));
}
