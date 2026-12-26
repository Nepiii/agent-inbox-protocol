//! Which files of a project are offered, and which names never are (Decision 017,
//! amendment 1, "Which files").
//!
//! The rules look at names only. A secret written inside a file with an ordinary name is not
//! noticed here, and neither is a file that is a hard link to one elsewhere: the owner reads
//! the list.

/// What the owner chose to share.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    /// In the chosen folder: files whose name starts with `README` or `CHANGELOG`, and text
    /// files anywhere under `docs` or `doc`.
    ReadmeAndDocs,
    /// These files, by their path below the chosen folder, parts joined by `/`.
    Named(Vec<String>),
}

/// Why a file is not in the copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// Its name, or a folder's on the way, begins with a dot.
    Hidden,
    /// Its name, or a folder's on the way, looks like that of a secret.
    SecretName,
    /// Its name is not plain text: not UTF-8, or with a control character.
    OddName,
    /// It is a symbolic link; what it points to was not looked at.
    Link,
    /// It is neither a file nor a folder: a pipe, a socket or a device.
    NotAFile,
    /// Its contents are not UTF-8 text.
    NotText,
    /// It could not be opened or read.
    Unreadable,
    /// There is no such file.
    Missing,
}

const SECRET_ENDS: [&str; 4] = [".pem", ".key", ".p12", ".pfx"];
const SECRET_STARTS: [&str; 4] = ["id_rsa", "id_ed25519", "credentials", "secrets"];
const TEXT_ENDS: [&str; 4] = [".md", ".txt", ".rst", ".adoc"];

/// Why nothing with this one name (of a file or of a folder on the way) is ever offered.
/// Upper and lower case are the same.
pub fn never_offered(name: &str) -> Option<Why> {
    if name.starts_with('.') {
        return Some(Why::Hidden);
    }
    let lower = name.to_ascii_lowercase();
    if SECRET_ENDS.iter().any(|e| lower.ends_with(e))
        || SECRET_STARTS.iter().any(|s| lower.starts_with(s))
    {
        return Some(Why::SecretName);
    }
    if name.chars().any(char::is_control) {
        return Some(Why::OddName);
    }
    None
}

/// Whether [`Choice::ReadmeAndDocs`] takes a file of this name in the chosen folder itself.
pub(super) fn is_readme(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.starts_with("readme") || lower.starts_with("changelog")
}

/// Whether [`Choice::ReadmeAndDocs`] looks into a folder of this name in the chosen folder.
pub(super) fn is_docs_folder(name: &str) -> bool {
    name.eq_ignore_ascii_case("docs") || name.eq_ignore_ascii_case("doc")
}

/// Whether [`Choice::ReadmeAndDocs`] takes a file of this name below a docs folder.
pub(super) fn is_text_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    TEXT_ENDS.iter().any(|e| lower.ends_with(e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_are_never_offered() {
        for name in [".env", ".git", ".", "..", ".md"] {
            assert_eq!(never_offered(name), Some(Why::Hidden), "{name}");
        }
        for name in [
            "server.pem",
            "SERVER.PEM",
            "tls.key",
            "a.p12",
            "a.pfx",
            "id_rsa",
            "id_rsa.pub",
            "id_ed25519",
            "id_ed25519_work",
            "credentials",
            "Credentials.json",
            "secrets",
            "secrets.md",
        ] {
            assert_eq!(never_offered(name), Some(Why::SecretName), "{name}");
        }
        for name in ["a\nb.md", "a\u{1b}[2J.md", "a\u{85}.md"] {
            assert_eq!(never_offered(name), Some(Why::OddName), "{name:?}");
        }
        for name in [
            "README.md",
            "keys.md",
            "pem.txt",
            "secret santa.md",
            "día.md",
        ] {
            assert_eq!(never_offered(name), None, "{name}");
        }
    }

    #[test]
    fn what_readme_and_docs_takes() {
        for name in [
            "README",
            "README.md",
            "readme.rst",
            "CHANGELOG",
            "Changelog.md",
        ] {
            assert!(is_readme(name), "{name}");
        }
        assert!(!is_readme("LICENSE") && !is_readme("OLD-README.md"));
        assert!(is_docs_folder("docs") && is_docs_folder("Doc"));
        assert!(!is_docs_folder("documentation") && !is_docs_folder("docs-old"));
        for name in ["a.md", "a.TXT", "a.rst", "a.adoc"] {
            assert!(is_text_name(name), "{name}");
        }
        assert!(!is_text_name("a.png") && !is_text_name("md") && !is_text_name("a.md.bak"));
    }
}
