//! `larp zip-logs`: bundles the latest logs and settings into a single `.zip`
//! with the Windows username stripped out for safe bug reporting.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};

fn sanitize_text(input: &str) -> String {
    std::env::var("USERNAME").map_or_else(
        |_| input.to_owned(),
        |user| sanitize_text_for_user(input, &user),
    )
}

#[cfg(windows)]
fn profile_name_matches(candidate: &str, user: &str) -> bool {
    use windows_sys::Win32::Globalization::{CSTR_EQUAL, CompareStringOrdinal};

    let candidate: Vec<u16> = candidate.encode_utf16().collect();
    let user: Vec<u16> = user.encode_utf16().collect();
    if candidate.len() > i32::MAX as usize || user.len() > i32::MAX as usize {
        return false;
    }
    // Windows path comparison uses ordinal, one-to-one case mapping. Unlike
    // str::to_lowercase(), this does not apply context-sensitive final sigma.
    unsafe {
        CompareStringOrdinal(
            candidate.as_ptr(),
            candidate.len() as i32,
            user.as_ptr(),
            user.len() as i32,
            1,
        ) == CSTR_EQUAL
    }
}

#[cfg(not(windows))]
fn profile_name_matches(candidate: &str, user: &str) -> bool {
    // Match Windows' one-to-one ordinal casing for non-Windows test builds.
    fn uppercase(ch: char) -> char {
        let mut mapped = ch.to_uppercase();
        let first = mapped.next().unwrap_or(ch);
        if mapped.next().is_none() { first } else { ch }
    }

    let mut candidate = candidate.chars();
    let mut user = user.chars();
    loop {
        match (candidate.next(), user.next()) {
            (None, None) => return true,
            (Some(a), Some(b)) if uppercase(a) == uppercase(b) => {}
            _ => return false,
        }
    }
}

