#[cfg(not(feature = "cpu-diag"))]
use crate::engine::SharedRef;

#[cfg(not(feature = "cpu-diag"))]
pub fn register_current_thread(_label: &'static str) {}

#[cfg(not(feature = "cpu-diag"))]
pub fn start_if_enabled(_sh: SharedRef) {}

#[cfg(feature = "cpu-diag")]
mod enabled {
    use crate::engine::{self, SharedRef};
    use anyhow::Context;
    use std::collections::HashMap;
    use std::fs::OpenOptions;
    use std::io::{BufWriter, Write};
    use std::sync::{Mutex, OnceLock};
    use std::thread;
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::{CloseHandle, FILETIME};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32,
    };
    use windows::Win32::System::Threading::{
        GetCurrentProcessId, GetCurrentThreadId, GetThreadTimes, OpenThread,
        THREAD_QUERY_LIMITED_INFORMATION,
    };

    const SAMPLE_INTERVAL: Duration = Duration::from_secs(5);

    static THREAD_LABELS: OnceLock<Mutex<HashMap<u32, &'static str>>> = OnceLock::new();

    fn labels() -> &'static Mutex<HashMap<u32, &'static str>> {
        THREAD_LABELS.get_or_init(|| Mutex::new(HashMap::new()))
    }

    pub fn register_current_thread(label: &'static str) {
        let tid = unsafe { GetCurrentThreadId() };
        labels()
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(tid, label);
    }

    fn filetime_to_u64(ft: FILETIME) -> u64 {
        ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
    }

    fn thread_times() -> anyhow::Result<HashMap<u32, u64>> {
        let process_id = unsafe { GetCurrentProcessId() };
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) }
            .context("CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD)")?;

        let result = (|| -> anyhow::Result<HashMap<u32, u64>> {
            let mut times = HashMap::new();
            let mut entry = THREADENTRY32 {
                dwSize: std::mem::size_of::<THREADENTRY32>() as u32,
                ..Default::default()
            };
            if unsafe { Thread32First(snapshot, &mut entry) }.is_err() {
                return Ok(times);
            }
            loop {
                if entry.th32OwnerProcessID == process_id {
                    let thread_id = entry.th32ThreadID;
                    if let Ok(handle) =
                        unsafe { OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, thread_id) }
                    {
                        let mut created = FILETIME::default();
                        let mut exited = FILETIME::default();
                        let mut kernel = FILETIME::default();
                        let mut user = FILETIME::default();
                        if unsafe {
                            GetThreadTimes(
                                handle,
                                &mut created,
                                &mut exited,
                                &mut kernel,
                                &mut user,
                            )
                        }
                        .is_ok()
                        {
                            times.insert(
                                thread_id,
                                filetime_to_u64(kernel).saturating_add(filetime_to_u64(user)),
                            );
                        }
                        unsafe {
                            let _ = CloseHandle(handle);
                        }
                    }
                }
                if unsafe { Thread32Next(snapshot, &mut entry) }.is_err() {
                    break;
                }
            }
            Ok(times)
        })();

        unsafe {
            let _ = CloseHandle(snapshot);
        }
        result
    }

    fn run(sh: SharedRef, path: std::path::PathBuf) -> anyhow::Result<()> {
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&path)
            .with_context(|| format!("open {}", path.display()))?;
        let mut output = BufWriter::new(file);
        let logical_processors = thread::available_parallelism()
            .map(|count| count.get())
            .unwrap_or(1);
        writeln!(
            output,
            "Sim Display thread CPU samples; {} logical processors; process-normalized CPU is percent of total machine capacity.",
            logical_processors
        )?;
        writeln!(
            output,
            "Sample interval: {} seconds",
            SAMPLE_INTERVAL.as_secs()
        )?;
        output.flush()?;

        register_current_thread("cpu-diagnostic");
        let mut previous = thread_times()?;
        let mut previous_at = Instant::now();
        loop {
            thread::sleep(SAMPLE_INTERVAL);
            let now = Instant::now();
            let current = match thread_times() {
                Ok(times) => times,
                Err(error) => {
                    writeln!(output, "sample failed: {error:#}")?;
                    output.flush()?;
                    engine::log(&sh, format!("CPU diagnostic sample failed: {error:#}"));
                    continue;
                }
            };
            let elapsed = now.duration_since(previous_at);
            let elapsed_ticks = elapsed.as_nanos() as f64 / 100.0;
            let mut rows: Vec<_> = {
                let mut labels = labels().lock().unwrap_or_else(|error| error.into_inner());
                labels.retain(|id, _| current.contains_key(id));
                current
                    .iter()
                    .filter_map(|(id, ticks)| {
                        let delta = ticks.checked_sub(*previous.get(id)?)?;
                        Some((*id, labels.get(id).copied().unwrap_or("other"), delta))
                    })
                    .collect()
            };
            rows.sort_unstable_by_key(|row| std::cmp::Reverse(row.2));
            let total_ticks: u64 = rows.iter().map(|row| row.2).sum();
            let total_process_percent = if elapsed_ticks > 0.0 {
                total_ticks as f64 / elapsed_ticks / logical_processors as f64 * 100.0
            } else {
                0.0
            };
            let status = engine::lock(&sh).status.clone();
            writeln!(
                output,
                "elapsed={:.2}s status={} total_process_cpu={:.3}%",
                elapsed.as_secs_f64(),
                status,
                total_process_percent
            )?;
            for (tid, label, delta) in rows {
                if delta == 0 {
                    continue;
                }
                let cpu_ms = delta as f64 / 10_000.0;
                let process_percent = if elapsed_ticks > 0.0 {
                    delta as f64 / elapsed_ticks / logical_processors as f64 * 100.0
                } else {
                    0.0
                };
                writeln!(
                    output,
                    "  tid={tid} label={label} cpu_ms={cpu_ms:.2} process_cpu={process_percent:.3}%"
                )?;
            }
            output.flush()?;
            previous = current;
            previous_at = now;
        }
    }

    fn is_diagnostics_enabled() -> bool {
        std::env::var("SIM_DISPLAY_CPU_DIAGNOSTICS")
            .ok()
            .is_some_and(|v| {
                matches!(
                    v.trim().to_ascii_lowercase().as_str(),
                    "1" | "true" | "yes" | "on"
                )
            })
    }

    pub fn start_if_enabled(sh: SharedRef) {
        if !is_diagnostics_enabled() {
            return;
        }
        let path = crate::config::dir()
            .unwrap_or_else(|_| std::env::temp_dir())
            .join("cpu-diagnostic.log");
        let worker_path = path.clone();
        let worker_sh = sh.clone();
        if let Err(error) = thread::Builder::new()
            .name("sim-display-cpu-diagnostic".into())
            .spawn(move || {
                if let Err(error) = run(worker_sh.clone(), worker_path) {
                    engine::log(&worker_sh, format!("CPU diagnostic stopped: {error:#}"));
                }
            })
        {
            engine::log(&sh, format!("could not start CPU diagnostic: {error}"));
            return;
        }
        engine::log(
            &sh,
            format!("CPU diagnostic logging enabled -> {}", path.display()),
        );
    }
}

#[cfg(feature = "cpu-diag")]
pub use enabled::{register_current_thread, start_if_enabled};
