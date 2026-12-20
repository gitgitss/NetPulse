mod commands;
mod clash;
mod config;
mod conns;
mod engine;
mod etw;
mod geo;
mod net;
mod procutil;
mod store;
mod update;
mod util;
mod webcfg;
mod webview_mode;

use engine::AppState;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Manager, RunEvent, WindowEvent};

fn show_main(app: &tauri::AppHandle) {
    webview_mode::set_ui_hidden(app, false);
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

/// 重新启动当前程序：等当前进程退出约 1 秒后由 cmd 启动新的进程，避免单实例插件互相拦截。
pub fn restart_process() {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        if let Ok(exe) = std::env::current_exe() {
            let cmdline = format!("ping -n 2 127.0.0.1 >NUL & start \"\" \"{}\"", exe.display());
            let _ = std::process::Command::new("cmd.exe")
                .args(["/C", &cmdline])
                .creation_flags(0x08000000)
                .spawn();
        }
    }
}

pub fn run() {
    // 无 GUI 自检模式
    if std::env::args().any(|a| a == "--probe") {
        engine::run_probe();
        return;
    }

    // 首次启动引导提权：非管理员时尝试以管理员身份重新启动自身；用户拒绝则降级运行（受限模式）
    let skip_elevate = std::env::var("NETPULSE_NO_ELEVATE")
        .map(|v| v == "1")
        .unwrap_or(false);
    if !util::is_admin() && !skip_elevate {
        if util::try_elevate() {
            return;
        }
    }

    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_main(app);
        }))
        .plugin(tauri_plugin_window_state::Builder::default().build())
        .invoke_handler(tauri::generate_handler![
            commands::window_ready,
            commands::win_minimize,
            commands::win_toggle_maximize,
            commands::win_hide,
            commands::win_close,
            commands::restart_app,
            commands::quit_app,
            commands::get_snapshot,
            commands::get_meta,
            commands::get_settings,
            commands::update_settings,
            commands::set_autostart,
            commands::is_autostart_enabled,
            commands::get_web_console_status,
            commands::web_console_firewall,
            commands::get_connections,
            commands::get_rank,
            commands::get_history,
            commands::get_breakdown,
            commands::get_period,
            commands::get_proc_remotes,
            commands::get_clash_status,
            commands::export_csv,
            commands::geoip_status,
            commands::download_geoip,
            commands::open_data_dir,
            commands::elevate,
            commands::kill_process,
            commands::update_status,
            commands::update_check,
            commands::update_download,
            commands::update_install,
        ])
        .setup(|app| {
            let handle = app.handle().clone();

            // 状态初始化放在 setup 里：单实例插件已先完成检查，第二个实例不会启动 ETW 会话
            let settings = config::load_settings();
            app.manage(AppState::new(settings.clone()));
            // 网页配置端口：随主进程后台运行，供浏览器直接查看状态和修改设置
            webcfg::init(handle.clone());
            webcfg::apply(&settings);

            // 托盘：菜单「打开主窗口 / 退出」，左键单击显示主窗口
            let open_item = MenuItem::with_id(app, "open", "打开主窗口", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "quit", "退出 NetPulse", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open_item, &quit_item])?;
            TrayIconBuilder::with_id("main")
                .icon(app.default_window_icon().cloned().expect("缺少应用图标"))
                .tooltip("NetPulse")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "open" => show_main(app),
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        show_main(tray.app_handle());
                    }
                })
                .build(app)?;

            // 主窗口：在读取设置后通过 WebviewWindowBuilder 创建，便于把硬件加速 / 渲染 GPU 设置
            // 转成 WebView2 启动参数（additional_browser_args）；配置中的窗口参数保持等价：
            // 1200×780，最小 980×640，无边框、透明、阴影、居中、初始隐藏。
            let mut wb = tauri::WebviewWindowBuilder::new(
                app,
                "main",
                tauri::WebviewUrl::App("index.html".into()),
            )
            .title("NetPulse")
            .inner_size(1200.0, 780.0)
            .min_inner_size(980.0, 640.0)
            .visible(false)
            .decorations(false)
            .transparent(true)
            .shadow(true)
            .resizable(true)
            .center();
            #[cfg(windows)]
            {
                let args = webview_mode::browser_args(&settings);
                wb = wb.additional_browser_args(&args);
            }
            let win = wb.build()?;

            // 主窗口：关闭按钮 → 隐藏到托盘（可在设置里改）
            let w_handle = handle.clone();
            let ev_handle = handle.clone();
            win.on_window_event(move |event| match event {
                WindowEvent::CloseRequested { api, .. } => {
                    let st = w_handle.state::<AppState>();
                    let close_tray = st.settings.lock().unwrap().close_to_tray;
                    if close_tray {
                        api.prevent_close();
                        webview_mode::set_ui_hidden(&w_handle, true);
                        if let Some(w) = w_handle.get_webview_window("main") {
                            let _ = w.hide();
                        }
                    }
                }
                WindowEvent::Resized(_) | WindowEvent::Focused(_) => {
                    webview_mode::sync_ui_visibility(&ev_handle);
                }
                _ => {}
            });

            // Windows 11 Mica 材质（失败则回退为不透明纯色背景）
            #[cfg(windows)]
            {
                let dark = matches!(win.theme(), Ok(tauri::Theme::Dark));
                let ok = window_vibrancy::apply_mica(&win, Some(dark)).is_ok();
                if let Ok(mut m) = handle.state::<AppState>().meta.lock() {
                    m.mica = ok;
                }
            }

            // 后台线程：反向 DNS 解析 + 采样引擎
            geo::spawn_dns_worker();
            let eh = handle.clone();
            std::thread::spawn(move || engine::engine_loop(eh));
            Ok(())
        });

    builder
        .build(tauri::generate_context!())
        .expect("NetPulse 启动失败")
        .run(|app, event| {
            if let RunEvent::Exit = event {
                if let Some(state) = app.try_state::<AppState>() {
                    engine::shutdown(&state);
                }
            }
        });
}