/// Redacts a Windows profile directory on any drive and with either path
/// separator, without replacing an account name that is only a longer prefix.
fn sanitize_text_for_user(input: &str, user: &str) -> String {
    if user.len() < 2 {
        return input.to_owned();
    }
    let bytes = input.as_bytes();
    let user_char_count = user.chars().count();
    let mut out = String::with_capacity(input.len());
    let mut copied_to = 0;
    let mut at = 0;
    while at + 9 <= bytes.len() {
        let separator = |byte| byte == b'\\' || byte == b'/';
        let profile_prefix = bytes[at].is_ascii_alphabetic()
            && bytes[at + 1] == b':'
            && separator(bytes[at + 2])
            && bytes[at + 3..at + 8].eq_ignore_ascii_case(b"users")
            && separator(bytes[at + 8]);
        if profile_prefix {
            let name_start = at + 9;
            if input.get(name_start..).is_some() {
                let mut name_end = name_start;
                let mut found = 0;
                for (offset, ch) in input[name_start..].char_indices().take(user_char_count) {
                    name_end = name_start + offset + ch.len_utf8();
                    found += 1;
                }
                if found == user_char_count
                    && profile_name_matches(&input[name_start..name_end], user)
                {
                    let boundary = input[name_end..].chars().next();
                    if boundary.map_or(true, |ch| !ch.is_alphanumeric() && !matches!(ch, '_' | '-'))
                    {
                        out.push_str(&input[copied_to..name_start]);
                        out.push_str("<user>");
                        copied_to = name_end;
                        at = name_end;
                        continue;
                    }
                }
            }
        }
        at += 1;
    }
    out.push_str(&input[copied_to..]);
    out
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// Writes a standard uncompressed (Store) ZIP file containing `(name, bytes)` entries.
/// The text of a log or settings file whatever its encoding: UTF-16 by its
/// byte order mark (LE or BE), UTF-8 without its mark, and anything else as
/// UTF-8 with the bytes that are not UTF-8 replaced, so no file is left out of
/// the zip for its encoding. A UTF-16 file cut off after an odd byte ends
/// in U+FFFD for it.
fn decode_text(bytes: &[u8]) -> String {
    let utf16 = |rest: &[u8], word: fn([u8; 2]) -> u16| {
        let words = rest.chunks_exact(2).map(|c| word([c[0], c[1]]));
        let mut text: String = char::decode_utf16(words)
            .map(|c| c.unwrap_or('\u{FFFD}'))
            .collect();
        if !rest.len().is_multiple_of(2) {
            text.push('\u{FFFD}');
        }
        text
    };
    match bytes {
        [0xFF, 0xFE, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, u16::from_be_bytes),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// Adds the file at `path`, decoded ([`decode_text`]) and redacted
/// ([`sanitize_text`]), to `entries` as `zip_name`; a file that cannot be
/// read is left out.
fn add_text_file(entries: &mut Vec<(String, Vec<u8>)>, zip_name: String, path: &Path) {
    if let Ok(bytes) = fs::read(path) {
        let clean = sanitize_text(&decode_text(&bytes));
        entries.push((zip_name, clean.into_bytes()));
    }
}

fn write_zip(dest: &Path, entries: &[(String, Vec<u8>)]) -> Result<()> {
    let mut f = File::create(dest).with_context(|| format!("creating {}", dest.display()))?;
    let mut central = Vec::new();
    let mut offset = 0u32;

    for (name, data) in entries {
        let name_bytes = name.as_bytes();
        let crc = crc32(data);
        let size = data.len() as u32;

        // Local file header
        let mut local = Vec::with_capacity(30 + name_bytes.len());
        local.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
        local.extend_from_slice(&20u16.to_le_bytes()); // version needed
        local.extend_from_slice(&0u16.to_le_bytes()); // flags
        local.extend_from_slice(&0u16.to_le_bytes()); // method = Store
        local.extend_from_slice(&0u16.to_le_bytes()); // mod time
        local.extend_from_slice(&0u16.to_le_bytes()); // mod date
        local.extend_from_slice(&crc.to_le_bytes());
        local.extend_from_slice(&size.to_le_bytes());
        local.extend_from_slice(&size.to_le_bytes());
        local.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes()); // extra len
        local.extend_from_slice(name_bytes);

        f.write_all(&local)?;
        f.write_all(data)?;

        // Central directory header
        central.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes()); // version made by
        central.extend_from_slice(&20u16.to_le_bytes()); // version needed
        central.extend_from_slice(&0u16.to_le_bytes()); // flags
        central.extend_from_slice(&0u16.to_le_bytes()); // method = Store
        central.extend_from_slice(&0u16.to_le_bytes()); // mod time
        central.extend_from_slice(&0u16.to_le_bytes()); // mod date
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // extra len
        central.extend_from_slice(&0u16.to_le_bytes()); // comment len
        central.extend_from_slice(&0u16.to_le_bytes()); // disk start
        central.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        central.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_bytes);

        offset = offset.wrapping_add((local.len() + data.len()) as u32);
    }

    let cd_offset = offset;
    let cd_size = central.len() as u32;
    f.write_all(&central)?;

    // End of central directory record
    let count = entries.len() as u16;
    f.write_all(&0x0605_4B50u32.to_le_bytes())?;
    f.write_all(&0u16.to_le_bytes())?;
    f.write_all(&0u16.to_le_bytes())?;
    f.write_all(&count.to_le_bytes())?;
    f.write_all(&count.to_le_bytes())?;
    f.write_all(&cd_size.to_le_bytes())?;
    f.write_all(&cd_offset.to_le_bytes())?;
    f.write_all(&0u16.to_le_bytes())?;
    Ok(())
}

