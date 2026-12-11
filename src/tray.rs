//! System tray icon (own thread with its own message loop).
use crate::engine::{self, Cmd, SharedRef};
use crate::{config, i18n, sys};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use std::{mem::zeroed, thread};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIconBuilder, TrayIconEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MsgWaitForMultipleObjectsEx, PeekMessageW, TranslateMessage, MSG,
    MWMO_INPUTAVAILABLE, PM_REMOVE, QS_ALLINPUT,
};

const TRAY_SYNC_INTERVAL: Duration = Duration::from_secs(10);

/// 32x32 icon drawn in code: three "monitors" (small, tall, small) on a dark tile.
fn make_icon() -> Option<Icon> {
    let (w, h) = (32usize, 32usize);
    let mut px = vec![0u8; w * h * 4];
    let put = |px: &mut Vec<u8>, x: usize, y: usize, c: [u8; 4]| {
        let i = (y * w + x) * 4;
        px[i..i + 4].copy_from_slice(&c);
    };
    for y in 0..h {
        for x in 0..w {
            // rounded tile
            let (cx, cy) = (x as i32 - 15, y as i32 - 15);
            let corner = cx.abs() > 11
                && cy.abs() > 11
                && (cx.abs() - 11).pow(2) + (cy.abs() - 11).pow(2) > 25;
            if !corner {
                put(&mut px, x, y, [30, 35, 39, 255]);
            }
        }
    }
    let bars: [(usize, usize, usize, usize); 3] =
        [(3, 11, 10, 21), (12, 7, 20, 25), (22, 11, 29, 21)];
    for (x0, y0, x1, y1) in bars {
        for y in y0..y1 {
            for x in x0..x1 {
                put(&mut px, x, y, [78, 201, 176, 255]);
            }
        }
    }
    Icon::from_rgba(px, w as u32, h as u32).ok()
}

pub fn spawn(sh: SharedRef, ok: Arc<AtomicBool>) {
    thread::spawn(move || {
        let (enabled, mut language) = {
            let shared = engine::lock(&sh);
            (shared.cfg.watcher_enabled, shared.cfg.language)
        };
        let open = MenuItem::new(i18n::text(language, "Open Sim Display"), true, None);
        let watch =
            CheckMenuItem::new(i18n::text(language, "Watch for games"), true, enabled, None);
        let restore = MenuItem::new(
            i18n::text(language, "Enable all monitors / restore layout"),
            true,
            None,
        );
        let quit = MenuItem::new(i18n::text(language, "Quit"), true, None);
        let menu = Menu::new();
        if menu
            .append_items(&[
                &open,
                &watch,
                &restore,
                &PredefinedMenuItem::separator(),
                &quit,
            ])
            .is_err()
        {
            engine::log(&sh, "tray: could not build menu");
            return;
        }
        let mut builder = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("Sim Display");
        if let Some(icon) = make_icon() {
            builder = builder.with_icon(icon);
        }
        let tray = match builder.build() {
            Ok(t) => t,
            Err(e) => {
                engine::log(&sh, format!("tray: could not create icon: {e}"));
                return;
            }
        };
        ok.store(true, Ordering::Relaxed);

        let (open_id, watch_id, restore_id, quit_id) = (
            open.id().clone(),
            watch.id().clone(),
            restore.id().clone(),
            quit.id().clone(),
        );
        let mut last_sync = Instant::now() - TRAY_SYNC_INTERVAL;
        let mut last_tip = String::new();
        let mut last_working_set_trim = Instant::now();
        let mut working_set_trim_failed = false;

        loop {
            unsafe {
                let mut msg: MSG = zeroed();
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            while let Ok(ev) = MenuEvent::receiver().try_recv() {
                if ev.id == open_id {
                    sys::show_main_window(true);
                } else if ev.id == watch_id {
                    let on = watch.is_checked();
                    let result = {
                        let mut g = engine::lock(&sh);
                        g.cfg.watcher_enabled = on;
                        config::save(&g.cfg)
                    };
                    engine::notify_changed(&sh);
                    if let Err(e) = result {
                        engine::log(&sh, format!("could not save watcher setting: {e:#}"));
                    }
                } else if ev.id == restore_id {
                    engine::send(&sh, Cmd::Revert);
                } else if ev.id == quit_id {
                    std::process::exit(0);
                }
            }
            while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
                if let TrayIconEvent::DoubleClick { .. } = ev {
                    sys::show_main_window(true);
                }
            }
            if last_sync.elapsed() >= TRAY_SYNC_INTERVAL {
                last_sync = Instant::now();
                let (on, status, current_language) = {
                    let g = engine::lock(&sh);
                    (g.cfg.watcher_enabled, g.status.clone(), g.cfg.language)
                };
                if current_language != language {
                    language = current_language;
                    open.set_text(i18n::text(language, "Open Sim Display"));
                    watch.set_text(i18n::text(language, "Watch for games"));
                    restore.set_text(i18n::text(language, "Enable all monitors / restore layout"));
                    quit.set_text(i18n::text(language, "Quit"));
                }
                if watch.is_checked() != on {
                    watch.set_checked(on);
                }
                let tip = format!("Sim Display - {}", i18n::status(language, &status));
                if tip != last_tip {
                    let _ = tray.set_tooltip(Some(tip.clone()));
                    last_tip = tip;
                }
            }
            if last_working_set_trim.elapsed() >= Duration::from_secs(30) {
                last_working_set_trim = Instant::now();
                if !sys::main_window_visible() {
                    match sys::trim_working_set() {
                        Ok(()) => working_set_trim_failed = false,
                        Err(error) if !working_set_trim_failed => {
                            engine::log(
                                &sh,
                                format!("could not reduce idle working set: {error:#}"),
                            );
                            working_set_trim_failed = true;
                        }
                        Err(_) => {}
                    }
                }
            }
            unsafe {
                let _ = MsgWaitForMultipleObjectsEx(
                    None,
                    TRAY_SYNC_INTERVAL.as_millis() as u32,
                    QS_ALLINPUT,
                    MWMO_INPUTAVAILABLE,
                );
            }
        }
    });
}
