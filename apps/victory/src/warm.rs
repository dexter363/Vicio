//! `victory warm`: host pipelines made ahead of a run (`known_pipelines`), in
//! processes of their own: a compiler that crashes or hangs costs one pipeline.

use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, mpsc};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use victory_hle::known_pipelines as known;

/// Pipelines a process makes before another takes its place: the compiler's
/// and the translations' memory goes with it.
const AT_ONCE: usize = known::WARM_BATCH_LIMIT;
/// A pipeline that takes longer is taken for one the compiler hangs on.
const LONGEST: Duration = Duration::from_secs(180);

/// As the runs count one that takes long.
const SLOW_MS: f64 = 1000.0;

fn folder() -> Result<PathBuf> {
    let cfg = victory_core::Config::load()?;
    Ok(cfg.cache_subdir("shaders")?.with_file_name("pipelines"))
}

/// Most passes of one warm over the pipelines a pass left unanswered ([`book_content`]).
const ROUNDS: usize = 5;

/// `VICTORY_PIPELINE_BOOK_CONTENT=1`: pipelines are marked done by their library name (what
/// is in them, [`known::names`]), so a change of the translator or its settings makes again
/// only the pipelines whose translated code or root signature it changed, and pipelines whose
/// process ended early go round again ([`ROUNDS`]). Off: marked by title key under the
/// translator's fingerprint, one pass.
fn book_content() -> bool {
    std::env::var_os("VICTORY_PIPELINE_BOOK_CONTENT").is_some_and(|v| v == "1")
}

/// The fingerprint content marks are kept under: the driver ([`known::made_for`]) and this
/// program's path, which the driver keeps what it makes by. No translator.
fn content_marks() -> String {

    let program = std::env::current_exe().map(|p| p.to_string_lossy().to_lowercase()).unwrap_or_default();
    let mut h = blake3::Hasher::new();
    h.update(known::made_for().as_bytes());
    h.update(program.as_bytes());

    h.finalize().to_hex()[..16].to_owned()
}

/// The names `warm-done.txt` (`text`) marks done under `marks`: lines `<marks> <name>`.
fn done_names<'a>(text: &'a str, marks: &str) -> HashSet<&'a str> {
    complete_lines(text).filter_map(|line| line.split_once(' ').filter(|(of, _)| *of == marks).map(|(_, name)| name)).collect()
}

/// The pipelines of `candidates` to make: those whose name (`names`, parallel to
/// `candidates`) is not in `done` (unless `again`), each name once, and those with no name.
/// Also how many were done already and how many shared a name with an earlier one.
fn to_make(candidates: &[usize], names: &[Option<String>], done: &HashSet<&str>, again: bool) -> (Vec<usize>, usize, usize) {

    let (mut seen, mut all, mut reused, mut twins) = (HashSet::new(), Vec::new(), 0, 0);
    for (&n, name) in candidates.iter().zip(names) {
        match name {
            Some(name) if !again && done.contains(name.as_str()) => reused += 1,
            Some(name) if !seen.insert(name.as_str()) => twins += 1,
            _ => all.push(n),
        }
    }

    (all, reused, twins)
}