/// The controls file larp reads, the first of its places that is a file,
/// in the order `gameinput::mouse` tries them: `LARP_CONTROLS_INI`
/// (`explicit`, trimmed), `<root>\controls.ini`,
/// `<root>\data\7952987A\controls.ini`, `<bin>\controls.ini`, then the working folder's (`cwd`).
fn controls_file(
    explicit: Option<&str>,
    root: &Path,
    bin_dir: &Path,
    cwd: Option<&Path>,
) -> Option<PathBuf> {
    let explicit = explicit.map(str::trim).filter(|p| !p.is_empty()).map(PathBuf::from);
    explicit
        .into_iter()
        .chain([
            root.join("controls.ini"),
            root.join("data").join("7952987A").join("controls.ini"),
            bin_dir.join("controls.ini"),
        ])
        .chain(cwd.map(|d| d.join("controls.ini")))
        .find(|p| p.is_file())
}

/// The data folders to take each title's `crashes.log` and `settings.ini`
/// from, with the folder name they get in the zip: the one larp uses
/// (`configured`, `larp_core::Config`'s: `LARP_DATA_DIR`, else the user's
/// folder) as `data`, and without the variable (`env_set`) the folder beside
/// larp as well, which the launchers point the variable at.
fn data_dirs(configured: Option<PathBuf>, env_set: bool, root: &Path) -> Vec<(&'static str, PathBuf)> {
    let beside = root.join("data");
    match configured {
        Some(dir) if env_set || dir == beside => vec![("data", dir)],
        Some(dir) => vec![("data", dir), ("data-beside-larp", beside)],
        None => vec![("data", beside)],
    }
}

pub fn run() -> Result<()> {
    let exe = std::env::current_exe().context("locating larp.exe")?;
    let bin_dir = exe.parent().unwrap_or_else(|| Path::new("."));
    let root = bin_dir.parent().unwrap_or(bin_dir);

    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    let mut add_file = |zip_name: String, path: &Path| add_text_file(&mut entries, zip_name, path);

    // 1. logs\*.log beside larp
    for dir in [root.join("logs"), bin_dir.join("logs")] {
        if let Ok(rd) = fs::read_dir(&dir) {
            for ent in rd.flatten() {
                let p = ent.path();
                if p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("log")) {
                    if let Some(name) = p.file_name().map(|n| n.to_string_lossy().into_owned()) {
                        add_file(format!("logs/{name}"), &p);
                    }
                }
            }
        }
    }

    // 2. options.ini & controls.ini
    let options = root.join("options.ini");
    if options.is_file() {
        add_file("options.ini".to_owned(), &options);
    }
    let explicit = std::env::var("LARP_CONTROLS_INI").ok();
    if let Some(controls) = controls_file(explicit.as_deref(), root, bin_dir, std::env::current_dir().ok().as_deref()) {
        add_file("controls.ini".to_owned(), &controls);
    }

    // 3. data\*\crashes.log & settings.ini
    let configured = larp_core::Config::load().ok().map(|c| c.data_dir);
    let env_set = std::env::var_os("LARP_DATA_DIR").is_some_and(|v| !v.is_empty());
    for (prefix, data_dir) in data_dirs(configured, env_set, root) {
        if let Ok(rd) = fs::read_dir(&data_dir) {
            for ent in rd.flatten() {
                let sub = ent.path();
                if sub.is_dir() {
                    let title_id = sub.file_name().unwrap_or_default().to_string_lossy();
                    for fname in ["crashes.log", "settings.ini"] {
                        let p = sub.join(fname);
                        if p.is_file() {
                            add_file(format!("{prefix}/{title_id}/{fname}"), &p);
                        }
                    }
                }
            }
        }
    }

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let out_dir = if root.join("logs").is_dir() {
        root.join("logs")
    } else {
        root.to_path_buf()
    };
    let zip_path = out_dir.join(format!("larp-logs-{stamp}.zip"));
    write_zip(&zip_path, &entries)?;

    for (name, _) in &entries {
        println!("in the zip: {name}");
    }
    if entries.is_empty() {
        println!("No log files found yet.");
    }
    let kb = fs::metadata(&zip_path)
        .map_or(0, |m| m.len())
        .div_ceil(1024);
    println!(
        "Logs zipped ({kb} KB, Windows username stripped): {}",
        zip_path.display()
    );
    Ok(())
}

