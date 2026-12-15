use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows_sys::Win32::UI::Shell::{IsUserAnAdmin, ShellExecuteW};

/// 当前进程是否具备管理员权限（修改系统 DNS 的前提）
pub fn is_admin() -> bool {
    unsafe { IsUserAnAdmin() != 0 }
}

fn to_wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

/// ShellExecuteW 失败码（> 32 视为成功）翻译成用户能看懂的原因，
/// 其中 5/1223 最常见：用户在 UAC 弹窗里点了「否」或直接取消
fn describe_shell_code(code: isize) -> String {
    match code {
        2 => "未找到可执行文件，请确认程序未被移动或删除".to_string(),
        5 => "用户取消了 UAC 提权请求（或系统拒绝访问）".to_string(),
        31 => "系统没有可打开该可执行文件的关联程序".to_string(),
        1223 => "用户取消了 UAC 提权请求".to_string(),
        other => format!("ShellExecute 返回 {other}"),
    }
}

/// 以管理员身份重新启动自身；成功返回后调用方应退出当前实例
pub fn relaunch_as_admin() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("无法获取程序路径: {e}"))?;
    let file = to_wide(exe.as_os_str());
    let verb = to_wide(OsStr::new("runas"));

    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
        )
    };
    let code = result as isize;
    if code <= 32 {
        return Err(format!("提权启动失败：{}", describe_shell_code(code)));
    }
    Ok(())
}