pub fn run(jobs: Option<usize>, limit: Option<usize>, again: bool, used: bool, these: Option<String>) -> Result<()> {
    let dir = folder()?;
    if let Some(these) = these {
        return make(&dir, &these);
    }
    let began = Instant::now();
    // (A first preload on a PC no run has written pipelines down on yet: none known.)
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    known::claim_writer(&dir).context("claiming pipeline cache writer")?;
    victory_hle::known_pipelines::use_translations(dir.with_file_name("shaders"));
    // The driver keeps what is made here by program path: made by another copy of
    // this program, a pipeline is not made for this one.
    let fingerprint = {
        let program = std::env::current_exe().map(|p| p.to_string_lossy().to_lowercase()).unwrap_or_default();
        let mut h = blake3::Hasher::new();
        h.update(known::fingerprint().as_bytes());
        h.update(program.as_bytes());
        h.finalize().to_hex()[..16].to_owned()
    };
    let done_file = dir.join("warm-done.txt");
    let bad_file = dir.join("warm-bad.txt");
    println!("Indexing pipeline books...");
    let indexed = Instant::now();
    let book = known::BookSnapshot::open(&dir).context("indexing pipeline books")?;
    let keys = book.keys();
    println!("Pipeline books indexed: {} pipelines in {:.1} s", keys.len(), indexed.elapsed().as_secs_f64());
    let listed = std::fs::read_to_string(&done_file).unwrap_or_default();
    let content = book_content();
    let marks = if content { content_marks() } else { fingerprint.clone() };
    let mut done: HashSet<&str> = HashSet::new();
    if content {
        done = done_names(&listed, &marks);
    } else {
        for line in complete_lines(&listed) {
            if let Some((of, key)) = line.split_once(' ')
                && of == fingerprint
            {
                done.insert(key);
            }
        }
    }
    let bad = std::fs::read_to_string(&bad_file).unwrap_or_default();
    let bad: HashSet<&str> = complete_lines(&bad).filter_map(|l| l.split(' ').next()).collect();
    let early = std::fs::read_to_string(dir.join("early-pipelines.txt")).unwrap_or_default();
    let early: HashSet<&str> = early.lines().collect();
    // Those earlier runs drew with first, the others in no order (by key).
    let mut all: Vec<usize> = (0..keys.len())
        .filter(|&n| {
            let key = keys[n].as_str();
            (content || again || !done.contains(key)) && !bad.contains(key) && (!used || early.contains(key))
        })
        .collect();
    all.sort_by_key(|&n| (!early.contains(keys[n].as_str()), &keys[n]));
    let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
    let jobs = jobs.unwrap_or(cores * 2 / 3).max(1);
    let mut names = std::collections::HashMap::new();
    if content {
        let naming = Instant::now();
        let named = book.names(&dir, &all, jobs);
        let unnamed = named.iter().filter(|n| n.is_none()).count();
        let (make, reused, twins) = to_make(&all, &named, &done, again);
        println!(
            "VICTORY_PIPELINE_BOOK_CONTENT: {} to warm named in {:.1} s ({unnamed} have no host pipeline here); \
             {reused} made before by what is in them ({marks}), {twins} the same as another",
            all.len(),
            naming.elapsed().as_secs_f64()
        );
        names = all.iter().copied().zip(named).filter_map(|(n, name)| Some((n, name?))).collect();
        all = make;
    }
    all.truncate(limit.unwrap_or(usize::MAX));
    println!(
        "{} pipelines known, {} made before ({marks}), {} bad; {} to make, {jobs} processes",
        keys.len(),
        done.len(),
        bad.len(),
        all.len()
    );
    let total = all.len();
    let state = Mutex::new((Vec::<f64>::new(), 0usize, 0usize, Instant::now()));
    report_progress(&state, total, began, true);
    let done_out = Mutex::new(open_receipts(&done_file).context("opening warm-done.txt")?);
    // (Read back by the runs: these are made beside the others, not before.)
    let slow_out = Mutex::new(open_receipts(&dir.join("slow-pipelines.txt")).context("opening slow-pipelines.txt")?);
    let bad_out = Mutex::new(open_receipts(&bad_file).context("opening warm-bad.txt")?);
    // A pass leaves out the pipelines of a process that ended before it answered for all of
    // them; with the content book those go round again, until every one is answered or a
    // round answers none.
    let rounds = if content { ROUNDS } else { 1 };
    let mut todo = all;
    for round in 1..=rounds {
        let chunks: Vec<&[usize]> = todo.chunks(AT_ONCE).collect();
        let next = AtomicUsize::new(0);
        let answered = Mutex::new(HashSet::<usize>::new());
        let failed = AtomicBool::new(false);
        std::thread::scope(|s| -> Result<()> {
            let mut workers = Vec::new();
            for _ in 0..jobs.min(chunks.len()) {
                workers.push(s.spawn(|| -> Result<()> {
                    while !failed.load(Ordering::Acquire)
                        && let Some(&chunk) = chunks.get(next.fetch_add(1, Ordering::Relaxed))
                    {
                        let mut rest = chunk;
                        while !rest.is_empty() {
                            let batch = book.batch(rest).inspect_err(|_| failed.store(true, Ordering::Release))?;
                            let (made, ended) = child(batch, rest, |n, ms, there| {
                                if ms >= SLOW_MS {
                                    append_receipt(&slow_out, &format!("{} {ms:.0}", keys[n])).context("writing slow-pipelines.txt")?;
                                }
                                lock(&answered).insert(n);
                                let mut current = lock(&state);
                                current.0.push(ms);
                                current.1 += usize::from(!there);
                                drop(current);
                                report_progress(&state, total, began, false);
                                // A refusal is answered for this run, but stays eligible for
                                // another run after transient failures or settings changes.
                                if there && !content {
                                    append_receipt(&done_out, &format!("{fingerprint} {}", keys[n])).context("writing warm-done.txt")?;
                                } else if there && let Some(name) = names.get(&n) {
                                    append_receipt(&done_out, &format!("{marks} {name}")).context("writing warm-done.txt")?;
                                }
                                Ok(())
                            }, || report_progress(&state, total, began, false))
                                .inspect_err(|_| failed.store(true, Ordering::Release))?;
                            rest = &rest[made..];
                            match (ended, rest.split_first()) {
                                (Some((n, why)), Some((&next, after))) if n == next => {
                                    println!("pipeline {n} {}: {why}", keys[n]);
                                    append_receipt(&bad_out, &format!("{} {why}", keys[n]))
                                        .context("writing warm-bad.txt")
                                        .inspect_err(|_| failed.store(true, Ordering::Release))?;
                                    lock(&answered).insert(n);
                                    lock(&state).2 += 1;
                                    report_progress(&state, total, began, false);
                                    rest = after;
                                }
                                _ => break,
                            }
                        }
                    }
                    Ok(())
                }));
            }
            for worker in workers {
                worker.join().expect("warm worker panicked")?;
            }
            Ok(())
        })?;
        let answered = answered.into_inner().unwrap_or_else(|e| e.into_inner());
        let before = todo.len();
        todo.retain(|n| !answered.contains(n));
        if todo.is_empty() || rounds == 1 {
            break;
        }
        if todo.len() == before || round == rounds {
            println!("{} pipelines were not made (their processes ended early); the next preload tries them again", todo.len());
            break;
        }
        println!("{} pipelines were not made (their processes ended early); making them again, round {} of {rounds}", todo.len(), round + 1);
    }
    report_progress(&state, total, began, true);
    let (mut times, refused, crashed, _) = state.into_inner().unwrap_or_else(|e| e.into_inner());
    times.sort_by(f64::total_cmp);
    let at = |q: f64| times.get((times.len() as f64 * q) as usize).copied().unwrap_or(0.0);
    println!(
        "{} attempted in {:.0} s ({} made, {refused} have no host pipeline, {crashed} ended their process); ms each: median {:.1}, p90 {:.1}, p99 {:.1}, most {:.0}, sum {:.0} s",
        times.len() + crashed,
        began.elapsed().as_secs_f64(),
        times.len() - refused,
        at(0.5),
        at(0.9),
        at(0.99),
        times.last().copied().unwrap_or(0.0),
        times.iter().sum::<f64>() / 1e3
    );
    Ok(())
}

