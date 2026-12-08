//! Tab completion for typed folder paths (like a shell or the Explorer address bar).

use std::path::{PathBuf, MAIN_SEPARATOR};

pub struct Completion {
    /// New field text (unchanged when nothing matched).
    pub text: String,
    /// All matching folder names when more than one matched (for the suggestion list).
    pub candidates: Vec<String>,
}

/// Expands a leading `~` to the home folder.
pub fn expand_home(input: &str) -> PathBuf {
    dirsize_core::expand_tilde_path(input)
}

fn ends_with_sep(s: &str) -> bool {
    s.ends_with('/') || s.ends_with(MAIN_SEPARATOR)
}

/// Completes the last path component to matching sub-folders.
pub fn complete(input: &str) -> Completion {
    let unchanged = || Completion {
        text: input.to_string(),
        candidates: Vec::new(),
    };
    if input.trim().is_empty() {
        return unchanged();
    }
    let (dir_text, prefix) = if ends_with_sep(input) {
        (input.to_string(), String::new())
    } else {
        let cut = input
            .rfind(|c| c == '/' || c == MAIN_SEPARATOR)
            .map(|i| i + 1)
            .unwrap_or(0);
        (input[..cut].to_string(), input[cut..].to_string())
    };
    let dir = if dir_text.is_empty() {
        PathBuf::from(".")
    } else {
        expand_home(&dir_text)
    };
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return unchanged();
    };
    let want_hidden = prefix.starts_with('.');
    let mut names: Vec<String> = rd
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| want_hidden || !n.starts_with('.'))
        .collect();
    let exact: Vec<String> = names
        .iter()
        .filter(|n| n.starts_with(&prefix))
        .cloned()
        .collect();
    names = if exact.is_empty() {
        let lower = prefix.to_lowercase();
        names
            .into_iter()
            .filter(|n| n.to_lowercase().starts_with(&lower))
            .collect()
    } else {
        exact
    };
    names.sort_by_key(|n| n.to_lowercase());
    match names.len() {
        0 => unchanged(),
        1 => Completion {
            text: format!("{dir_text}{}{MAIN_SEPARATOR}", names[0]),
            candidates: Vec::new(),
        },
        _ => {
            let common = common_prefix(&names);
            let extended = if common.chars().count() > prefix.chars().count() {
                common
            } else {
                prefix
            };
            Completion {
                text: format!("{dir_text}{extended}"),
                candidates: names,
            }
        }
    }
}

fn common_prefix(names: &[String]) -> String {
    let first = &names[0];
    let mut end = first.len();
    for n in &names[1..] {
        end = first
            .char_indices()
            .zip(n.chars())
            .take_while(|((_, a), b)| a == b)
            .last()
            .map(|((i, a), _)| i + a.len_utf8())
            .unwrap_or(0)
            .min(end);
    }
    first[..end].to_string()
}

/// Text for a folder chosen from the suggestion list.
pub fn pick(input: &str, name: &str) -> String {
    let cut = input
        .rfind(|c| c == '/' || c == MAIN_SEPARATOR)
        .map(|i| i + 1)
        .unwrap_or(0);
    format!("{}{name}{MAIN_SEPARATOR}", &input[..cut])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completes_unique_common_and_case_insensitive() {
        let base = std::env::temp_dir().join(format!("k-dirsize-pc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for d in ["Projects", "Pictures", "Music", ".cache"] {
            std::fs::create_dir_all(base.join(d)).unwrap();
        }
        std::fs::write(base.join("Pnotes.txt"), b"").unwrap();
        let b = format!("{}{MAIN_SEPARATOR}", base.display());

        let c = complete(&format!("{b}Mu"));
        assert_eq!(c.text, format!("{b}Music{MAIN_SEPARATOR}"));
        assert!(c.candidates.is_empty());

        let c = complete(&format!("{b}P"));
        assert_eq!(c.text, format!("{b}P"), "files are not offered");
        assert_eq!(c.candidates, vec!["Pictures", "Projects"]);

        let c = complete(&format!("{b}pro"));
        assert_eq!(c.text, format!("{b}Projects{MAIN_SEPARATOR}"));

        let c = complete(&b);
        assert_eq!(
            c.candidates,
            vec!["Music", "Pictures", "Projects"],
            "hidden only with a dot"
        );
        let c = complete(&format!("{b}."));
        assert_eq!(c.text, format!("{b}.cache{MAIN_SEPARATOR}"));

        assert_eq!(complete(&format!("{b}zzz")).text, format!("{b}zzz"));
        assert_eq!(
            pick(&format!("{b}P"), "Projects"),
            format!("{b}Projects{MAIN_SEPARATOR}")
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn common_prefix_handles_unicode() {
        let v = vec!["Übung1".to_string(), "Übung2".to_string()];
        assert_eq!(common_prefix(&v), "Übung");
    }
}
