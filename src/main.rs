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
            let exited_surround = match sim_display::nvapi::disable_surround() {
                Ok(true) => {
                    sim_display::nvapi::wait_until_surround_inactive(Duration::from_secs(4))?;
                    true
                }
                Ok(false) => false,
                Err(e) => {
                    if sim_display::nvapi::is_surround_active() {
                        eprintln!("could not exit NVIDIA Surround: {e:#}");
                    }
                    false
                }
            };
            let path = config::revert_path()?;
            let apply_result = if path.exists() {
                (|| -> Result<()> {
                    let bytes = std::fs::read(&path)?;
                    let rf = config::parse_revert_bytes(&bytes)
                        .context("revert.json could not be parsed")?;
                    let _ = display::apply_best_effort(&rf.profile)?;
                    if !rf.windows.is_empty() {
                        let _ = win_placement::restore_all(&rf.windows);
                    }
                    let _ = std::fs::remove_file(&path);
                    println!("restored previous layout");
                    Ok(())
                })()
            } else {
                display::enable_all()?;
                println!("no saved revert layout; enabled all monitors");
                Ok(())
            };
            if exited_surround {
                match sim_display::nvapi::restore_display_scaling() {
                    Ok(Some(true)) => println!("restored NVIDIA display scaling mode"),
                    Ok(Some(false)) => {}
                    Ok(None) => eprintln!(
                        "could not restore NVIDIA scaling mode: the driver does not expose a display scaling setter"
                    ),
                    Err(e) => eprintln!("could not restore NVIDIA scaling mode: {e:#}"),
                }
            }
            apply_result?;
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
