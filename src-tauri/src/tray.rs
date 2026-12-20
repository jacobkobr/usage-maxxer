//! System tray / menu bar icon, its context menu, and popover placement.

use crate::state::{Shared, TrayMetric, TrayProvider};
use std::sync::atomic::Ordering;
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{
    AppHandle, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};
use umcore::brand;
use umcore::engine::{self, primary_window};
use umcore::model::{ProviderId, WindowKind};

pub const TRAY_ID: &str = "main";
pub const POPOVER: &str = "popover";
pub const MAIN: &str = "main";
const POPOVER_W: f64 = 380.0;
const POPOVER_H: f64 = 560.0;

pub fn build(app: &AppHandle, state: &Shared) -> tauri::Result<TrayIcon> {
    let menu = build_menu(app, state)?;
    let tray = TrayIconBuilder::with_id(TRAY_ID)
        .icon_templated(render_icon(None, state.simulated))
        .tooltip(brand::APP_NAME)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| handle_menu(app, event.id().as_ref()))
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                rect,
                ..
            } = event
            {
                let app = tray.app_handle();
                let scale = app
                    .primary_monitor()
                    .ok()
                    .flatten()
                    .map(|m| m.scale_factor())
                    .unwrap_or(1.0);
                let pos = rect.position.to_physical::<f64>(scale);
                let size = rect.size.to_physical::<f64>(scale);
                toggle_popover(app, (pos.x, pos.y, size.width, size.height));
            }
        })
        .build(app)?;
    Ok(tray)
}

fn build_menu(app: &AppHandle, state: &Shared) -> tauri::Result<Menu<tauri::Wry>> {
    let paused = state
        .db()
        .availability()
        .map(|a| a.is_paused(state.now()))
        .unwrap_or(false);
    let open = MenuItem::with_id(
        app,
        "open",
        format!("Open {}", brand::APP_NAME),
        true,
        None::<&str>,
    )?;
    let refresh = MenuItem::with_id(app, "refresh", "Refresh usage", true, None::<&str>)?;
    let pause = if paused {
        MenuItem::with_id(app, "resume", "Resume scheduled tasks", true, None::<&str>)?
    } else {
        MenuItem::with_id(
            app,
            "pause",
            "Pause tasks until tomorrow",
            true,
            None::<&str>,
        )?
    };
    let settings = MenuItem::with_id(app, "settings", "Settings…", true, None::<&str>)?;
    let quit = MenuItem::with_id(
        app,
        "quit",
        format!("Quit {}", brand::APP_NAME),
        true,
        None::<&str>,
    )?;
    let sep = PredefinedMenuItem::separator(app)?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    Menu::with_items(
        app,
        &[&open, &refresh, &sep, &pause, &settings, &sep2, &quit],
    )
}

fn handle_menu(app: &AppHandle, id: &str) {
    let state = app.state::<Shared>().inner().clone();
    match id {
        "open" => show_main(app, None),
        "settings" => show_main(app, Some("settings")),
        "refresh" => state.request_refresh(),
        "pause" => {
            let _ = crate::commands::pause_until_tomorrow_inner(&state);
            refresh(app, &state);
            crate::service::emit_changed(app);
        }
        "resume" => {
            let _ = crate::commands::set_pause_inner(&state, None);
            refresh(app, &state);
            crate::service::emit_changed(app);
        }
        "quit" => app.exit(0),
        _ => {}
    }
}

