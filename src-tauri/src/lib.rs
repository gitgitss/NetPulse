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
use std::sync::atomic::Ordering;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Manager, RunEvent, WindowEvent};

/// 随系统深浅色切换托盘与任务栏图标：浅色用蓝色图标，深色用深紫图标。
fn apply_system_theme_icon(app: &tauri::AppHandle, theme: tauri::Theme) {
    // 32×32 RGBA（由 icons/32x32-light.png 与 icons/32x32.png 逐像素生成），
    // 避免为了解码 PNG 给 tauri 开额外的 image-png feature。
    let rgba: &'static [u8] = match theme {
        tauri::Theme::Dark => include_bytes!("../icons/32x32-dark.rgba"),
        _ => include_bytes!("../icons/32x32-light.rgba"),
    };
    let icon = tauri::image::Image::new(rgba, 32, 32);
    if let Some(tray) = app.tray_by_id("main") {
        let _ = tray.set_icon(Some(icon.clone()));
    }
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.set_icon(icon);
    }
}

/// 创建（或重建）主窗口。窗口参数与 tauri.conf.json 等价：1200×780，最小 980×640，
/// 无边框、不透明、阴影、居中、初始隐藏；WebView2 启动参数按当前渲染设置生成。
pub fn create_main_window(app: &tauri::AppHandle) -> tauri::Result<tauri::WebviewWindow> {
    let settings = app.state::<AppState>().settings.lock().unwrap().clone();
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
    .transparent(false)
    .shadow(true)
    .resizable(true)
    .center();
    #[cfg(windows)]
    {
        let args = webview_mode::browser_args(&settings);
        wb = wb.additional_browser_args(&args);
    }
    let win = wb.build()?;

    // 关闭按钮：关闭到托盘。轻量模式下销毁窗口（退出 WebView2 进程），普通模式只隐藏窗口。
    let w_handle = app.clone();
    let ev_handle = app.clone();
    win.on_window_event(move |event| match event {
        WindowEvent::CloseRequested { api, .. } => {
            let (close_tray, lightweight) = {
                let st = w_handle.state::<AppState>();
                let s = st.settings.lock().unwrap();
                (s.close_to_tray, s.lightweight_mode)
            };
            if close_tray {
                api.prevent_close();
                hide_main_to_tray(&w_handle, lightweight);
            } else {
                w_handle.state::<AppState>().exiting.store(true, Ordering::SeqCst);
            }
        }
        WindowEvent::Resized(_) | WindowEvent::Focused(_) => {
            webview_mode::sync_ui_visibility(&ev_handle);
        }
        WindowEvent::ThemeChanged(theme) => {
            apply_system_theme_icon(&ev_handle, theme.clone());
        }
        _ => {}
    });
    let theme = win.theme().unwrap_or(tauri::Theme::Light);
    apply_system_theme_icon(app, theme);
    Ok(win)
}

/// 关闭到托盘：轻量模式销毁主窗口（WebView2 进程随之退出，仅保留托盘与后台采集）；
/// 普通模式仅隐藏窗口。销毁延迟到当前窗口事件处理完成之后，避免在主线程事件回调里重入。
pub fn hide_main_to_tray(app: &tauri::AppHandle, lightweight: bool) {
    webview_mode::set_ui_hidden(app, true);
    if lightweight {
        let handle = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(40));
            let h2 = handle.clone();
            let _ = handle.run_on_main_thread(move || {
                if let Some(w) = h2.get_webview_window("main") {
                    let _ = w.destroy();
                }
            });
        });
    } else if let Some(w) = app.get_webview_window("main") {
        let _ = w.hide();
    }
}

fn show_main(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        webview_mode::set_ui_hidden(app, false);
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return;
    }
    // 轻量模式下主窗口已被销毁：不能在窗口事件 / 托盘回调所在的 UI 线程里同步 build（会重入阻塞事件循环，
// 窗口停在 about:blank 且主线程无响应），改为在后台线程调用 builder，由事件循环异步完成创建。
    let handle = app.clone();
    std::thread::spawn(move || {
        if handle.get_webview_window("main").is_some() {
            return;
        }
        if let Err(e) = create_main_window(&handle) {
            eprintln!("NetPulse: 重建主窗口失败：{e}");
        }
    });
}

/// 重新启动当前程序：等当前进程退出约 1 秒后由 cmd 启动新的进程，避免单实例插件互相拦截。
pub fn restart_process() {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        if let Ok(exe) = std::env::current_exe() {
            let cmdline = format!("ping -n 2 127.0.0.1 >NUL & start \"\" \"{}\"", exe.display());
            // 用 raw_arg 原样传入命令行：普通 arg 会被 Rust 再转义引号，导致 cmd 的 start "" "路径"
            // 解析失败并弹出「Windows 找不到 '\\' 文件」。
            let _ = std::process::Command::new("cmd.exe")
                .arg("/C")
                .raw_arg(cmdline)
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

            // 主窗口：窗口创建、关闭到托盘 / 轻量模式逻辑统一在 create_main_window 中处理。
            // 不再使用透明窗口 + Mica：手动创建窗口时 WebView2 默认白底透明层会导致深色界面发灰发白，
            // 且关闭透明后也减少 DWM / GPU 合成开销。
            let _win = create_main_window(&handle)?;

            // 后台线程：进程名跟踪 + 反向 DNS 解析 + 采样引擎
            procutil::spawn_name_tracker();
            geo::spawn_dns_worker();
            let eh = handle.clone();
            std::thread::spawn(move || engine::engine_loop(eh));
            Ok(())
        });

    builder
        .build(tauri::generate_context!())
        .expect("NetPulse 启动失败")
        .run(|app, event| match event {
            // 轻量模式销毁唯一的主窗口后，事件循环会请求退出；此时保持托盘与后台采集继续运行。
            // 真正退出（托盘「退出」/ 更新重启）走 AppHandle::exit(0)，code 为 Some，不受影响；
            // close_to_tray=false 关闭窗口时由 WindowEvent::CloseRequested 置 exiting=true 放行。
            RunEvent::ExitRequested { api, code, .. } => {
                let exiting = app
                    .try_state::<AppState>()
                    .map(|s| s.exiting.load(Ordering::SeqCst))
                    .unwrap_or(false);
                if code.is_none() && !exiting {
                    api.prevent_exit();
                }
            }
            RunEvent::Exit => {
                if let Some(state) = app.try_state::<AppState>() {
                    engine::shutdown(&state);
                }
            }
            _ => {}
        });
}