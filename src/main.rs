use anyhow::{bail, Context, Result};
use sim_display::display::{self, Profile};
use sim_display::engine::RestoreResult;
use sim_display::{config, engine, sys, win_placement};
use std::sync::atomic::{AtomicBool, Ordering};
use std::{thread, time::Duration};
use windows::core::BOOL;
use windows::Win32::System::Console::{SetConsoleCtrlHandler, CTRL_BREAK_EVENT, CTRL_C_EVENT};

static STOP: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn on_console_event(event: u32) -> BOOL {
    STOP.store(true, Ordering::Release);
    if event != CTRL_C_EVENT && event != CTRL_BREAK_EVENT {
        // Windows ends the process when this returns; give `run` time to restore.
        thread::sleep(Duration::from_secs(10));
    }
    true.into()
}

fn install_stop_handler() -> Result<()> {
    unsafe { SetConsoleCtrlHandler(Some(on_console_event), true) }.context("install Ctrl+C handler")
}

fn print_layout(v: &[display::MonitorState]) {
    for m in v {
        println!(
            "{:<22} {}x{} @{}Hz  pos({},{})  scale {}%",
            m.name, m.width, m.height, m.refresh, m.x, m.y, m.scale
        );
    }
}

fn parse_res(s: &str) -> Result<(u32, u32)> {
    let (w, h) = s
        .split_once(['x', 'X'])
        .context("resolution must look like 1920x1080")?;
    Ok((w.parse()?, h.parse()?))
}

fn save_revert_if_missing() -> Result<bool> {
    let path = config::revert_path()?;
    if path.exists() {
        return Ok(false);
    }
    let prev = Profile {
        name: "previous".into(),
        monitors: display::capture()?,
        confirmed: true,
    };
    let windows = win_placement::capture_all();
    config::write_revert(&path, std::process::id(), "cli", prev, windows)?;
    Ok(true)
}

fn remove_revert_if_created(created: bool) {
    if created {
        if let Ok(path) = config::revert_path() {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn main() -> Result<()> {
    sim_display::init_process();
    let a: Vec<String> = std::env::args().skip(1).collect();
    match a.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["current"] => print_layout(&display::capture()?),
        ["list"] => {
            let cfg = config::load()?;
            for (n, p) in &cfg.profiles {
                println!("[{n}]");
                print_layout(&p.monitors);
            }
            for r in &cfg.rules {
                println!(
                    "rule: {} -> '{}' (revert: {}, isolate: {}, alt-tab restore: {}, window: {})",
                    r.exe,
                    r.profile,
                    r.revert_on_exit,
                    r.isolate,
                    r.restore_on_alt_tab,
                    r.window.is_some()
                );
            }
        }
        ["capture", name] => {
            let mut cfg = config::load()?;
            let p = Profile {
                name: name.to_string(),
                monitors: display::capture()?,
                confirmed: true,
            };
            print_layout(&p.monitors);
            cfg.profiles.insert(name.to_string(), p);
            config::save(&cfg)?;
            sys::notify_tray_sync();
            println!("saved '{name}'");
        }
        ["sim-triple", name, rest @ ..] if rest.len() <= 3 => {
            let mut cfg = config::load()?;
            let hz: u32 = rest.first().map(|s| s.parse()).transpose()?.unwrap_or(240);
            let (cw, ch) = rest
                .get(1)
                .map(|s| parse_res(s))
                .transpose()?
                .unwrap_or((1920, 1080));
            let (sw, sh) = rest
                .get(2)
                .map(|s| parse_res(s))
                .transpose()?
                .unwrap_or((cw, ch));
            let p = display::sim_triple_mixed(name, cw, ch, sw, sh, hz)?;
            print_layout(&p.monitors);
            cfg.profiles.insert(name.to_string(), p);
            config::save(&cfg)?;
            sys::notify_tray_sync();
            println!("saved '{name}'");
        }
        ["apply", name] => {
            let cfg = config::load()?;
            let p = cfg
                .profiles
                .get(*name)
                .with_context(|| format!("no profile '{name}'"))?;
            let created_revert = save_revert_if_missing()?;
            match display::apply(p) {
                Ok(true) => println!("applied '{name}'"),
                Ok(false) => {
                    remove_revert_if_created(created_revert);
                    println!("'{name}' was already active");
                }
                Err(e) => {
                    remove_revert_if_created(created_revert);
                    return Err(e);
                }
            }
        }
        ["isolate"] => {
            let created_revert = save_revert_if_missing()?;
            if let Err(e) = display::isolate(&display::primary_device_path()?) {
                remove_revert_if_created(created_revert);
                return Err(e);
            }
        }
        ["isolate", needle] => {
            let n = needle.to_lowercase();
            let m = display::enumerate()?
                .into_iter()
                .find(|m| {
                    m.friendly.to_lowercase().contains(&n) || m.gdi.to_lowercase().contains(&n)
                })
                .with_context(|| format!("no active monitor matches '{needle}'"))?;
            let created_revert = save_revert_if_missing()?;
            if let Err(e) = display::isolate(&m.device_path) {
                remove_revert_if_created(created_revert);
                return Err(e);
            }
            println!("kept {}", m.friendly);
        }
        ["restore"] => {
            let sh = engine::new_shared();
            let result = engine::restore_now(&sh);
            for line in &engine::lock(&sh).log {
                println!("{line}");
            }
            match result {
                RestoreResult::Restored => {}
                RestoreResult::NoSavedLayout { scaling_complete } => {
                    display::enable_all()?;
                    println!("no saved revert layout; enabled all monitors");
                    if !scaling_complete {
                        bail!("NVIDIA scaling recovery is incomplete");
                    }
                }
                RestoreResult::Incomplete => bail!("NVIDIA scaling recovery is incomplete"),
                RestoreResult::Failed => bail!("restore failed; recovery state was kept"),
            }
        }
        ["enable-all"] => {
            display::enable_all()?;
            if let Err(pid) = engine::discard_revert() {
                println!("kept revert.json: it belongs to running Sim Display process {pid}");
            }
            println!("all monitors on");
        }
        ["run"] => {
            if !sys::single_instance(false) {
                bail!("sim-display is already running");
            }
            install_stop_handler()?;
            let sh = engine::new_shared();
            let worker = engine::spawn(sh.clone());
            let mut seen = 0u64;
            while !STOP.load(Ordering::Acquire) {
                thread::sleep(Duration::from_millis(400));
                let g = engine::lock(&sh);
                let new = (g.log_count - seen) as usize;
                for l in g.log.iter().skip(g.log.len().saturating_sub(new)) {
                    println!("{l}");
                }
                seen = g.log_count;
            }
            println!("stopping; restoring displays");
            engine::request_stop();
            if worker.join().is_err() {
                eprintln!("engine thread ended unexpectedly");
            }
            if engine::has_valid_revert()
                || sim_display::nvapi::is_surround_active()
                || sim_display::nvapi::has_scaling_config_snapshot()
            {
                engine::revert_and_wait(&sh);
            }
        }
        _ => bail!(
            "usage: sim-display current | list | capture <name> | sim-triple <name> [hz] [WxH] [sideWxH] | apply <name> | restore | isolate [monitor] | enable-all | run"
        ),
    }
    Ok(())
}
