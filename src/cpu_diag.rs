use crate::engine::{self, SharedRef};
use anyhow::Context;
use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::{BufWriter, Write};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime};
use windows::core::HRESULT;
use windows::Win32::Foundation::ERROR_NO_MORE_FILES;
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
    let thread_id = unsafe { GetCurrentThreadId() };
    labels()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .insert(thread_id, label);
}

fn filetime_ticks(value: FILETIME) -> u64 {
    (u64::from(value.dwHighDateTime) << 32) | u64::from(value.dwLowDateTime)
}

fn thread_times() -> anyhow::Result<HashMap<u32, u64>> {
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) }
        .context("could not enumerate process threads")?;
    let process_id = unsafe { GetCurrentProcessId() };
    let mut times = HashMap::new();
    let result = (|| {
        let mut entry = THREADENTRY32 {
            dwSize: std::mem::size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        unsafe { Thread32First(snapshot, &mut entry) }.context("Thread32First failed")?;
        loop {
            if entry.th32OwnerProcessID == process_id {
                let thread_id = entry.th32ThreadID;
                if let Ok(handle) =
                    unsafe { OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, thread_id) }
                {
                    let mut creation = FILETIME::default();
                    let mut exit = FILETIME::default();
                    let mut kernel = FILETIME::default();
                    let mut user = FILETIME::default();
                    if unsafe {
                        GetThreadTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user)
                    }
                    .is_ok()
                    {
                        times.insert(thread_id, filetime_ticks(kernel) + filetime_ticks(user));
                    }
                    let _ = unsafe { CloseHandle(handle) };
                }
            }

            match unsafe { Thread32Next(snapshot, &mut entry) } {
                Ok(()) => {}
                Err(error)
                    if error.code() == HRESULT::from_components(1, 7, ERROR_NO_MORE_FILES.0) =>
                {
                    break
                }
                Err(error) => return Err(error).context("Thread32Next failed"),
            }
        }
        Ok(())
    })();
    let _ = unsafe { CloseHandle(snapshot) };
    result?;
    Ok(times)
}

fn sample_loop(sh: SharedRef, path: std::path::PathBuf) -> anyhow::Result<()> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .open(&path)
        .with_context(|| format!("could not create {}", path.display()))?;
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
            let labels = labels().lock().unwrap_or_else(|error| error.into_inner());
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

        writeln!(
            output,
            "\n{} ({} ms):",
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
            elapsed.as_millis()
        )?;
        writeln!(output, "process_total_cpu={total_process_percent:.2}%")?;
        for (id, label, ticks) in rows {
            let cpu_ms = ticks as f64 / 10_000.0;
            let process_percent = if elapsed_ticks > 0.0 {
                cpu_ms * 10_000.0 / elapsed_ticks / logical_processors as f64 * 100.0
            } else {
                0.0
            };
            writeln!(
                output,
                "thread={id} label={label} cpu_ms={cpu_ms:.1} process_cpu={process_percent:.2}%"
            )?;
        }
        output.flush()?;
        previous = current;
        previous_at = now;
    }
}

pub fn start_if_enabled(sh: SharedRef) {
    if std::env::var_os("SIM_DISPLAY_CPU_DIAGNOSTICS").is_none() {
        return;
    }
    let path = std::env::temp_dir().join("sim-display-cpu-diagnostic.log");
    let worker_path = path.clone();
    let worker_sh = sh.clone();
    if let Err(error) = thread::Builder::new()
        .name("sim-display-cpu-diagnostic".into())
        .spawn(move || {
            if let Err(error) = sample_loop(worker_sh.clone(), worker_path) {
                engine::log(&worker_sh, format!("CPU diagnostic stopped: {error:#}"));
            }
        })
    {
        engine::log(&sh, format!("could not start CPU diagnostics: {error:#}"));
    } else {
        engine::log(
            &sh,
            format!("CPU diagnostics writing samples to {}", path.display()),
        );
    }
}
