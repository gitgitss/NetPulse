use crate::config::Settings;
use crate::engine::AppState;
use crate::util;
use std::sync::atomic::Ordering;
use tauri::{AppHandle, Emitter, Manager};

/// 根据渲染设置生成 WebView2 启动参数（仅在创建窗口时读取，修改后重启生效）。
/// 注意：wry 默认会传入 `--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection`，
/// 自定义 additional_browser_args 时需要自己带上，避免恢复默认 UI / SmartScreen 行为。
pub fn browser_args(settings: &Settings) -> String {
    let mut args = vec![
        "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection".to_string(),
    ];
    if !settings.hw_accel {
        args.push("--disable-gpu".to_string());
        args.push("--disable-gpu-compositing".to_string());
    } else {
        match settings.render_gpu.as_str() {
            "low" => args.push("--force_low_power_gpu".to_string()),
            "high" => args.push("--force_high_performance_gpu".to_string()),
            _ => {}
        }
    }
    args.join(" ")
}

/// 标记主窗口进入 / 退出后台轻量状态，并在退出时恢复被挂起的 WebView2。
pub fn set_ui_hidden(app: &AppHandle, hidden: bool) {
    let state = app.state::<AppState>();
    if hidden {
        let was = state.ui_hidden.swap(true, Ordering::SeqCst);
        if !was {
            state
                .hidden_since_ms
                .store(util::now_ms().max(1), Ordering::SeqCst);
            let _ = app.emit("ui-visibility", false);
        }
    } else {
        let was = state.ui_hidden.swap(false, Ordering::SeqCst);
        state.hidden_since_ms.store(0, Ordering::SeqCst);
        let suspended = state.webview_suspended.swap(false, Ordering::SeqCst);
        if suspended {
            resume_main(app);
        }
        if was || suspended {
            let _ = app.emit("ui-visibility", true);
        }
    }
}

/// 根据窗口当前是否可见 / 最小化同步后台状态（供窗口事件调用）。
pub fn sync_ui_visibility(app: &AppHandle) {
    let Some(win) = app.get_webview_window("main") else {
        return;
    };
    let hidden = !win.is_visible().unwrap_or(true) || win.is_minimized().unwrap_or(false);
    set_ui_hidden(app, hidden);
}

/// 隐藏后达到设定分钟数：释放图表数据并挂起 WebView2 渲染进程，降低后台内存占用。
pub fn maybe_release_memory(app: &AppHandle, hidden: bool) {
    if !hidden {
        return;
    }
    let state = app.state::<AppState>();
    if state.webview_suspended.load(Ordering::SeqCst) {
        return;
    }
    let minutes = state.settings.lock().unwrap().release_memory_minutes;
    if minutes == 0 {
        return;
    }
    let since = state.hidden_since_ms.load(Ordering::SeqCst);
    if since == 0 || util::now_ms().saturating_sub(since) < minutes * 60_000 {
        return;
    }
    state.webview_suspended.store(true, Ordering::SeqCst);
    let _ = app.emit("ui-release-memory", ());
    suspend_main(app);
}

#[cfg(windows)]
fn suspend_main(app: &AppHandle) {
    use windows_core::Interface;
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_3;
    use webview2_com::TrySuspendCompletedHandler;

    let Some(win) = app.get_webview_window("main") else {
        return;
    };
    let _ = win.with_webview(|webview| {
        unsafe {
            if let Ok(core) = webview.controller().CoreWebView2() {
                if let Ok(w3) = core.cast::<ICoreWebView2_3>() {
                    let handler =
                        TrySuspendCompletedHandler::create(Box::new(|_hr, _suspended| Ok(())));
                    let _ = w3.TrySuspend(&handler);
                }
            }
        }
    });
}

#[cfg(windows)]
fn resume_main(app: &AppHandle) {
    use windows_core::Interface;
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_3;

    let Some(win) = app.get_webview_window("main") else {
        return;
    };
    let _ = win.with_webview(|webview| {
        unsafe {
            if let Ok(core) = webview.controller().CoreWebView2() {
                if let Ok(w3) = core.cast::<ICoreWebView2_3>() {
                    let _ = w3.Resume();
                }
            }
        }
    });
}

#[cfg(not(windows))]
fn suspend_main(_app: &AppHandle) {}
#[cfg(not(windows))]
fn resume_main(_app: &AppHandle) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_args_modes() {
        let mut s = Settings::default();
        let auto = browser_args(&s);
        assert!(auto.contains("--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection"));
        assert!(!auto.contains("--disable-gpu"));

        s.render_gpu = "low".into();
        assert!(browser_args(&s).contains("--force_low_power_gpu"));

        s.render_gpu = "high".into();
        assert!(browser_args(&s).contains("--force_high_performance_gpu"));

        s.hw_accel = false;
        let off = browser_args(&s);
        assert!(off.contains("--disable-gpu"));
        assert!(!off.contains("--force_high_performance_gpu"));
    }
}