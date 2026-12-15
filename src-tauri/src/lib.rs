mod commands;
mod error;
mod net;
mod state;
#[cfg(windows)]
mod sys;

use state::AppState;
use tauri::Manager;
#[cfg(windows)]
use windows_sys::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE,
};

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default()
        .manage(AppState::new())
        .setup(|app| {
            net::monitor::spawn(app.handle().clone());
            #[cfg(windows)]
            {
                // 关闭系统强调色绘制的窗口边框，避免 Windows 个性化设置里
                // “在标题栏和窗口边框显示主题颜色”导致四周出现彩色细线
                if let Some(win) = app.get_webview_window("main") {
                    if let Ok(hwnd) = win.hwnd() {
                        let color = DWMWA_COLOR_NONE;
                        unsafe {
                            DwmSetWindowAttribute(
                                hwnd.0 as *mut core::ffi::c_void,
                                DWMWA_BORDER_COLOR as u32,
                                &color as *const u32 as *const core::ffi::c_void,
                                4,
                            );
                        }
                    }
                }
            }
            Ok(())
        });

    #[cfg(windows)]
    let builder = builder.invoke_handler(tauri::generate_handler![
        commands::window_minimize,
        commands::window_toggle_maximize,
        commands::window_is_maximized,
        commands::window_close,
        commands::link_snapshot,
        commands::linktest_server_start,
        commands::linktest_server_stop,
        commands::linktest_server_status,
        commands::linktest_discover,
        commands::wifi_signal,
        commands::heatmap_project_save,
        commands::heatmap_project_load,
        commands::heatmap_export,
        commands::linktest_run,
        commands::linktest_cancel,
        commands::net_diagnose,
        commands::net_diagnose_cancel,
        commands::net_renew_ip,
        commands::dns_flush,
        commands::lan_scan,
        commands::lan_cancel,
        commands::nat_detect,
        commands::nat_cancel,
        commands::speed_run,
        commands::speed_cancel,
        commands::connectivity_run,
        commands::connectivity_cancel,
        commands::settings_apply,
        commands::dns_snapshot,
        commands::dns_benchmark,
        commands::dns_cancel,
        commands::dns_apply,
        commands::dns_restore,
        commands::app_relaunch_elevated,
        commands::app_is_admin,
        commands::toolbox_long_ping,
        commands::toolbox_cancel,
        commands::toolbox_tracert,
        commands::toolbox_port_check,
        commands::toolbox_nslookup,
        commands::toolbox_arp_list,
        commands::toolbox_arp_flush,
        commands::toolbox_route_list,
        commands::toolbox_netstat_list,
        commands::toolbox_kill_process,
        commands::toolbox_flush_dns,
    ]);

    #[cfg(not(windows))]
    let builder = builder.invoke_handler(tauri::generate_handler![
        commands::link_snapshot,
        commands::linktest_server_start,
        commands::linktest_server_stop,
        commands::linktest_server_status,
        commands::linktest_discover,
        commands::wifi_signal,
        commands::heatmap_project_save,
        commands::heatmap_project_load,
        commands::heatmap_export,
        commands::linktest_run,
        commands::linktest_cancel,
        commands::net_diagnose,
        commands::net_diagnose_cancel,
        commands::lan_scan,
        commands::lan_cancel,
        commands::nat_detect,
        commands::nat_cancel,
        commands::speed_run,
        commands::speed_cancel,
        commands::connectivity_run,
        commands::connectivity_cancel,
        commands::settings_apply,
        commands::dns_snapshot,
        commands::toolbox_long_ping,
        commands::toolbox_cancel,
        commands::toolbox_tracert,
        commands::toolbox_port_check,
        commands::toolbox_nslookup,
        commands::toolbox_arp_list,
        commands::toolbox_arp_flush,
        commands::toolbox_route_list,
        commands::toolbox_netstat_list,
        commands::toolbox_kill_process,
        commands::toolbox_flush_dns,
    ]);

    builder
        .run(tauri::generate_context!())
        .expect("NETVORO 启动失败");
}
