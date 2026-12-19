use anyhow::{bail, Context, Result};
use sim_display::display::{self, Profile};
use sim_display::{config, engine, sys, win_placement};
use std::{thread, time::Duration};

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
            let mut exited_surround = false;
            let surround_known_inactive = match sim_display::nvapi::disable_surround() {
                Ok(true) => {
                    sim_display::nvapi::wait_until_surround_inactive(Duration::from_secs(10))?;
                    exited_surround = true;
                    true
                }
                Ok(false) => true,
                Err(e) => {
                    if sim_display::nvapi::is_surround_active() {
                        bail!("could not exit NVIDIA Surround (keeping recovery state): {e:#}");
                    }
                    true
                }
            };
            let should_restore_scaling = exited_surround
                || (surround_known_inactive && sim_display::nvapi::has_scaling_config_snapshot());
            let path = config::revert_path()?;
            let saved_rf = match std::fs::read(&path) {
                Ok(bytes) => Some(
                    config::parse_revert_bytes(&bytes)
                        .context("revert.json could not be parsed")?,
                ),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(e.into()),
            };
            let mut apply_result = if let Some(rf) = &saved_rf {
                display::apply_best_effort(&rf.profile).map(|_| ())
            } else {
                display::enable_all()
            };
            let mut restarted_adapter = false;
            let mut scaling_complete = true;
            if should_restore_scaling {
                match sim_display::nvapi::restore_scaling_config() {
                    Ok(true) => {
                        restarted_adapter = true;
                        println!("restored NVIDIA Display/GPU scaling selection");
                    }
                    Ok(false) => {}
                    Err(e) => {
                        scaling_complete = false;
                        eprintln!("could not restore NVIDIA Display/GPU scaling selection: {e:#}");
                    }
                }
                match sim_display::nvapi::restore_display_scaling() {
                    Ok(Some(true)) => println!("restored NVIDIA display scaling mode"),
                    Ok(Some(false)) => {}
                    Ok(None) => {
                        scaling_complete = false;
                        eprintln!(
                            "could not restore NVIDIA scaling mode: the driver does not expose a display scaling setter"
                        );
                    }
                    Err(e) => {
                        scaling_complete = false;
                        eprintln!("could not restore NVIDIA scaling mode: {e:#}");
                    }
                }
            }
            if restarted_adapter {
                if let Err(e) = &apply_result {
                    eprintln!("initial layout apply failed before adapter restart: {e:#}");
                }
                apply_result = match &saved_rf {
                    Some(rf) => display::apply_best_effort(&rf.profile).map(|_| ()),
                    None => display::enable_all(),
                };
            }
            apply_result?;
            if let Some(rf) = saved_rf {
                if !rf.windows.is_empty() {
                    if should_restore_scaling {
                        let settle_ms = if restarted_adapter { 1200 } else { 600 };
                        thread::sleep(Duration::from_millis(settle_ms));
                    }
                    let _ = win_placement::restore_all(&rf.windows);
                }
                if scaling_complete {
                    match std::fs::remove_file(&path) {
                        Ok(()) => {}
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                        Err(e) => eprintln!("could not remove revert.json: {e}"),
                    }
                    println!("restored previous layout");
                } else {
                    eprintln!(
                        "previous layout restored, but NVIDIA scaling recovery is incomplete; revert.json kept"
                    );
                }
            } else if scaling_complete {
                println!("no saved revert layout; enabled all monitors");
            } else {
                eprintln!(
                    "no saved revert layout; enabled all monitors, but NVIDIA scaling recovery is incomplete"
                );
            }
        }
        ["enable-all"] => {
            display::enable_all()?;
            if let Ok(path) = config::revert_path() {
                let _ = std::fs::remove_file(path);
            }
            println!("all monitors on");
        }
        ["run"] => {
            if !sys::single_instance(false) {
                bail!("sim-display is already running");
            }
            let sh = engine::new_shared();
            engine::spawn(sh.clone());
            let mut seen = 0u64;
            loop {
                thread::sleep(Duration::from_millis(400));
                let g = engine::lock(&sh);
                let new = (g.log_count - seen) as usize;
                for l in g.log.iter().skip(g.log.len().saturating_sub(new)) {
                    println!("{l}");
                }
                seen = g.log_count;
            }
        }
        _ => bail!(
            "usage: sim-display current | list | capture <name> | sim-triple <name> [hz] [WxH] [sideWxH] | apply <name> | restore | isolate [monitor] | enable-all | run"
        ),
    }
    Ok(())
}