/// Re-render icon, tooltip and menu from current state.
pub fn refresh(app: &AppHandle, state: &Shared) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    let settings = state.settings();
    let now = state.now();
    let statuses = crate::providers_rt::statuses(state);
    let mut lines = vec![if state.simulated {
        format!("{} (simulation)", brand::APP_NAME)
    } else {
        brand::APP_NAME.to_owned()
    }];
    let mut gauge: Option<(ProviderId, f64)> = None;
    for s in &statuses {
        let db = state.db();
        let views = engine::provider_views(&db, s.provider, now).unwrap_or_default();
        drop(db);
        let short = primary_window(&views, WindowKind::ShortTerm);
        let weekly = primary_window(&views, WindowKind::Weekly);
        let mut parts = Vec::new();
        if let Some(r) = short.as_ref().and_then(|v| v.remaining_percent) {
            parts.push(format!("{r:.0}% short-term"));
        }
        if let Some(r) = weekly.as_ref().and_then(|v| v.remaining_percent) {
            parts.push(format!("{r:.0}% weekly"));
        }
        if !parts.is_empty() {
            lines.push(format!("{}: {} left", s.display_name, parts.join(", ")));
        }
        let metric = match settings.tray_metric {
            TrayMetric::ShortTerm => short.and_then(|v| v.remaining_percent),
            TrayMetric::Weekly => weekly.and_then(|v| v.remaining_percent),
            TrayMetric::Plain => None,
        };
        let wanted = match settings.tray_provider {
            TrayProvider::Auto => true,
            TrayProvider::Claude => s.provider == ProviderId::Claude,
            TrayProvider::Codex => s.provider == ProviderId::Codex,
        };
        if let (Some(m), true) = (metric, wanted) {
            if gauge.is_none_or(|(_, g)| m < g) {
                gauge = Some((s.provider, m));
            }
        }
    }
    // Tooltips are limited (~127 chars on Windows).
    let mut tip = lines.join("\n");
    if tip.chars().count() > 120 {
        tip = tip.chars().take(119).collect::<String>() + "…";
    }
    let _ = tray.set_tooltip(Some(tip));
    // Template on macOS (system tints it), regular colored icon elsewhere.
    let _ = tray.set_icon_templated(Some(render_icon(gauge.map(|g| g.1), state.simulated)));
    if let Ok(menu) = build_menu(app, state) {
        let _ = tray.set_menu(Some(menu));
    }
}

/// Procedurally drawn 32×32 gauge: a ring whose filled arc is the remaining
/// percentage, starting at 12 o'clock. Unknown data draws an empty ring.
/// On macOS the icon is a template (alpha only); elsewhere low remaining
/// allowance is tinted amber/red.
pub fn render_icon(remaining: Option<f64>, simulated: bool) -> Image<'static> {
    const S: usize = 32;
    let mut px = vec![0u8; S * S * 4];
    let c = (S as f64 - 1.0) / 2.0;
    let (r_out, r_in) = (14.5, 10.0);
    let frac = remaining.map(|r| (r / 100.0).clamp(0.0, 1.0));
    let template = cfg!(target_os = "macos");
    let fill_rgb: [u8; 3] = match remaining {
        _ if template => [0, 0, 0],
        Some(r) if r < 15.0 => [239, 83, 80],
        Some(r) if r < 40.0 => [245, 166, 35],
        _ => [235, 235, 235],
    };
    let track_rgb: [u8; 3] = if template { [0, 0, 0] } else { [160, 160, 160] };
    for y in 0..S {
        for x in 0..S {
            // 4× supersampling for smooth edges.
            let (mut fill, mut track) = (0.0, 0.0);
            for sy in 0..4 {
                for sx in 0..4 {
                    let dx = x as f64 + (sx as f64 + 0.5) / 4.0 - 0.5 - c;
                    let dy = y as f64 + (sy as f64 + 0.5) / 4.0 - 0.5 - c;
                    let d = (dx * dx + dy * dy).sqrt();
                    if d <= r_out && d >= r_in {
                        // Angle clockwise from 12 o'clock, 0..1.
                        let a = (dx.atan2(-dy) / std::f64::consts::TAU + 1.0) % 1.0;
                        match frac {
                            Some(f) if a <= f => fill += 1.0,
                            _ => track += 1.0,
                        }
                    }
                    // Center dot marks simulation mode.
                    if simulated && d <= 3.5 {
                        fill += 1.0;
                    }
                }
            }
            let (fa, ta): (f64, f64) = (
                fill / 16.0,
                track / 16.0 * if template { 0.35 } else { 0.45 },
            );
            let a = (fa + ta).min(1.0);
            if a <= 0.0 {
                continue;
            }
            let i = (y * S + x) * 4;
            for k in 0..3 {
                let v = (f64::from(fill_rgb[k]) * fa + f64::from(track_rgb[k]) * ta) / (fa + ta);
                px[i + k] = v.round() as u8;
            }
            px[i + 3] = (a * 255.0).round() as u8;
        }
    }
    Image::new_owned(px, S as u32, S as u32)
}

