use sim_display::engine::{self, SharedRef};
use sim_display::updater::{self, ReleaseInfo};
use sim_display::{sys, tray};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

pub struct UpdateShared {
    pub check_now: bool,
    pub install_req: Option<(ReleaseInfo, bool)>,
    pub checking: bool,
    pub installing: bool,
    pub available: Option<ReleaseInfo>,
    pub status: Option<String>,
    pub startup_checked: bool,
    pub auto_failed_version: Option<String>,
    pub wake_requested: bool,
}

pub type UpdateHandle = Arc<(Mutex<UpdateShared>, Condvar)>;

pub fn new_update_handle() -> UpdateHandle {
    Arc::new((
        Mutex::new(UpdateShared {
            check_now: false,
            install_req: None,
            checking: false,
            installing: false,
            available: None,
            status: None,
            startup_checked: false,
            auto_failed_version: None,
            wake_requested: false,
        }),
        Condvar::new(),
    ))
}

fn foreign_fullscreen_active() -> bool {
    let Some((hwnd, pid)) = sim_display::focus::foreground() else {
        return false;
    };
    pid != std::process::id() && sim_display::focus::fullscreen_monitor(hwnd).is_some()
}

fn can_auto_update(shared: &SharedRef) -> bool {
    engine::lock(shared).status == "idle" && !foreign_fullscreen_active()
}

pub fn spawn_update_worker(shared: SharedRef, tray_ok: Arc<AtomicBool>, updates: UpdateHandle) {
    std::thread::spawn(move || {
        sim_display::cpu_diag::register_current_thread("updater");
        let (lock, cvar) = &*updates;
        {
            let st = lock.lock().unwrap_or_else(|e| e.into_inner());
            let _ = cvar.wait_timeout(st, Duration::from_secs(3));
        }
        loop {
            let (check_updates, auto_update) = {
                let g = engine::lock(&shared);
                (g.cfg.check_updates, g.cfg.auto_update)
            };
            let is_idle = can_auto_update(&shared);

            let (do_install, do_check, silent) = {
                let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(req) = st.install_req.take() {
                    if engine::lock(&shared).status == "idle" {
                        st.installing = true;
                        st.status = Some("Downloading and verifying update...".into());
                        (Some(req), false, false)
                    } else {
                        st.status = Some("Exit the active game before installing updates.".into());
                        (None, false, false)
                    }
                } else if st.check_now {
                    st.check_now = false;
                    st.checking = true;
                    st.auto_failed_version = None;
                    st.status = Some("Checking for updates...".into());
                    (None, true, false)
                } else if !st.startup_checked && check_updates {
                    st.startup_checked = true;
                    st.checking = true;
                    (None, true, true)
                } else if let Some(rel) = st.available.clone().filter(|rel| {
                    auto_update
                        && is_idle
                        && st.auto_failed_version.as_deref() != Some(rel.version.as_str())
                }) {
                    st.installing = true;
                    st.status = Some("Downloading and verifying update...".into());
                    (Some((rel, sys::has_ui_window())), false, false)
                } else {
                    (None, false, false)
                }
            };

            if let Some((rel, reopen_gui)) = do_install {
                let reopen = reopen_gui || sys::has_ui_window();
                engine::log(&shared, format!("downloading Sim Display v{}", rel.version));
                match updater::download_and_install(&rel, reopen) {
                    Ok(()) => {
                        sys::close_ui_window();
                        if tray_ok.load(Ordering::Acquire) {
                            tray::request_quit_without_revert();
                            tray::wait_for_shutdown(Duration::from_secs(5));
                        }
                        sim_display::instant_replay::close_session();
                        std::process::exit(0);
                    }
                    Err(e) => {
                        engine::log(&shared, format!("update failed: {e:#}"));
                        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                        st.installing = false;
                        st.auto_failed_version = Some(rel.version.clone());
                        st.status = Some(format!("Update failed: {e:#}"));
                    }
                }
                continue;
            }

            if do_check {
                let res = updater::check_latest().map_err(|e| format!("{e:#}"));
                let mut auto_rel = None;
                {
                    let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                    st.checking = false;
                    match res {
                        Ok(Some(rel)) => {
                            engine::log(&shared, format!("update available: v{}", rel.version));
                            st.status = Some(format!("v{}", rel.version));
                            st.available = Some(rel.clone());
                            if auto_update
                                && can_auto_update(&shared)
                                && st.auto_failed_version.as_deref() != Some(rel.version.as_str())
                            {
                                auto_rel = Some(rel);
                            }
                        }
                        Ok(None) => {
                            if !silent {
                                st.status = Some("Up to date".into());
                            }
                        }
                        Err(e) => {
                            if !silent {
                                st.status = Some(format!("Update check failed: {e}"));
                            }
                        }
                    }
                }
                if let Some(rel) = auto_rel {
                    let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                    st.install_req = Some((rel, sys::has_ui_window()));
                    continue;
                }
            }

            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            if st.install_req.is_some() || st.check_now || st.wake_requested {
                st.wake_requested = false;
                continue;
            }
            drop(cvar.wait(st).unwrap_or_else(|e| e.into_inner()));
        }
    });
}
