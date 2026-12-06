//! The graphics pipelines draws have asked for, across runs, made and kept
//! at the start (`LARP_KEEP_USED=1`; off unless asked for).
//!
//! A graphics pipeline made at the menu with nothing asking for it is
//! released, its blob on disk (`super::make`, [`super::make::Pending`]'s
//! making), and the first draw with it makes it again on the thread that
//! asks. Loaded from a blob that is milliseconds for one; a place seen for
//! the first time in a run draws with hundreds in a frame, one after the
//! other on that thread, and a blob the host refuses is compiled there.
//! One PC (Ryzen 5 7500F, RTX 3080 Ti, 2026-12-05): frames of 0.4 to 7.4 s
//! every 10 to 25 s of driving, the card at 0 % meanwhile, in every run
//! anew, and none for four minutes once the places had been seen.
//!
//! So the key of every graphics pipeline a draw asks for is kept in
//! `used-pipelines.txt` in the pipelines' folder, a line each, written as
//! it is asked. At the next start the workers make those at the menu, with
//! the others, and they are kept: the few thousand a session draws with,
//! not the 95,000 whose keeping took 11.7 GB. What those kept ones take of
//! the PC's and the card's memory is not measured yet, so it is asked for.

use std::collections::HashSet;
use std::io::Write;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

const FILE: &str = "used-pipelines.txt";

/// `LARP_KEEP_USED=1`: off unless asked for.
fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_KEEP_USED").is_ok_and(|v| v.trim() == "1"))
}

/// The keys in the file's text: its whole lines of a key's form (a line cut
/// short by a run that ended while writing is left out).
fn parse(text: &str) -> HashSet<String> {
    text.lines().filter(|l| l.len() == 32 && l.bytes().all(|b| b.is_ascii_hexdigit())).map(str::to_owned).collect()
}

/// The keys earlier runs left, read once.
fn earlier(dir: Option<&Path>) -> &'static HashSet<String> {
    static EARLIER: OnceLock<HashSet<String>> = OnceLock::new();
    EARLIER.get_or_init(|| {
        let keys = dir.map(|d| parse(&std::fs::read_to_string(d.join(FILE)).unwrap_or_default())).unwrap_or_default();
        if on() {
            tracing::info!(
                keys = keys.len(),
                "pipelines: the graphics pipelines draws of earlier runs asked for are made at the start and kept (LARP_KEEP_USED)"
            );
        }
        keys
    })
}

/// Whether a draw of an earlier run asked for the pipeline with `key`: it
/// is made at the start and kept.
pub(crate) fn wanted(key: &str, dir: Option<&Path>) -> bool {
    on() && earlier(dir).contains(key)
}

/// This run's new keys, and the file they are appended to.
static FRESH: Mutex<(Option<HashSet<String>>, Option<std::fs::File>)> = Mutex::new((None, None));

/// A draw asked for the graphics pipeline with `key` for the first time in
/// this run: written down if no run has before.
pub(crate) fn note(key: &str, dir: Option<&Path>) {
    if on() {
        write_down(key, dir);
    }
}

/// [`note`], whatever the switch says.
fn write_down(key: &str, dir: Option<&Path>) {
    let Some(dir) = dir else { return };
    if earlier(Some(dir)).contains(key) {
        return;
    }
    let mut fresh = FRESH.lock().unwrap_or_else(|e| e.into_inner());
    if !fresh.0.get_or_insert_with(HashSet::new).insert(key.to_owned()) {
        return;
    }
    if fresh.1.is_none() {
        // A line of its own even behind a line cut short.
        fresh.1 = std::fs::OpenOptions::new().create(true).append(true).open(dir.join(FILE)).ok();
        if let Some(file) = fresh.1.as_mut() {
            let _ = file.write_all(b"\n");
        }
    }
    if let Some(file) = fresh.1.as_mut() {
        let _ = file.write_all(format!("{key}\n").as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_lines_of_a_keys_form_are_keys() {
        let a = "0123456789abcdef0123456789abcdef";
        let b = "ffffffffffffffffffffffffffffffff";
        let keys = parse(&format!("{a}\n\n{b}\n0123456789abcdef\nnot a key at all, thirty-two long!\n{a}\n"));
        assert_eq!(keys.len(), 2);
        assert!(keys.contains(a) && keys.contains(b));
    }

    #[test]
    fn a_new_key_is_written_once_and_read_back() {
        let dir = std::env::temp_dir().join(format!("larp-used-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let key = "00112233445566778899aabbccddeeff";
        assert!(!earlier(Some(&dir)).contains(key));
        write_down(key, Some(&dir));
        write_down(key, Some(&dir));
        let text = std::fs::read_to_string(dir.join(FILE)).unwrap();
        assert_eq!(parse(&text).len(), 1);
        assert_eq!(text.matches(key).count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
