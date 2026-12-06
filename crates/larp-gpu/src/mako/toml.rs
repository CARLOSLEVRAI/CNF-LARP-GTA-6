//! The two values of a MAKO Renderer profile the layer sets, in the text of
//! MAKO's `conf.toml` (its `engine/docs/CONFIGURATION-REFERENCE.md`):
//!
//! ```toml
//! [[profile]]
//! name = "Larp"
//! active_in = ["larp.exe"]
//! frame_generation_provisioned = true
//! frame_generation_enabled = false   # MAKO's live state: false is its 0x
//! multiplier = 2                     # the total output rate, 2 to 5
//! ```
//!
//! Only those two lines of the file's first profile change; every other
//! line, and the file's line endings, stay as they are. No TOML parser: the
//! file is MAKO's, written by its own tools one `key = value` to a line.

const ENABLED: &str = "frame_generation_enabled";
const MULTIPLIER: &str = "multiplier";

/// `text` with the first profile's `frame_generation_enabled` set to
/// `enabled` and, where `multiplier` is given, its `multiplier`: a line that
/// is there is rewritten (its indentation and line ending kept, a comment
/// after the value dropped), one that is not is put right under the
/// profile's header. `None` where the text has no `[[profile]]`.
pub(super) fn with_frame_generation(
    text: &str,
    enabled: bool,
    multiplier: Option<u32>,
) -> Option<String> {
    let mut lines: Vec<String> = Vec::new();
    // Where the first profile's own keys start (the line after its header)
    // and the header's line ending; and whether its table is still open: a
    // later header (`[profile.handheld]`, the next `[[profile]]`) ends it.
    let mut header: Option<(usize, &str)> = None;
    let mut open = false;
    let (mut enabled_set, mut multiplier_set) = (false, multiplier.is_none());
    for line in text.split_inclusive('\n') {
        let body = line.trim_end_matches(['\r', '\n']);
        let ending = &line[body.len()..];
        let trimmed = body.trim();
        if trimmed.starts_with('[') {
            open = header.is_none() && trimmed == "[[profile]]";
            lines.push(line.to_owned());
            if open {
                header = Some((lines.len(), if ending.is_empty() { "\n" } else { ending }));
            }
            continue;
        }
        let key = (open && !trimmed.starts_with('#'))
            .then(|| trimmed.split_once('='))
            .flatten()
            .map(|(key, _)| key.trim());
        let indent = &body[..body.len() - body.trim_start().len()];
        match key {
            Some(ENABLED) => {
                lines.push(format!("{indent}{ENABLED} = {enabled}{ending}"));
                enabled_set = true;
            }
            Some(MULTIPLIER) if multiplier.is_some() => {
                lines.push(format!(
                    "{indent}{MULTIPLIER} = {}{ending}",
                    multiplier.unwrap_or_default()
                ));
                multiplier_set = true;
            }
            _ => lines.push(line.to_owned()),
        }
    }
    let (at, ending) = header?;
    // The header itself may be the file's last line, with no ending.
    if let Some(last) = lines.get_mut(at - 1).filter(|l| !l.ends_with('\n')) {
        last.push_str(ending);
    }
    let mut added = Vec::new();
    if !enabled_set {
        added.push(format!("{ENABLED} = {enabled}{ending}"));
    }
    if !multiplier_set {
        added.push(format!(
            "{MULTIPLIER} = {}{ending}",
            multiplier.unwrap_or_default()
        ));
    }
    lines.splice(at..at, added);
    Some(lines.concat())
}

#[cfg(test)]
mod tests {
    use super::with_frame_generation as set;

    const FILE: &str = "version = 2\n\n[global]\nallow_fp16 = true\n\n[[profile]]\nname = \"Larp\"\nactive_in = [\"larp.exe\"]\nframe_generation_provisioned = true\nframe_generation_enabled = false\nmultiplier = 2\n\nscaling_enabled = false\n";

    #[test]
    fn turns_on_with_a_multiplier() {
        let out = set(FILE, true, Some(4)).unwrap();
        // Those two lines alone differ.
        assert_eq!(
            out,
            FILE.replace(
                "frame_generation_enabled = false\nmultiplier = 2\n",
                "frame_generation_enabled = true\nmultiplier = 4\n"
            )
        );
    }

    #[test]
    fn turning_off_keeps_the_multiplier() {
        let on = set(FILE, true, Some(3)).unwrap();
        let off = set(&on, false, None).unwrap();
        assert!(
            off.contains("\nframe_generation_enabled = false\nmultiplier = 3\n"),
            "{off}"
        );
    }

    #[test]
    fn unchanged_text_comes_back_the_same() {
        assert_eq!(set(FILE, false, Some(2)).unwrap(), FILE);
        assert_eq!(set(FILE, false, None).unwrap(), FILE);
    }

    #[test]
    fn missing_lines_go_under_the_header() {
        let out = set("[[profile]]\nname = \"Larp\"\n", true, Some(2)).unwrap();
        assert_eq!(
            out,
            "[[profile]]\nframe_generation_enabled = true\nmultiplier = 2\nname = \"Larp\"\n"
        );
        let out = set("version = 2\n[[profile]]", false, None).unwrap();
        assert_eq!(
            out,
            "version = 2\n[[profile]]\nframe_generation_enabled = false\n"
        );
    }

    #[test]
    fn only_the_first_profiles_own_table_changes() {
        let text = "[global]\nmultiplier = 9\n[[profile]]\nname = \"Larp\"\n[profile.handheld]\nmultiplier = 5\nframe_generation_enabled = true\n[[profile]]\nmultiplier = 5\nframe_generation_enabled = true\n";
        let out = set(text, false, Some(3)).unwrap();
        assert_eq!(
            out,
            "[global]\nmultiplier = 9\n[[profile]]\nframe_generation_enabled = false\nmultiplier = 3\nname = \"Larp\"\n[profile.handheld]\nmultiplier = 5\nframe_generation_enabled = true\n[[profile]]\nmultiplier = 5\nframe_generation_enabled = true\n"
        );
    }

    #[test]
    fn keeps_indentation_line_endings_and_other_keys() {
        let text = "[[profile]]\r\n  frame_generation_enabled=true # live\r\n  multiplier   =   2\r\n  adaptive_max_multiplier = 3\r\n# multiplier = 7\r\n";
        let out = set(text, false, Some(4)).unwrap();
        assert_eq!(
            out,
            "[[profile]]\r\n  frame_generation_enabled = false\r\n  multiplier = 4\r\n  adaptive_max_multiplier = 3\r\n# multiplier = 7\r\n"
        );
    }

    #[test]
    fn no_profile_is_no_text() {
        assert_eq!(
            set("version = 2\n[global]\nmultiplier = 2\n", true, Some(2)),
            None
        );
        assert_eq!(set("", true, Some(2)), None);
    }
}