#[cfg(test)]
mod redaction_tests {
    use super::sanitize_text_for_user;

    #[test]
    fn matches_windows_ordinal_case_without_context_sensitive_sigma() {
        assert_eq!(
            sanitize_text_for_user(r"C:\Users\ΟΣ\Larp\logs\play.log", "οσ"),
            r"C:\Users\<user>\Larp\logs\play.log"
        );
        assert_eq!(
            sanitize_text_for_user(r"C:\Users\straße\Larp\logs\play.log", "STRASSE"),
            r"C:\Users\straße\Larp\logs\play.log"
        );
    }
    #[test]
    fn redacts_unicode_profile_names_without_case_sensitivity() {
        assert_eq!(
            sanitize_text_for_user(r"C:\Users\ИвАн\Larp\logs\play.log", "иван"),
            r"C:\Users\<user>\Larp\logs\play.log"
        );
        assert_eq!(
            sanitize_text_for_user(r"D:\USERS\ЁЖ\data\settings.ini", "ёж"),
            r"D:\USERS\<user>\data\settings.ini"
        );
    }
    #[test]
    fn redacts_profile_paths_independent_of_drive_and_path_casing() {
        let input = r"C:\Users\Alice\Larp\bin\larp.exe c:\USERS\ALICE\logs\play.log D:/users/Alice/data/settings.ini";
        let expected = r"C:\Users\<user>\Larp\bin\larp.exe c:\USERS\<user>\logs\play.log D:/users/<user>/data/settings.ini";
        assert_eq!(sanitize_text_for_user(input, "Alice"), expected);
        assert_eq!(
            sanitize_text_for_user(r"C:\Users\Alice2\play.log", "Alice"),
            r"C:\Users\Alice2\play.log"
        );
        assert_eq!(
            sanitize_text_for_user(r#""C:\Users\Alice""#, "Alice"),
            r#""C:\Users\<user>""#
        );
    }
}

#[cfg(test)]
mod encoding_tests {
    use super::{add_text_file, decode_text};

