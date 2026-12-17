//! Windows 平台能力：原生标题栏配色（深色模式 + 强调色），DPAPI 口令加密，提示音。
//!
//! 这里直接写 extern 声明，避免依赖 windows / windows-sys 的模块路径变动；
//! 非 Windows 平台上相关函数都是安全空实现。

use std::ffi::c_void;

#[repr(C)]
struct DataBlob {
    cb_data: u32,
    pb_data: *mut u8,
}

#[cfg(windows)]
#[link(name = "dwmapi")]
extern "system" {
    fn DwmSetWindowAttribute(hwnd: *mut c_void, attr: u32, value: *const c_void, size: u32) -> i32;
}

#[cfg(windows)]
#[link(name = "crypt32")]
extern "system" {
    fn CryptProtectData(
        in_blob: *const DataBlob,
        desc: *const u16,
        entropy: *const DataBlob,
        reserved: *const c_void,
        prompt: *const c_void,
        flags: u32,
        out_blob: *mut DataBlob,
    ) -> i32;
    fn CryptUnprotectData(
        in_blob: *const DataBlob,
        desc: *mut *mut u16,
        entropy: *const DataBlob,
        reserved: *const c_void,
        prompt: *const c_void,
        flags: u32,
        out_blob: *mut DataBlob,
    ) -> i32;
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn LocalFree(mem: *mut c_void) -> *mut c_void;
}

#[cfg(windows)]
#[link(name = "user32")]
extern "system" {
    fn MessageBeep(kind: u32) -> i32;
}

const CRYPTPROTECT_UI_FORBIDDEN: u32 = 1;

const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
const DWMWA_CAPTION_COLOR: u32 = 35;
const DWMWA_TEXT_COLOR: u32 = 36;

/// 让原生标题栏跟随应用配色（Win11 生效，Win10 会安全地忽略这些属性）。
/// `bg` / `fg` 使用 0x00BBGGRR。
pub fn set_caption_theme(hwnd: isize, dark: bool, bg: u32, fg: u32) {
    #[cfg(windows)]
    unsafe {
        let h = hwnd as *mut c_void;
        let on: i32 = if dark { 1 } else { 0 };
        DwmSetWindowAttribute(
            h,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &on as *const i32 as *const c_void,
            4,
        );
        DwmSetWindowAttribute(h, DWMWA_CAPTION_COLOR, &bg as *const u32 as *const c_void, 4);
        DwmSetWindowAttribute(h, DWMWA_TEXT_COLOR, &fg as *const u32 as *const c_void, 4);
    }
    #[cfg(not(windows))]
    let _ = (hwnd, dark, bg, fg);
}

/// 从 eframe 的 Frame 中取出平台窗口句柄数值（HWND）。
pub fn hwnd_of(frame: &eframe::Frame) -> Option<isize> {
    #[cfg(windows)]
    {
        use raw_window_handle::HasWindowHandle;
        let handle = frame.window_handle().ok()?;
        match handle.as_raw() {
            raw_window_handle::RawWindowHandle::Win32(w) => Some(w.hwnd.get() as isize),
            _ => None,
        }
    }
    #[cfg(not(windows))]
    {
        let _ = frame;
        None
    }
}

// ------------------------------------------------------------- DPAPI

#[cfg(windows)]
fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 用当前 Windows 账户的 DPAPI 主密钥加密，配置文件里不会出现明文口令。
pub fn protect(data: &[u8]) -> anyhow::Result<Vec<u8>> {
    #[cfg(windows)]
    unsafe {
        if data.is_empty() {
            return Ok(Vec::new());
        }
        let in_blob = DataBlob { cb_data: data.len() as u32, pb_data: data.as_ptr() as *mut u8 };
        let mut out_blob = DataBlob { cb_data: 0, pb_data: std::ptr::null_mut() };
        let desc = utf16("FasterSSH");
        let ok = CryptProtectData(
            &in_blob,
            desc.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        );
        if ok == 0 {
            anyhow::bail!("CryptProtectData 调用失败");
        }
        let out = std::slice::from_raw_parts(out_blob.pb_data, out_blob.cb_data as usize).to_vec();
        LocalFree(out_blob.pb_data as *mut c_void);
        Ok(out)
    }
    #[cfg(not(windows))]
    {
        Ok(data.iter().enumerate().map(|(i, b)| b ^ (0x5a + i as u8)).collect())
    }
}

pub fn unprotect(data: &[u8]) -> anyhow::Result<Vec<u8>> {
    #[cfg(windows)]
    unsafe {
        if data.is_empty() {
            return Ok(Vec::new());
        }
        let in_blob = DataBlob { cb_data: data.len() as u32, pb_data: data.as_ptr() as *mut u8 };
        let mut out_blob = DataBlob { cb_data: 0, pb_data: std::ptr::null_mut() };
        let mut desc: *mut u16 = std::ptr::null_mut();
        let ok = CryptUnprotectData(
            &in_blob,
            &mut desc,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        );
        if ok == 0 {
            anyhow::bail!("CryptUnprotectData 失败（数据可能由其它 Windows 账户加密）");
        }
        let out = std::slice::from_raw_parts(out_blob.pb_data, out_blob.cb_data as usize).to_vec();
        LocalFree(out_blob.pb_data as *mut c_void);
        Ok(out)
    }
    #[cfg(not(windows))]
    {
        Ok(data.iter().enumerate().map(|(i, b)| b ^ (0x5a + i as u8)).collect())
    }
}

/// 系统提示音（终端 BEL）。
pub fn bell() {
    #[cfg(windows)]
    unsafe {
        MessageBeep(0x40); // MB_ICONASTERISK
    }
    #[cfg(not(windows))]
    {}
}

pub fn secret_backend_label() -> &'static str {
    if cfg!(windows) {
        "Windows DPAPI（绑定当前 Windows 账户，复制到其它机器无法解密）"
    } else {
        "可逆混淆（非 Windows 平台没有系统级加密）"
    }
}

/// 任务栏闪烁（Tabby 的 bellFlashFrame）。
#[repr(C)]
struct FlashInfo {
    cb_size: u32,
    hwnd: isize,
    dw_flags: u32,
    u_count: u32,
}

extern "system" {
    fn FlashWindowEx(pi: *mut FlashInfo) -> i32;
}

/// FLASHW_ALL(3) | FLASHW_TIMERNOFG(12)：闪到用户回到窗口为止。
pub fn flash_window(hwnd: Option<isize>) {
    let Some(h) = hwnd else { return };
    let mut info = FlashInfo {
        cb_size: std::mem::size_of::<FlashInfo>() as u32,
        hwnd: h,
        dw_flags: 3 | 12,
        u_count: 0,
    };
    unsafe {
        FlashWindowEx(&mut info);
    }
}

/// 系统通知。测试进程里绝不真正弹出，只由上层记录。
pub fn notify(title: &str, body: &str) {
    if cfg!(test) || body.is_empty() {
        return;
    }
    #[cfg(windows)]
    {
        let ps = format!(
            "$n=New-Object -ComObject Shell.Application; $n.BalloonTip('FasterSSH','{b}','{t}',2)",
            t = title.replace('\'', "''"),
            b = body.replace('\'', "''")
        );
        let _ = std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &ps])
            .spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = std::process::Command::new("notify-send").arg(title).arg(body).spawn();
    }
}