pub fn popover_window(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    if let Some(w) = app.get_webview_window(POPOVER) {
        return Ok(w);
    }
    let w = WebviewWindowBuilder::new(
        app,
        POPOVER,
        WebviewUrl::App("index.html?view=popover".into()),
    )
    .title(brand::APP_NAME)
    .inner_size(POPOVER_W, POPOVER_H)
    .resizable(false)
    .decorations(false)
    .always_on_top(true)
    .skip_taskbar(true)
    .visible(false)
    .focused(true)
    .shadow(true)
    .build()?;
    let app2 = app.clone();
    w.on_window_event(move |e| {
        if let tauri::WindowEvent::Focused(false) = e {
            // On Windows the webview taking focus (first load, or the window
            // being shown from a tray click) fires a spurious blur. Re-check
            // shortly afterwards and ignore blurs right after opening.
            let app3 = app2.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(120)).await;
                let recently_shown = POPOVER_SHOWN_AT
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(600));
                if recently_shown {
                    // Give the webview time to settle, then decide on real focus.
                    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                }
                let focused = app3
                    .get_webview_window(POPOVER)
                    .is_some_and(|w| is_active(&w));
                if !focused {
                    hide_popover(&app3);
                }
            });
        }
    });
    Ok(w)
}

/// Whether the window is the active (foreground) window. On Windows this
/// uses activation rather than keyboard focus, which moves into the webview
/// child and would otherwise look like the user clicked away.
fn is_active(w: &WebviewWindow) -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetAncestor, GetForegroundWindow, GA_ROOT,
        };
        if let Ok(h) = w.hwnd() {
            // SAFETY: plain Win32 queries on window handles.
            let fg = unsafe { GetForegroundWindow() };
            if fg.is_null() {
                return false;
            }
            let root = unsafe { GetAncestor(fg, GA_ROOT) };
            return root as isize == h.0 as isize || fg as isize == h.0 as isize;
        }
        false
    }
    #[cfg(not(windows))]
    {
        w.is_focused().unwrap_or(false)
    }
}

/// When the popover was last shown (for ignoring spurious blur events).
static POPOVER_SHOWN_AT: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

pub fn hide_popover(app: &AppHandle) {
    if let Some(w) = app.get_webview_window(POPOVER) {
        if w.is_visible().unwrap_or(false) {
            let _ = w.hide();
            let state = app.state::<Shared>();
            *state
                .popover_hidden_at
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(std::time::Instant::now());
            update_visibility(app);
        }
    }
}

pub fn release_popover(app: &AppHandle) {
    if let Some(w) = app.get_webview_window(POPOVER) {
        if !w.is_visible().unwrap_or(false) {
            let _ = w.destroy();
        }
    }
    let state = app.state::<Shared>();
    *state
        .popover_hidden_at
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
}

fn toggle_popover(app: &AppHandle, tray_rect: (f64, f64, f64, f64)) {
    let state = app.state::<Shared>().inner().clone();
    // A click on the tray icon blurs the popover first (hiding it); don't
    // immediately reopen it in that case.
    let recently_hidden = state
        .popover_hidden_at
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(300));
    let Ok(w) = popover_window(app) else { return };
    if w.is_visible().unwrap_or(false) {
        hide_popover(app);
        return;
    }
    if recently_hidden {
        return;
    }
    position_popover(app, &w, tray_rect);
    *POPOVER_SHOWN_AT.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::time::Instant::now());
    let _ = w.show();
    let _ = w.set_focus();
    update_visibility(app);
    state.request_refresh();
}

