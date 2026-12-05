//! `larp translate --fill-cache`: the run's shader cache filled ahead of a
//! run, so that no run waits for a translation. Two sources, in this order:
//!
//! 1. every shader earlier runs created (`created-shaders.bin` in the
//!    pipeline cache): the title's own bytes, which a run's cache is keyed
//!    by, so each is one a run looks up; the start replays them anyway
//!    (`make::listed`), but after a change of the translator this does their
//!    translation on every core before the game starts instead of while its
//!    menu is held;
//! 2. every shader found in the title's folder, as `translate` finds them:
//!    the ones no run has met yet, a place seen for the first time. A shader
//!    whose bytes in the files are not the bytes the title passes is cached
//!    under a key no run asks for; the summary says how many of the recorded
//!    ones the files had, which tells.
//!
//! With each pixel program its quad mask variant, which a run makes for the
//! pipelines that draw with a quad sample mask. Only translation: the host
//! pipelines are still compiled by the driver when the title creates them,
//! or at the next start from the run's list.
//!
//! The key holds what a translation is made with: the translator, the host
//! device's view heap and wave width (the device is made here as a run makes
//! it, on the same adapter), and the translator's `LARP_` switches. So it is
//! run with the environment the game runs with: `launch.ps1` clears every
//! `LARP_` variable and points `LARP_CACHE_DIR` at the package's cache.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use anyhow::Result;
use larp_hle::modules::d3d12x;
use larp_shader::{Container, FourCC, HwStage, native_programs};

use crate::shader::{MAX_FILE, sources};

/// Seconds between progress lines.
const EVERY: Duration = Duration::from_secs(15);

#[derive(Default)]
struct Counts {
    /// Containers taken from the record and from the files.
    recorded: AtomicUsize,
    found: AtomicUsize,
    /// Found in the files again: recorded, or in another file already.
    again: AtomicUsize,
    /// No DXIL part, or a packed record that does not unpack: a run cannot
    /// translate them either.
    no_code: AtomicUsize,
    /// Translations that failed (a run tries them again and logs them).
    failed: AtomicUsize,
    pixel: AtomicUsize,
    quad_failed: AtomicUsize,
    /// Files past [`MAX_FILE`], not looked into.
    large: AtomicUsize,
}

fn add(n: &AtomicUsize) {
    n.fetch_add(1, Ordering::Relaxed);
}

fn get(n: &AtomicUsize) -> usize {
    n.load(Ordering::Relaxed)
}

/// Sets `done` when dropped, also while unwinding: the progress thread ends.
struct Finished<'a>(&'a AtomicBool);

impl Drop for Finished<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