/// `victory preload`'s last step: the pipelines a run makes while it loads
/// (the early list) and those that take a second or more, made again in this
/// process and stored in the host pipeline library the runs load at their
/// start. `run` made them in processes of their own first, so the driver has
/// them and they come quickly; those that ended a process are left out. Not
/// all the known ones: one process holding the compiler's memory for 88,000
/// pipelines is what `AT_ONCE` keeps `run` from.
pub fn into_library(jobs: Option<usize>) -> Result<()> {
    let dir = folder()?;
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    known::claim_writer(&dir).context("claiming pipeline cache writer")?;
    let cfg = victory_core::Config::load()?;
    known::use_library(cfg.cache_subdir("shaders")?);
    let keys = known::keys(&dir);
    let read = |file: &str| std::fs::read_to_string(dir.join(file)).unwrap_or_default();
    let (bad, early, slow) = (read("warm-bad.txt"), read("early-pipelines.txt"), read("slow-pipelines.txt"));
    let bad: HashSet<&str> = complete_lines(&bad).filter_map(|l| l.split(' ').next()).collect();
    let early: HashSet<&str> = early.lines().collect();
    let slow: HashSet<&str> = complete_lines(&slow).filter_map(|l| l.split(' ').next()).filter(|k| !k.is_empty()).collect();
    let mut all: Vec<usize> = (0..keys.len())
        .filter(|&n| {
            let key = keys[n].as_str();
            !bad.contains(key) && (early.contains(key) || slow.contains(key))
        })
        .collect();
    all.sort_by_key(|&n| (!early.contains(keys[n].as_str()), &keys[n]));
    let threads = jobs.unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get()) * 2 / 3).max(1);
    println!("into the pipeline library: {} pipelines (loading and slow ones), {threads} threads", all.len());
    let began = Instant::now();
    println!("Indexing pipeline books...");
    let books = known::Books::open(&dir, &all);
    println!("pipeline books read in {:.1} s", began.elapsed().as_secs_f64());
    let reported = Mutex::new(Instant::now());
    let (next, count, made) = (AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0));
    report_library_progress(&count, all.len(), began, &reported, true);
    std::thread::scope(|s| {
        for _ in 0..threads {
            let (next, count, made, books, all, reported) = (&next, &count, &made, &books, &all, &reported);
            s.spawn(move || {
                let Some(mut file) = books.reader() else { return };
                while let Some(&n) = all.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if !books.has(n) {
                        continue;
                    }
                    made.fetch_add(usize::from(books.make(&mut file, n)), Ordering::Relaxed);
                    known::keep_library_soon();
                    count.fetch_add(1, Ordering::Relaxed);
                    report_library_progress(count, all.len(), began, reported, false);
                }
            });
        }
    });
    known::keep_library();
    println!(
        "{} of {} in the pipeline library in {:.0} s",
        made.load(Ordering::Relaxed),
        all.len(),
        began.elapsed().as_secs_f64()
    );
    Ok(())
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn complete_lines(text: &str) -> impl Iterator<Item = &str> {
    text.split_inclusive('\n').filter_map(|line| line.strip_suffix('\n').map(|line| line.trim_end_matches('\r')))
}

