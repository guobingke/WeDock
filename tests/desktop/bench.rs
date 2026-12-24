//! cargo test --release --locked --offline --features desktop-tests --test desktop bench::two_wechat -- --ignored --nocapture --test-threads=1
//! Isolated desktop: measure the host process only, not GPU presentation or the mocks.
use super::*;
use windows_sys::Win32::System::ProcessStatus::{
    K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX,
};

const STARTS: usize = 5;
const SWITCHES: usize = 1000;

fn percentile(sorted: &[Duration], pct: usize) -> Duration {
    sorted[(sorted.len() * pct).div_ceil(100) - 1]
}

fn cpu_percent(ticks: u64, duration: Duration) -> f64 {
    // GetProcessTimes counts 100 ns ticks. 100% means one logical core.
    ticks as f64 / 100_000.0 / duration.as_secs_f64()
}

#[test]
#[ignore = "synchronous hover/paint cost and renderer switching on a private desktop"]
fn rail_interaction() {
    test_desktop("rail-perf", |exe, mock, label| unsafe {
        let a = spawn(mock, "--exact mock_window", label);
        let b = spawn(mock, "--exact mock_window", label);
        let mocks = [
            find(&a, w!("Qt51514QWindowIcon")),
            find(&b, w!("Qt51514QWindowIcon")),
        ];
        let app = spawn(exe, "", label);
        let host = ready(&app, exe, mocks);
        let windows = [0, 1].map(|i| send(host, QUERY_STATE, 7, i) as HWND);
        for w in windows {
            send(w, MOCK_SESSIONS, 4, 0);
            assert_eq!(send(w, MOCK_SUB_RENDER, 3, 0), 0);
        }
        wait_for("private renderer", || {
            windows.iter().any(|&w| GetAncestor(w, GA_ROOT) != host)
        });
        let pts = [hit_pt(host, 1, 0), hit_pt(host, 1, 1)];
        assert!(pts.iter().all(|&p| p >= 0));
        for round in 0..3 {
            let mut frames = Vec::new();
            let ticks = cpu_ticks(&app);
            for i in 0..160 {
                let start = Instant::now();
                send(host, WM_MOUSEMOVE, 0, pts[i % 2]);
                send(host, WM_PAINT, 0, 0);
                frames.push(start.elapsed());
            }
            let cost = cpu_ticks(&app) - ticks;
            frames.sort_unstable();
            println!(
                "rail round={round} p50_us={} p95_us={} cpu_ms={:.1}",
                percentile(&frames, 50).as_micros(),
                percentile(&frames, 95).as_micros(),
                cost as f64 / 10000.
            );
        }
        let mut current = active_idx(host) as usize;
        let mut samples = Vec::new();
        for _ in 0..100 {
            current ^= 1;
            samples.push(switch(host, windows, current));
        }
        samples.sort_unstable();
        println!(
            "renderer_switch p50_us={} p95_us={}",
            percentile(&samples, 50).as_micros(),
            percentile(&samples, 95).as_micros()
        );
        let mut restores = Vec::new();
        for _ in 0..20 {
            ShowWindowAsync(host, SW_HIDE);
            wait_for("both renderers parked", || {
                IsWindowVisible(host) == 0
                    && windows.iter().all(|&wx| GetAncestor(wx, GA_ROOT) != host)
            });
            let start = Instant::now();
            send(host, WM_COMMAND, 207, 0);
            send(host, WM_PAINT, 0, 0);
            while IsWindowVisible(host) == 0
                || !in_host(host, windows[current])
                || in_host(host, windows[current ^ 1])
            {
                assert!(
                    start.elapsed() < Duration::from_secs(4),
                    "restore account {current}"
                );
                thread::yield_now();
            }
            send(windows[current], WM_NULL, 0, 0);
            restores.push(start.elapsed());
        }
        restores.sort();
        println!(
            "restore p50_us={} p95_us={}",
            percentile(&restores, 50).as_micros(),
            percentile(&restores, 95).as_micros()
        );
        send(host, WM_COMMAND, 202, 0);
        assert_eq!(WaitForSingleObject(app.0.hProcess, 4000), WAIT_OBJECT_0);
    });
}

#[test]
fn benchmark_statistics() {
    let samples = (1..=1000).map(Duration::from_micros).collect::<Vec<_>>();
    assert_eq!(percentile(&samples, 50), Duration::from_micros(500));
    assert_eq!(percentile(&samples, 95), Duration::from_micros(950));
    assert_eq!(percentile(&samples[..3], 50), Duration::from_micros(2));
    assert_eq!(cpu_percent(1_000_000, Duration::from_secs(10)), 1.0);
}

