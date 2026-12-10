//! Hot-reload proof (hot build only). Run from the repository root with
//! target\hot on PATH, after `tools/hot.ps1 -Action build`:
//!   hot_reload reload            the submit thread's job function (`queue::hot_submit::go`) through its
//!                                slot: built in, from the built image, then from an image of an edited
//!                                hot module rebuilt by `tools/hot.ps1 -Action reload`
//!   hot_reload refuse <foreign>  stages the built image, then offers one built against another runtime build
//!   hot_reload play             exercises launcher patch requests using native present boundaries and no GPU

#[cfg(all(windows, victory_hot))]
fn main() {

    use std::sync::atomic::Ordering::{Acquire, Relaxed};
    use std::time::{Duration, Instant};
    use victory_runtime::hot;
    use victory_runtime::victory_gpu::hot as live;
    use victory_runtime::victory_gpu::queue::behind::{FORCED, Job, STATS};
    use victory_runtime::victory_gpu::queue::{self, hot_submit};

    let args: Vec<String> = std::env::args().collect();
    let built = std::path::PathBuf::from("target/hot/victory_hot.dll");
    let forced = || STATS[FORCED].load(Relaxed);
    let generation = || live::GENERATION.load(Acquire);
    let go = || hot_submit::go(Job::Wait(0, 0), false);
    let wait_staged = |limit: Duration| {
        let waited = Instant::now();
        while !live::staged() && waited.elapsed() < limit {
            std::thread::sleep(Duration::from_millis(20));
        }
        waited.elapsed()
    };

    println!("runtime identity {:016x}, {} reloadable functions", hot::IDENTITY, live::hot_entries().len());
    assert_eq!(live::hot_entries().len(), 5);

    go();
    println!("built-in: generation {}, counter {}", generation(), forced());
    assert_eq!((generation(), forced()), (0, 0));

    match args.get(1).map(String::as_str) {
        Some("reload") => {
            hot::poll(&built);
            assert!(live::staged(), "the built image was not staged");
            go();
            assert_eq!(generation(), 0, "swapped before a present");
            live::at_present();
            go();
            println!("built image: generation {}, counter {}", generation(), forced());
            assert_eq!((generation(), forced()), (1, 0));
            assert!(queue::forces());

            hot::watch(built.clone());
            let source = "crates/victory-gpu/src/queue/hot_submit.rs";
            let text = std::fs::read_to_string(source).expect("read hot module");
            let marker = "Job::Wait(..) | Job::Lists(..) => {}";
            assert!(text.contains(marker), "edit marker not found");
            let edited = text.replace(marker, "Job::Wait(..) | Job::Lists(..) => {\n                STATS[FORCED].fetch_add(1, Relaxed);\n            }");
            std::fs::write(source, edited).expect("edit");

            let started = Instant::now();
            let status = std::process::Command::new("powershell")
                .args(["-NoProfile", "-File", "tools/hot.ps1", "-Action", "reload"])
                .status()
                .expect("run hot.ps1");
            let rebuild = started.elapsed();
            std::fs::write(source, text).expect("restore");
            assert!(status.success(), "hot reload build failed");
            println!("hot image rebuilt in {:.2} s", rebuild.as_secs_f64());

            let waited = wait_staged(Duration::from_secs(15));
            println!("staged {:.2} s after the rebuild", waited.as_secs_f64());
            assert!(live::staged(), "the edited image was not staged");
            go();
            assert_eq!(forced(), 0, "the edit took effect before a present");
            live::at_present();
            for _ in 0..3 {
                go();
            }
            println!("edited image: generation {}, counter {}", generation(), forced());
            assert_eq!((generation(), forced()), (2, 3));
            assert!(queue::forces());
            println!("PASS reload");
        }
        Some("refuse") => {
            let foreign = std::path::PathBuf::from(args.get(2).expect("foreign image path"));
            let watched = std::path::PathBuf::from("target/hot/watch/victory_hot.dll");
            std::fs::create_dir_all(watched.parent().unwrap()).expect("watch dir");
            std::fs::copy(&built, &watched).expect("copy built image");
            hot::poll(&watched);
            live::at_present();
            assert_eq!(generation(), 1);

            std::thread::sleep(Duration::from_millis(20));
            std::fs::copy(&foreign, &watched).expect("copy foreign");
            hot::poll(&watched);
            live::at_present();
            go();
            println!(
                "after foreign image: refused {}, staged {}, generation {}",
                hot::REFUSED.load(Relaxed),
                hot::LOADED.load(Relaxed),
                generation()
            );
            assert_eq!(hot::REFUSED.load(Relaxed), 1);
            assert_eq!(generation(), 1);
            println!("PASS refuse");
        }
        Some("play") => {
            use std::sync::Arc;
            use std::sync::atomic::{AtomicBool, AtomicU64};

            #[derive(Default)]
            struct Reader {
                stop: AtomicBool,
                checks: AtomicU64,
                crossings: AtomicU64,
                failures: AtomicU64,
            }

            let directory = std::path::PathBuf::from(std::env::var_os("VICTORY_CONTROL_DIR").expect("control directory"));
            let token = std::env::var("VICTORY_CONTROL_TOKEN").expect("control token");
            let seconds = std::env::var("VICTORY_PROBE_SECONDS").ok()
                .and_then(|value| value.parse::<u64>().ok()).filter(|value| (1..=120).contains(value)).unwrap_or(30);
            let state = directory.join("probe-state.txt");
            let staging = directory.join("probe-state.tmp");
            let pause = directory.join("probe-pause.txt");
            let setting = directory.join("probe-coalesce.txt");
            hot::watch(hot::default_path().expect("hot image path"));
            let slot = live::hot_entries().iter().find(|entry| entry.name == "forces")
                .and_then(|entry| entry.slot).expect("forces dispatch slot");
            let reader = Arc::new(Reader::default());
            let stats = Arc::clone(&reader);
            let thread = std::thread::spawn(move || {
                while !stats.stop.load(Relaxed) {
                    live::invoke(slot, |_| {
                        let before = queue::forces();
                        let generation = live::active_generation();
                        std::thread::sleep(Duration::from_millis(2));
                        let after = queue::forces();
                        if generation != live::active_generation() {
                            stats.crossings.fetch_add(1, Relaxed);
                        }
                        if before != after {
                            stats.failures.fetch_add(1, Relaxed);
                        }
                        stats.checks.fetch_add(1, Relaxed);
                    });
                }
            });
            let started = Instant::now();
            let mut injected = String::new();
            while started.elapsed() < Duration::from_secs(seconds) {
                if let Ok(value) = std::fs::read_to_string(&setting)
                    && matches!(value.as_str(), "0" | "1") && value != injected
                {
                    // This fixture runs without a GPU host or its live-settings watcher.
                    // SAFETY: Windows synchronizes its process environment.
                    unsafe { std::env::set_var("VICTORY_COPY_COALESCE", &value) };
                    injected = value;
                }
                let presenting = !pause.exists();
                if presenting {
                    live::at_present();
                }
                go();
                let snapshot = format!(
                    "schema=1\npid={}\ntoken={token}\nidentity={:016x}\ngeneration={}\ncounter={}\nforces={}\npresenting={presenting}\nstaged={}\nreader_checks={}\nreader_crossings={}\nreader_failures={}\ncoalesce={}\n",
                    std::process::id(), hot::IDENTITY, generation(), forced(), queue::forces(), live::staged(),
                    reader.checks.load(Relaxed), reader.crossings.load(Relaxed), reader.failures.load(Relaxed),
                    std::env::var("VICTORY_COPY_COALESCE").unwrap_or_default()
                );
                std::fs::write(&staging, snapshot).expect("write probe state");
                if let Err(error) = std::fs::rename(&staging, &state) {
                    // A Windows reader may briefly hold the previous snapshot open.
                    assert!(matches!(error.raw_os_error(), Some(5 | 32)), "publish probe state: {error}");
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            reader.stop.store(true, Relaxed);
            thread.join().expect("pinned reader finished");
        }
        _ => eprintln!("usage: hot_reload reload | refuse <foreign victory_hot.dll> | play"),
    }
}

#[cfg(not(all(windows, victory_hot)))]
fn main() {}