fn open_receipts(path: &Path) -> std::io::Result<std::fs::File> {
    let mut file = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path)?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    let complete = bytes.iter().rposition(|&b| b == b'\n').map_or(0, |at| at + 1);
    if complete != bytes.len() {
        file.set_len(complete as u64)?;
        file.flush()?;
    }
    Ok(file)
}

fn append_receipt(file: &Mutex<std::fs::File>, line: &str) -> Result<()> {
    append_receipt_with(file, |file| {
        file.write_all(line.as_bytes())?;
        file.write_all(b"\n")?;
        file.flush()
    })
}

fn append_receipt_with(
    file: &Mutex<std::fs::File>,
    append: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>,
) -> Result<()> {
    let mut file = lock(file);
    // The process lease and this mutex own appends. A read/write handle
    // also permits truncation on Windows, unlike FILE_APPEND_DATA alone.
    let before = file.seek(SeekFrom::End(0))?;
    if let Err(error) = append(&mut file) {
        if let Err(rollback) = file.set_len(before) {
            return Err(error).context(format!("restoring incomplete receipt failed: {rollback}"));
        }
        return Err(error).context("appending pipeline receipt");
    }
    Ok(())
}

type WarmState = (Vec<f64>, usize, usize, Instant);

fn report_progress(state: &Mutex<WarmState>, total: usize, began: Instant, force: bool) {
    let mut state = lock(state);
    if force || state.3.elapsed() >= Duration::from_secs(1) {
        println!("{} of {total}, {:.0} s", state.0.len() + state.2, began.elapsed().as_secs_f64());
        state.3 = Instant::now();
    }
}

fn report_library_progress(count: &AtomicUsize, total: usize, began: Instant, reported: &Mutex<Instant>, force: bool) {
    let mut reported = lock(reported);
    if force || reported.elapsed() >= Duration::from_secs(1) {
        println!("{} of {total} in the library, {:.0} s", count.load(Ordering::Relaxed), began.elapsed().as_secs_f64());
        *reported = Instant::now();
    }
}