    /// A play.log written as UTF-16 LE (with its byte order mark) goes into
    /// the zip, decoded, with the profile path in it redacted. It was left
    /// out before: `fs::read_to_string` refused it and nothing said so.
    #[test]
    fn a_utf16_play_log_is_included_and_redacted() {
        let user = std::env::var("USERNAME").expect("USERNAME, which the redaction reads");
        assert!(user.len() >= 2, "a USERNAME the redaction acts on");
        let text = format!(r"INFO mods: C:\Users\{user}\Larp\bin\larp.exe")
            + "\r\nERROR device removed\r\n";
        let mut bytes = vec![0xFF, 0xFE];
        bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        let dir = std::env::temp_dir().join(format!("larp-ziplogs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        let path = dir.join("play.log");
        std::fs::write(&path, &bytes).expect("the log written");
        let mut entries = Vec::new();
        add_text_file(&mut entries, "logs/play.log".to_owned(), &path);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(entries.len(), 1, "the log is in the zip");
        let got = String::from_utf8(entries[0].1.clone()).expect("UTF-8 in the zip");
        assert_eq!(
            got,
            r"INFO mods: C:\Users\<user>\Larp\bin\larp.exe".to_owned()
                + "\r\nERROR device removed\r\n"
        );
    }

    #[test]
    fn every_encoding_decodes() {
        let be: Vec<u8> = [0xFE, 0xFF]
            .into_iter()
            .chain("é ok".encode_utf16().flat_map(u16::to_be_bytes))
            .collect();
        assert_eq!(decode_text(&be), "é ok", "UTF-16 BE");
        // Cut off after an odd byte, and a lone surrogate: each a U+FFFD.
        assert_eq!(
            decode_text(&[0xFF, 0xFE, b'o', 0, b'k', 0, b'!']),
            "ok\u{FFFD}"
        );
        assert_eq!(decode_text(&[0xFF, 0xFE, 0x00, 0xD8, b'a', 0]), "\u{FFFD}a");
        assert_eq!(
            decode_text(b"\xEF\xBB\xBFkey = 1"),
            "key = 1",
            "UTF-8 without its mark"
        );
        assert_eq!(decode_text("plain é".as_bytes()), "plain é");
        // A code-page byte (0xE9, é in Windows-1252) is replaced, the rest kept.
        assert_eq!(
            decode_text(b"caf\xE9 crash at +0x19f4f58"),
            "caf\u{FFFD} crash at +0x19f4f58"
        );
    }
}

#[cfg(test)]
mod place_tests {
    use super::{controls_file, data_dirs};
    use std::path::{Path, PathBuf};

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("larp-ziplogs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        dir
    }

    /// The controls file larp loads, in larp's order: `LARP_CONTROLS_INI`,
    /// beside the folder of `bin`, the title's data folder there, then `bin`.
    #[test]
    fn the_controls_file_is_the_one_larp_reads() {
        let root = scratch("controls");
        let bin = root.join("bin");
        let title = root.join("data").join("7952987A");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&title).unwrap();
        assert_eq!(controls_file(None, &root, &bin, None), None);
        // The working folder comes last, as in the game's loader.
        let cwd = root.join("cwd");
        std::fs::create_dir_all(&cwd).unwrap();
        std::fs::write(cwd.join("controls.ini"), "w").unwrap();
        assert_eq!(controls_file(None, &root, &bin, Some(&cwd)), Some(cwd.join("controls.ini")));
        std::fs::write(bin.join("controls.ini"), "a").unwrap();
        assert_eq!(controls_file(None, &root, &bin, None), Some(bin.join("controls.ini")));
        assert_eq!(controls_file(None, &root, &bin, Some(&cwd)), Some(bin.join("controls.ini")));
        std::fs::write(title.join("controls.ini"), "b").unwrap();
        assert_eq!(controls_file(None, &root, &bin, None), Some(title.join("controls.ini")));
        std::fs::write(root.join("controls.ini"), "c").unwrap();
        assert_eq!(controls_file(None, &root, &bin, None), Some(root.join("controls.ini")));
        let elsewhere = root.join("mine.ini");
        std::fs::write(&elsewhere, "d").unwrap();
        let given = format!(" {} ", elsewhere.display());
        assert_eq!(controls_file(Some(&given), &root, &bin, None), Some(elsewhere.clone()));
        // A path given that is not there: larp goes on to its own places.
        let missing = root.join("missing.ini").display().to_string();
        assert_eq!(controls_file(Some(&missing), &root, &bin, None), Some(root.join("controls.ini")));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Without `LARP_DATA_DIR` larp keeps its data in the user's folder
    /// (`larp_core::Config`): that one is taken, and the folder beside larp
    /// too, as the launchers use it. With the variable, that folder only.
    #[test]
    fn the_data_folders_are_the_ones_larp_writes() {
        let root = Path::new("L:/Larp");
        let user = PathBuf::from("U:/AppData/Local/larp/data");
        assert_eq!(
            data_dirs(Some(user.clone()), false, root),
            vec![("data", user.clone()), ("data-beside-larp", root.join("data"))]
        );
        let set = PathBuf::from("D:/saves");
        assert_eq!(data_dirs(Some(set.clone()), true, root), vec![("data", set)]);
        // The launchers point the variable beside larp: one folder, once.
        assert_eq!(data_dirs(Some(root.join("data")), false, root), vec![("data", root.join("data"))]);
        assert_eq!(data_dirs(None, false, root), vec![("data", root.join("data"))]);
    }
}