unsafe fn cpu_ticks(app: &Process) -> u64 {
    let mut created = FILETIME::default();
    let mut exited = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    assert_ne!(
        GetProcessTimes(
            app.0.hProcess,
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user
        ),
        0
    );
    let ticks = |t: FILETIME| ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64;
    ticks(user) + ticks(kernel)
}

unsafe fn resources(app: &Process, stage: &str) {
    let process = app.0.hProcess;
    let mut handles = 0;
    let mut counters = PROCESS_MEMORY_COUNTERS_EX {
        cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        ..Default::default()
    };
    assert_ne!(GetProcessHandleCount(process, &mut handles), 0);
    assert_ne!(
        K32GetProcessMemoryInfo(process, (&raw mut counters).cast(), counters.cb),
        0
    );
    println!(
        "BENCH {stage} handles={handles} gdi={} user={} rss_kib={} private_kib={}",
        GetGuiResources(process, GR_GDIOBJECTS),
        GetGuiResources(process, GR_USEROBJECTS),
        counters.WorkingSetSize / 1024,
        counters.PrivateUsage / 1024
    );
}

unsafe fn idle(app: &Process, host: HWND, visible: bool) {
    let phase = if visible { "visible" } else { "hidden" };
    thread::sleep(Duration::from_secs(2));
    assert_eq!(IsWindowVisible(host) != 0, visible);
    let start = Instant::now();
    let ticks = cpu_ticks(app);
    thread::sleep(Duration::from_secs(10));
    let delta = cpu_ticks(app) - ticks;
    let elapsed = start.elapsed();
    assert_eq!(WaitForSingleObject(app.0.hProcess, 0), WAIT_TIMEOUT);
    assert_eq!(IsWindowVisible(host) != 0, visible);
    println!(
        "BENCH {phase} idle_s={:.3} cpu_ms={:.3} single_core_pct={:.4}",
        elapsed.as_secs_f64(),
        delta as f64 / 10_000.0,
        cpu_percent(delta, elapsed)
    );
    resources(app, phase);
}

// Start from a new process and portable configuration, not a flushed OS file cache.
unsafe fn ready(app: &Process, exe: &Path, windows: [HWND; 2]) -> HWND {
    let class = utf(&format!(
        "{}.Host",
        exe.file_stem().unwrap().to_string_lossy()
    ));
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) {
        let host = FindWindowW(class.as_ptr(), null());
        let mut pid = 0;
        if !host.is_null()
            && GetWindowThreadProcessId(host, &mut pid) != 0
            && pid == app.0.dwProcessId
            && windows.iter().all(|&w| GetAncestor(w, GA_ROOT) == host)
            && windows.iter().any(|&w| in_host(host, w))
            && list_count(host) == 2
            && matches!(active_idx(host), 0 | 1)
        {
            return host;
        }
        thread::sleep(Duration::from_millis(1));
    }
    panic!("host did not attach both mocks");
}

unsafe fn switch(host: HWND, windows: [HWND; 2], index: usize) -> Duration {
    let start = Instant::now();
    send(host, WM_APP + 4, index, 0);
    // SELECT can be reposted during layout. Confirm the actual top pane and
    // an acknowledgement from the selected window, not just host dispatch.
    while active_idx(host) != index as isize
        || !in_host(host, windows[index])
        || in_host(host, windows[index ^ 1])
    {
        assert!(
            start.elapsed() < Duration::from_secs(4),
            "switch to {index}"
        );
        thread::yield_now();
    }
    send(windows[index], WM_NULL, 0, 0);
    start.elapsed()
}

unsafe fn profile(app: &Process, host: HWND, mocks: [HWND; 2]) {
    let windows = [0, 1].map(|i| send(host, QUERY_STATE, 7, i) as HWND);
    assert!(mocks.iter().all(|w| windows.contains(w)));
    let mut next = active_idx(host) as usize;
    for _ in 0..20 {
        next ^= 1;
        switch(host, windows, next);
    }
    idle(app, host, true);
    assert_eq!(active_idx(host), next as isize);
    let mut samples = Vec::with_capacity(SWITCHES);
    let ticks = cpu_ticks(app);
    for _ in 0..SWITCHES {
        next ^= 1;
        samples.push(switch(host, windows, next));
    }
    let delta = cpu_ticks(app) - ticks;
    samples.sort_unstable();
    println!(
        "BENCH switches={SWITCHES} p50_us={} p95_us={} cpu_ms={:.3}",
        percentile(&samples, 50).as_micros(),
        percentile(&samples, 95).as_micros(),
        delta as f64 / 10_000.0
    );
    thread::sleep(Duration::from_secs(2));
    resources(app, "after_switches");
    ShowWindowAsync(host, SW_HIDE);
    wait_for("hidden host", || IsWindowVisible(host) == 0);
    idle(app, host, false);
}