struct WorkerReports<'a> {
    expected: &'a [usize],
    completed: usize,
    active: Option<usize>,
}

impl<'a> WorkerReports<'a> {
    fn new(expected: &'a [usize]) -> Self {
        Self { expected, completed: 0, active: None }
    }

    fn accept(&mut self, line: &str) -> Result<Option<(usize, f64, bool)>> {
        let mut words = line.split_whitespace();
        match words.next() {
            Some("at") => {
                let n = words.next().and_then(|n| n.parse().ok()).context("missing pipeline number")?;
                anyhow::ensure!(words.next().is_none() && self.active.is_none() &&
                    self.expected.get(self.completed) == Some(&n), "out-of-order pipeline worker start: {line}");
                self.active = Some(n);
                Ok(None)
            }
            Some("made") => {
                let n = words.next().and_then(|n| n.parse().ok()).context("missing pipeline number")?;
                let ms: f64 = words.next().and_then(|ms| ms.parse().ok()).context("missing pipeline time")?;
                let there = match words.next() {
                    Some("0") => false,
                    Some("1") => true,
                    _ => anyhow::bail!("invalid pipeline worker result: {line}"),
                };
                anyhow::ensure!(words.next().is_none() && self.active == Some(n) &&
                    ms.is_finite() && ms >= 0.0, "invalid pipeline worker completion: {line}");
                self.active = None;
                self.completed += 1;
                Ok(Some((n, ms, there)))
            }
            _ => Ok(None),
        }
    }

    fn finished(&self, success: bool, why: String) -> Result<Option<(usize, String)>> {
        if success {
            anyhow::ensure!(self.completed == self.expected.len(), "pipeline worker exited successfully with incomplete receipts");
            Ok(None)
        } else if let Some(n) = self.active {
            Ok(Some((n, why)))
        } else {
            anyhow::bail!("pipeline worker failed without an active pipeline: {why}");
        }
    }
}