/// Place the popover next to the tray icon, inside the monitor's work area,
/// on whichever side the taskbar/menu bar is.
fn position_popover(app: &AppHandle, w: &WebviewWindow, (tx, ty, tw, th): (f64, f64, f64, f64)) {
    let cx = tx + tw / 2.0;
    let cy = ty + th / 2.0;
    let Ok(Some(monitor)) = app
        .monitor_from_point(cx, cy)
        .or_else(|_| app.primary_monitor())
    else {
        return;
    };
    let scale = monitor.scale_factor();
    let size = w.outer_size().unwrap_or(PhysicalSize::new(
        (POPOVER_W * scale) as u32,
        (POPOVER_H * scale) as u32,
    ));
    let (ww, wh) = (f64::from(size.width), f64::from(size.height));
    let m_pos = monitor.position();
    let m_size = monitor.size();
    let work = monitor.work_area();
    let (wx, wy) = (f64::from(work.position.x), f64::from(work.position.y));
    let (wwid, whei) = (f64::from(work.size.width), f64::from(work.size.height));
    let (mx, my) = (f64::from(m_pos.x), f64::from(m_pos.y));
    let (mw, mh) = (f64::from(m_size.width), f64::from(m_size.height));
    let gap = 8.0 * scale;
    // Infer the taskbar edge from where the work area is inset.
    let (x, y) = if wy > my + 1.0 {
        // Top (macOS menu bar, or top taskbar).
        (cx - ww / 2.0, wy + gap)
    } else if wy + whei < my + mh - 1.0 {
        // Bottom taskbar.
        (cx - ww / 2.0, wy + whei - wh - gap)
    } else if wx > mx + 1.0 {
        // Left taskbar.
        (wx + gap, cy - wh / 2.0)
    } else if wx + wwid < mx + mw - 1.0 {
        // Right taskbar.
        (wx + wwid - ww - gap, cy - wh / 2.0)
    } else if cy > my + mh / 2.0 {
        // Auto-hidden taskbar at the bottom: open above the icon.
        (cx - ww / 2.0, ty - wh - gap)
    } else {
        (cx - ww / 2.0, ty + th + gap)
    };
    let x = x.clamp(wx + gap, (wx + wwid - ww - gap).max(wx + gap));
    let y = y.clamp(wy + gap, (wy + whei - wh - gap).max(wy + gap));
    let _ = w.set_position(PhysicalPosition::new(x.round() as i32, y.round() as i32));
}

/// The main window is created on demand and destroyed when closed, so an
/// idle app only keeps the (small) popover webview alive.
pub fn main_window(app: &AppHandle, section: Option<&str>) -> tauri::Result<WebviewWindow> {
    if let Some(w) = app.get_webview_window(MAIN) {
        return Ok(w);
    }
    let url = match section {
        Some(s) if s.chars().all(|c| c.is_ascii_alphabetic()) => {
            format!("index.html?view=main&section={s}")
        }
        _ => "index.html?view=main".to_owned(),
    };
    let w = WebviewWindowBuilder::new(app, MAIN, WebviewUrl::App(url.into()))
        .title(brand::APP_NAME)
        .inner_size(1040.0, 720.0)
        .min_inner_size(820.0, 560.0)
        .visible(false)
        .build()?;
    let app2 = app.clone();
    w.on_window_event(move |e| match e {
        tauri::WindowEvent::Destroyed | tauri::WindowEvent::Focused(_) => update_visibility(&app2),
        _ => {}
    });
    Ok(w)
}

/// Show (creating if needed) the main window.
///
/// Window creation is moved to a worker thread: building a webview from a
/// synchronous command or an event callback blocks the main thread that
/// WebView2 needs, which deadlocks on Windows.
pub fn show_main(app: &AppHandle, section: Option<&str>) {
    let app = app.clone();
    let section = section.map(str::to_owned);
    tauri::async_runtime::spawn(async move {
        show_main_now(&app, section.as_deref());
    });
}

fn show_main_now(app: &AppHandle, section: Option<&str>) {
    hide_popover(app);
    let existed = app.get_webview_window(MAIN).is_some();
    let Ok(w) = main_window(app, section) else {
        return;
    };
    let _ = w.show();
    let _ = w.unminimize();
    let _ = w.set_focus();
    if let (true, Some(s)) = (existed, section) {
        use tauri::Emitter;
        let _ = w.emit("navigate", s);
    }
    update_visibility(app);
}

pub fn update_visibility(app: &AppHandle) {
    let visible = [POPOVER, MAIN]
        .iter()
        .filter_map(|l| app.get_webview_window(l))
        .any(|w| w.is_visible().unwrap_or(false) && !w.is_minimized().unwrap_or(false));
    let state = app.state::<Shared>();
    let was = state.ui_visible.swap(visible, Ordering::SeqCst);
    if visible && !was {
        state.poke();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_has_expected_size_and_fill() {
        let full = render_icon(Some(100.0), false);
        let empty = render_icon(None, false);
        assert_eq!(full.width(), 32);
        let filled = |img: &Image<'_>| img.rgba().chunks(4).filter(|p| p[3] > 200).count();
        assert!(
            filled(&full) > filled(&empty),
            "a full gauge has more opaque pixels"
        );
    }
}