pub fn run(paths: Vec<PathBuf>, jobs: Option<usize>) -> Result<()> {
    let began = Instant::now();
    let cfg = larp_core::Config::load()?;
    let dir = cfg.cache_subdir("shaders")?;
    let paths = crate::default_paths(paths)?;
    println!("shader cache {}", dir.display());
    for name in larp_shader::SWITCHES {
        if let Some(value) = std::env::var_os(name) {
            println!(
                "note         {name}={} is set: what is cached now serves runs with the same value only",
                value.to_string_lossy()
            );
        }
    }
    d3d12x::open_shader_cache(dir.clone());
    let host = d3d12x::shader_cache_fill_ready().map_err(anyhow::Error::msg)?;
    println!("host         {host}");
    let threads =
        jobs.unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get()));
    let (hits, misses) = d3d12x::shader_cache_counts();

    let counts = Counts::default();
    let seen = Mutex::new(HashSet::new());
    let at = Mutex::new(String::new());
    let finished = AtomicBool::new(false);
    let in_files = Mutex::new(HashSet::new());
    let recorded = std::thread::scope(|s| {
        s.spawn(|| progress(&finished, &counts, &at, began));
        let _finished = Finished(&finished);

        // 1. What earlier runs created (one container per hash).
        let pipelines = dir.with_file_name("pipelines");
        *lock(&at) = pipelines.join("created-shaders.bin").display().to_string();
        let record = d3d12x::created_containers(&pipelines);
        let recorded: HashSet<blake3::Hash> = record.iter().map(|c| blake3::hash(c)).collect();
        lock(&seen).extend(recorded.iter().copied());
        each(record.len(), threads, |i| {
            add(&counts.recorded);
            fill(&record[i], &counts);
        });
        drop(record);

        // 2. What the title's files hold.
        for root in &paths {
            for entry in walkdir::WalkDir::new(root).into_iter().filter_map(Result::ok) {
                if !entry.file_type().is_file() {
                    continue;
                }
                if entry.metadata().map_or(0, |m| m.len()) > MAX_FILE {
                    add(&counts.large);
                    continue;
                }
                *lock(&at) = entry.path().display().to_string();
                let Ok(data) = std::fs::read(entry.path()) else {
                    continue;
                };
                let found = sources(&data);
                each(found.len(), threads, |i| {
                    add(&counts.found);
                    let Some(bytes) = found[i].bytes() else {
                        return add(&counts.no_code);
                    };
                    let hash = blake3::hash(&bytes);
                    if recorded.contains(&hash) {
                        lock(&in_files).insert(hash);
                    }
                    if lock(&seen).insert(hash) {
                        fill(&bytes, &counts);
                    } else {
                        add(&counts.again);
                    }
                });
            }
        }
        recorded
    });

    let (now_hits, now_misses) = d3d12x::shader_cache_counts();
    let in_files = lock(&in_files).len();
    let c = &counts;
    println!(
        "recorded     {} containers earlier runs created, {in_files} of them found in the title's files too",
        recorded.len()
    );
    println!(
        "found        {} containers in the title's files, {} of them recorded or found already; \
         {} files over {} GiB not looked into",
        get(&c.found),
        get(&c.again),
        get(&c.large),
        MAX_FILE >> 30
    );
    println!(
        "translated   {} now, {} were cached already (quad mask variants among them); \
         {} do not translate, {} hold no code",
        now_misses - misses,
        now_hits - hits,
        get(&c.failed),
        get(&c.no_code)
    );
    println!(
        "quad masks   of {} pixel programs, {} do not translate so",
        get(&c.pixel),
        get(&c.quad_failed)
    );
    println!("took         {}", minutes(began.elapsed()));
    if !recorded.is_empty() && in_files < recorded.len() / 2 {
        println!(
            "note         the files had fewer than half of the recorded shaders: the title's bytes differ from the \
             files', or its shaders lie where this does not look, so the shaders found only in the files may \
             not be ones a run looks up"
        );
    }
    Ok(())
}

/// One container's translation and, for a pixel program, its quad mask
/// variant, into the cache. A run makes the variant only of a program that
/// translates.
fn fill(bytes: &[u8], c: &Counts) {
    let Some(pixel) = Container::parse(bytes).ok().and_then(|container| {
        let code = container.part(FourCC::DXIL)?;
        let programs = native_programs(code.data).ok()?;
        Some(programs.iter().any(|p| p.stage == HwStage::Ps))
    }) else {
        return add(&c.no_code);
    };
    if d3d12x::fill_shader_cache(bytes, false).is_err() {
        return add(&c.failed);
    }
    if pixel {
        add(&c.pixel);
        if d3d12x::fill_shader_cache(bytes, true).is_err() {
            add(&c.quad_failed);
        }
    }
}

/// `work(i)` for every `i` below `n`, on at most `threads` threads.
fn each(n: usize, threads: usize, work: impl Fn(usize) + Sync) {
    let next = AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..threads.min(n) {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= n {
                        break;
                    }
                    work(i);
                }
            });
        }
    });
}

/// A line every [`EVERY`] until `finished`.
fn progress(finished: &AtomicBool, c: &Counts, at: &Mutex<String>, began: Instant) {
    let mut last = Instant::now();
    while !finished.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(250));
        if last.elapsed() < EVERY {
            continue;
        }
        last = Instant::now();
        let (hits, misses) = d3d12x::shader_cache_counts();
        println!(
            "{:>8}  {} recorded and {} found taken, {misses} translated, {hits} cached already; at {}",
            minutes(began.elapsed()),
            get(&c.recorded),
            get(&c.found),
            lock(at)
        );
    }
}

fn minutes(d: Duration) -> String {
    let s = d.as_secs();
    format!("{}:{:02}", s / 60, s % 60)
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