fn watch_worker(activity: mpsc::Receiver<()>, limit: Duration, mut tick: impl FnMut(), timeout: impl FnOnce()) -> bool {
    let mut heard = Instant::now();
    loop {
        let remaining = limit.saturating_sub(heard.elapsed());
        match activity.recv_timeout(remaining.min(Duration::from_secs(1))) {
            Ok(()) => heard = Instant::now(),
            Err(mpsc::RecvTimeoutError::Disconnected) => return false,
            Err(mpsc::RecvTimeoutError::Timeout) if heard.elapsed() >= limit => {
                timeout();
                return true;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        tick();
    }
}

fn wait_worker<T>(mut poll: impl FnMut() -> std::io::Result<Option<T>>) -> Result<T> {
    loop {
        if let Some(status) = poll().context("waiting for pipeline worker")? {
            return Ok(status);
        }
        // EOF may precede process exit. Leave the watchdog armed and its
        // process lock available until exit is confirmed.
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A worker verifies and makes the selected records, then reports one accepted
/// result per pipeline or identifies the active pipeline if its process fails.
fn child(batch: known::WarmBatch, these: &[usize], mut each: impl FnMut(usize, f64, bool) -> Result<()>, pulse: impl Fn() + Sync) -> Result<(usize, Option<(usize, String)>)> {
    use std::os::windows::process::CommandExt;
    const IDLE_PRIORITY_CLASS: u32 = 0x40;
    let mut process = Command::new(std::env::current_exe()?)
        .args(["warm", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .creation_flags(victory_hle::child_flags(IDLE_PRIORITY_CLASS))
        .spawn()
        .context("starting pipeline worker")?;
    let (Some(input), Some(output)) = (process.stdin.take(), process.stdout.take()) else {
        let _ = process.kill();
        let _ = process.wait();
        anyhow::bail!("pipeline worker pipes were unavailable");
    };
    let process = Mutex::new(process);
    let (activity, watched) = mpsc::channel();
    let mut reports = WorkerReports::new(these);
    let (received, sent, hung, status) = std::thread::scope(|scope| {
        let writer = scope.spawn(move || batch.write(input));
        let watcher = scope.spawn(|| watch_worker(watched, LONGEST, &pulse, || {
            let _ = lock(&process).kill();
        }));
        let received = (|| -> Result<()> {
            for line in BufReader::new(output).lines() {
                let line = line.context("reading pipeline worker output")?;
                if let Some((n, ms, there)) = reports.accept(&line)? {
                    each(n, ms, there)?;
                }
                let _ = activity.send(());
            }
            Ok(())
        })();
        if received.is_err() {
            let _ = lock(&process).kill();
        }
        let status = wait_worker(|| lock(&process).try_wait());
        if status.is_err() {
            let _ = lock(&process).kill();
            let _ = lock(&process).wait();
        }
        drop(activity);
        (received, writer.join().expect("pipeline writer panicked"), watcher.join().expect("pipeline watcher panicked"), status)
    });
    received?;
    let status = status?;
    let why = if hung { format!("hung for {} s", LONGEST.as_secs()) } else { status.to_string() };
    let failure = reports.finished(status.success() && !hung, why)?;
    sent.context("sending pipeline worker batch")?;
    Ok((reports.completed, failure))
}

fn output(make: impl FnOnce(&mut dyn FnMut(usize, Option<(f64, bool)>)) -> Result<()>) -> Result<()> {
    let mut out = std::io::stdout();
    make(&mut |n, came| {
        let told = match came {
            None => writeln!(out, "at {n}"),
            Some((ms, there)) => writeln!(out, "made {n} {ms:.2} {}", u8::from(there)),
        };
        if told.and_then(|()| out.flush()).is_err() {
            victory_core::logging::flush();
            std::process::exit(1);
        }
    })?;
    out.flush().context("flushing pipeline worker receipts")?;
    victory_core::logging::flush();
    std::process::exit(0)
}

pub fn run_batch() -> Result<()> {
    let dir = folder()?;
    let batch = known::WarmBatch::read(std::io::stdin().lock()).context("reading pipeline worker batch")?;
    known::use_translations(dir.with_file_name("shaders"));
    output(|report| batch.make(&dir, report).context("verifying pipeline worker batch"))
}

/// Legacy direct worker selection.
fn make(dir: &Path, these: &str) -> Result<()> {
    let these: Vec<usize> = these.split(',').map(|n| n.parse().context("--these")).collect::<Result<_>>()?;
    known::use_translations(dir.with_file_name("shaders"));
    let book = known::BookSnapshot::open(dir).context("indexing pipeline worker books")?;
    let batch = book.batch(&these).context("selecting pipeline worker records")?;
    output(|report| batch.make(dir, report).context("verifying pipeline worker records"))
}


#[cfg(test)]
mod tests {
    use super::*;

    fn receipt_fixture() -> PathBuf {
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("victory-warm-receipts-{}-{unique}.txt", std::process::id()));
        std::fs::OpenOptions::new().create_new(true).write(true).open(&path).unwrap();
        path
    }

    #[test]
    fn incomplete_receipt_tails_are_not_done_and_are_repaired_before_append() {
        let path = receipt_fixture();
        std::fs::write(&path, b"kept complete\nunfinished").unwrap();
        let file = Mutex::new(open_receipts(&path).unwrap());
        assert_eq!(std::fs::read(&path).unwrap(), b"kept complete\n");
        append_receipt(&file, "next complete").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"kept complete\nnext complete\n");
        assert_eq!(complete_lines("first\nsecond").collect::<Vec<_>>(), ["first"]);
        drop(file);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn receipt_write_or_flush_failure_keeps_prior_marks_and_remains_retryable() {
        let path = receipt_fixture();
        let file = Mutex::new(open_receipts(&path).unwrap());
        append_receipt(&file, "kept complete").unwrap();
        let failed = append_receipt_with(&file, |out| {
            out.write_all(b"partial new receipt")?;
            Err(std::io::Error::other("injected write or flush failure"))
        });
        assert!(failed.is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"kept complete\n");
        append_receipt(&file, "retry complete").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"kept complete\nretry complete\n");
        drop(file);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn worker_reports_only_fail_the_pipeline_that_started() {
        let mut reports = WorkerReports::new(&[14, 5, 99]);
        assert!(reports.finished(false, "spawn refused".into()).is_err());
        assert!(reports.accept("unrelated diagnostic").unwrap().is_none());
        assert!(reports.accept("made 14 4 1").is_err());
        assert!(reports.accept("at 99").is_err());

        assert!(reports.accept("at 14").unwrap().is_none());
        assert!(reports.accept("made 14 NaN 0").is_err());
        assert!(reports.accept("made 5 1 1").is_err());
        assert_eq!(reports.accept("made 14 0.2 0").unwrap(), Some((14, 0.2, false)));
        assert!(reports.finished(true, String::new()).is_err());
        assert!(reports.finished(false, "startup fault".into()).is_err());

        assert!(reports.accept("at 5").unwrap().is_none());
        assert_eq!(reports.finished(false, "crashed".into()).unwrap(), Some((5, "crashed".into())));
        assert!(reports.accept("at 99").is_err());
        assert_eq!(reports.completed, 1);
    }

    #[test]
    fn worker_receipts_complete_only_the_exact_assignment_once() {
        let mut reports = WorkerReports::new(&[7, 2]);
        assert!(reports.accept("at 7 extra").is_err());
        assert!(reports.accept("at 7").unwrap().is_none());
        assert!(reports.accept("at 7").is_err());
        assert!(reports.accept("made 7 -1 1").is_err());
        assert!(reports.accept("made 7 1 9").is_err());
        assert_eq!(reports.accept("made 7 1 1").unwrap(), Some((7, 1.0, true)));
        assert!(reports.accept("made 7 1 1").is_err());
        assert!(reports.finished(true, String::new()).is_err());
        assert!(reports.accept("at 2").unwrap().is_none());
        assert_eq!(reports.accept("made 2 0 0").unwrap(), Some((2, 0.0, false)));
        assert_eq!(reports.finished(true, String::new()).unwrap(), None);
        assert!(reports.accept("at 2").is_err());
        assert_eq!(reports.completed, 2);
    }

    #[test]
    fn worker_eof_keeps_watchdog_armed_until_process_exit() {
        let (activity, watched) = mpsc::channel();
        let killed = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let watcher = scope.spawn(|| watch_worker(watched, Duration::ZERO, || {}, || killed.store(true, Ordering::Release)));
            let exited = wait_worker(|| Ok(killed.load(Ordering::Acquire).then_some(42))).unwrap();
            assert_eq!(exited, 42);
            drop(activity);
            assert!(watcher.join().unwrap());
        });
    }

    #[test]
    fn worker_watchdog_wakes_when_output_closes_and_still_times_out() {
        let (activity, watched) = mpsc::channel();
        activity.send(()).unwrap();
        drop(activity);
        let mut ticks = 0;
        assert!(!watch_worker(watched, Duration::from_secs(60), || ticks += 1, || panic!("completed child must not time out")));
        assert_eq!(ticks, 1);

        let (_activity, watched) = mpsc::channel();
        let mut killed = false;
        assert!(watch_worker(watched, Duration::ZERO, || {}, || killed = true));
        assert!(killed);
    }



    fn name(c: char) -> Option<String> {
        Some(c.to_string().repeat(32))
    }

    #[test]
    fn done_marks_are_read_by_name_under_their_fingerprint() {

        let (a, b) = ("a".repeat(32), "b".repeat(32));
        let text = format!("1111111111111111 {a}\n2222222222222222 {b}\n\nfffffffffffffff {b}\n");

        assert_eq!(done_names(&text, "1111111111111111"), HashSet::from([a.as_str()]));
        assert!(done_names(&text, "3333333333333333").is_empty());
    }

    #[test]
    fn only_pipelines_whose_contents_changed_are_made_again() {

        let made_before = name('a').unwrap();
        let done = HashSet::from([made_before.as_str()]);
        let candidates = [10, 11, 12, 13, 14];
        let names = [name('a'), name('c'), name('c'), None, name('a')];

        assert_eq!(to_make(&candidates, &names, &done, false), (vec![11, 13], 2, 1));
        assert_eq!(to_make(&candidates, &names, &done, true), (vec![10, 11, 13], 0, 2));
        assert_eq!(to_make(&candidates, &names, &HashSet::new(), false).0, vec![10, 11, 13]);
    }
}