#[test]
#[ignore = "release performance comparison; takes at least 26 seconds"]
fn two_wechat() {
    let mut starts = Vec::with_capacity(STARTS);
    for n in 1..=STARTS {
        test_desktop(&format!("perf-{n}"), |exe, mock, label| unsafe {
            let settings = exe.with_extension("json");
            fs::write(
                &settings,
                r#"{"wechat_compat":true,"auto_attach_authorized":true,"auto_check_update":false}"#,
            )
            .unwrap();
            let a = spawn(mock, "--exact mock_window", label);
            let b = spawn(mock, "--exact mock_window", label);
            let mocks = [
                find(&a, w!("Qt51514QWindowIcon")),
                find(&b, w!("Qt51514QWindowIcon")),
            ];
            let start = Instant::now();
            let app = spawn(exe, "", label);
            let host = ready(&app, exe, mocks);
            starts.push(start.elapsed());
            if n == STARTS {
                println!("BENCH startup={starts:?} dpi={}", GetDpiForWindow(host));
                starts.sort_unstable();
                println!(
                    "BENCH startup_p50_ms={:.3}",
                    percentile(&starts, 50).as_secs_f64() * 1000.0
                );
                profile(&app, host, mocks);
            }
            send(host, WM_COMMAND, 202, 0);
            assert_eq!(WaitForSingleObject(app.0.hProcess, 4000), WAIT_OBJECT_0);
            for w in mocks {
                assert_eq!(GetAncestor(w, GA_ROOT), w);
                PostMessageW(w, WM_CLOSE, 0, 0);
            }
            drop((a, b));
            fs::remove_file(settings).unwrap();
        });
    }
}

#[test]
#[ignore = "hardware renderer idle regression; runs on an isolated desktop"]
fn two_wechat_hw_compat() {
    test_desktop("perf-hw", |exe, mock, label| unsafe {
        let a = spawn(mock, "--exact mock_window", label);
        let b = spawn(mock, "--exact mock_window", label);
        let mocks = [
            find(&a, w!("Qt51514QWindowIcon")),
            find(&b, w!("Qt51514QWindowIcon")),
        ];
        for wx in mocks {
            send(wx, MOCK_SESSIONS, 4, 0);
        }
        let app = spawn(exe, "", label);
        let host = ready(&app, exe, mocks);
        for wx in mocks {
            assert_ne!(
                SetPropW(GetParent(wx), w!("WeDock.Test.Prints"), 1 as HANDLE),
                0
            );
            assert_eq!(send(wx, MOCK_SUB_RENDER, 3, 0), 0);
        }
        let prints = |w| GetPropW(GetParent(w), w!("WeDock.Test.Prints")) as usize;
        for visible in [true, false] {
            if !visible {
                ShowWindowAsync(host, SW_HIDE);
            }
            let isolated = if visible { 1 } else { 2 };
            wait_for("private surfaces", || {
                mocks
                    .iter()
                    .filter(|&&w| GetAncestor(w, GA_ROOT) != host)
                    .count()
                    == isolated
            });
            thread::sleep(Duration::from_secs(2));
            let before = mocks.map(prints);
            let ticks = cpu_ticks(&app);
            let start = Instant::now();
            thread::sleep(Duration::from_secs(5));
            let cpu = cpu_percent(cpu_ticks(&app) - ticks, start.elapsed());
            let frames = [0, 1].map(|i| prints(mocks[i]) - before[i]);
            println!(
                "BENCH hw visible={visible} single_core_pct={cpu:.3} print_calls_5s={frames:?}"
            );
            for (i, w) in mocks.into_iter().enumerate() {
                if GetAncestor(w, GA_ROOT) == host {
                    assert_eq!(frames[i], 0, "never print the active pane");
                } else {
                    assert!(
                        (1..=15).contains(&frames[i]),
                        "unexpected idle polling: {frames:?}"
                    );
                }
            }
        }
        send(host, WM_COMMAND, 202, 0);
        assert_eq!(WaitForSingleObject(app.0.hProcess, 4000), WAIT_OBJECT_0);
    });
}
