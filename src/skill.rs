//! `wirebug skill`: the agent skill for the `.wb` language, as this build
//! of wirebug knows it.
//!
//! The binary carries the skill's source (`skill/`) so the copy an agent
//! reads always matches the wirebug it drives. The skill is a short
//! `SKILL.md`, which an agent loads whole when it triggers, and references
//! beside it, which it opens only for the topic at hand. Emitted, the
//! frontmatter of `SKILL.md` names the version that produced it; the source
//! itself carries none, so a release has nothing more to bump.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};

/// `SKILL.md` as written, without a version stamp.
pub const SOURCE: &str = include_str!("../skill/SKILL.md");

/// The references `SKILL.md` links to: each one's path beside it, and its
/// text, in the order `SKILL.md` lists them.
pub const REFERENCES: [(&str, &str); 5] = [
    (
        "references/projects.md",
        include_str!("../skill/references/projects.md"),
    ),
    (
        "references/connectors.md",
        include_str!("../skill/references/connectors.md"),
    ),
    (
        "references/wiring.md",
        include_str!("../skill/references/wiring.md"),
    ),
    (
        "references/schematic-views.md",
        include_str!("../skill/references/schematic-views.md"),
    ),
    (
        "references/harness-views.md",
        include_str!("../skill/references/harness-views.md"),
    ),
];

/// The frontmatter key, under `metadata:`, that names the wirebug version
/// an emitted skill came from.
pub const VERSION_KEY: &str = "wirebug-version";

/// The skill as this wirebug emits it: [`SOURCE`] with a `metadata:` entry
/// naming the version added at the end of its frontmatter, and the
/// [`REFERENCES`]. It displays as one text, the references after
/// `SKILL.md`, for an agent that takes a single file.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub struct Skill {
    main: String,
}

impl Skill {
    /// The skill stamped with this build's version.
    pub fn current() -> Self {
        Self::stamped(SOURCE, env!("CARGO_PKG_VERSION"))
    }

    /// `source` with `version` added to its frontmatter, kept a valid YAML
    /// mapping that agent harnesses accept (`metadata` is a string-to-string
    /// map in the Agent Skills format). A source with no frontmatter is
    /// emitted as it is.
    fn stamped(source: &str, version: &str) -> Self {
        let split = source
            .strip_prefix("---\n")
            .and_then(|rest| rest.split_once("\n---\n"));
        let main = match split {
            Some((front, body)) => {
                format!("---\n{front}\nmetadata:\n  {VERSION_KEY}: \"{version}\"\n---\n{body}")
            }
            None => source.to_owned(),
        };
        Self { main }
    }

    /// Every file of the skill: its path in the skill's directory, and its
    /// text. `SKILL.md` comes first.
    pub fn files(&self) -> impl Iterator<Item = (&'static str, &str)> {
        std::iter::once(("SKILL.md", self.main.as_str())).chain(REFERENCES)
    }

    /// Write the skill's files into the directory `dir`, creating what
    /// directories it needs and overwriting files already there, and return
    /// the paths written. Fails with [`Error::SkillInstall`] naming the path
    /// that could not be created or written.
    pub fn install(&self, dir: &Path) -> Result<Vec<PathBuf>> {
        let failed = |path: &Path| {
            let path = path.to_path_buf();
            move |source| Error::SkillInstall { path, source }
        };
        self.files()
            .map(|(name, text)| {
                let path = dir.join(name);
                if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
                    fs::create_dir_all(parent).map_err(failed(parent))?;
                }
                fs::write(&path, text).map_err(failed(&path))?;
                Ok(path)
            })
            .collect()
    }
}

impl fmt::Display for Skill {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, (_, text)) in self.files().enumerate() {
            if i > 0 {
                f.write_str("\n")?;
            }
            f.write_str(text)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_version_is_added_at_the_end_of_the_frontmatter() {
        let skill = Skill::stamped("---\nname: x\ndescription: y\n---\n\n# Body\n", "1.2.3");
        assert_eq!(
            skill.main,
            "---\nname: x\ndescription: y\nmetadata:\n  wirebug-version: \"1.2.3\"\n---\n\n# Body\n"
        );
    }

    #[test]
    fn the_emitted_skill_names_this_build_and_keeps_the_source_otherwise() {
        let skill = Skill::current();
        let stamp = format!("  {VERSION_KEY}: \"{}\"\n", env!("CARGO_PKG_VERSION"));
        assert!(skill.main.contains(&stamp), "{}", skill.main);
        assert_eq!(
            skill
                .main
                .replacen(&stamp, "", 1)
                .replacen("metadata:\n", "", 1),
            SOURCE
        );
    }

    #[test]
    fn the_source_carries_no_version_of_its_own() {
        assert!(!SOURCE.contains(VERSION_KEY));
        assert!(!SOURCE.contains("\nmetadata:"));
    }

    /// Whether `value` reads in YAML as the one-line string it shows: a
    /// double-quoted scalar with nothing to escape, or a plain scalar
    /// without the `: ` or ` #` that would end it early and without a
    /// leading indicator character.
    fn is_safe_yaml_string(value: &str) -> bool {
        if let Some(inner) = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')) {
            return !inner.contains(['"', '\\']);
        }
        !value.is_empty()
            && !value.contains(": ")
            && !value.contains(" #")
            && !value.starts_with([
                '-', '?', ':', ',', '[', ']', '{', '}', '#', '&', '*', '!', '|', '>', '\'', '"',
                '%', '@', '`',
            ])
    }

    #[test]
    fn every_frontmatter_value_of_the_source_is_a_yaml_string() {
        // Other harnesses parse the frontmatter with a strict YAML parser;
        // an unquoted `: ` inside the description is a syntax error there.
        let front = SOURCE
            .strip_prefix("---\n")
            .and_then(|rest| rest.split_once("\n---\n"))
            .map(|(front, _)| front)
            .expect("the source opens with frontmatter");
        for line in front.lines() {
            let (key, value) = line.split_once(": ").expect("a `key: value` line");
            assert!(
                key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'),
                "unexpected frontmatter key in `{line}`"
            );
            assert!(
                is_safe_yaml_string(value),
                "quote the frontmatter value of `{key}`"
            );
        }
    }

    #[test]
    fn an_unquoted_value_with_a_colon_is_not_a_safe_yaml_string() {
        assert!(!is_safe_yaml_string("harnesses: components"));
        assert!(is_safe_yaml_string("\"harnesses: components\""));
        assert!(is_safe_yaml_string("wirebug-dsl"));
    }

    #[test]
    fn a_source_without_frontmatter_is_emitted_unchanged() {
        assert_eq!(Skill::stamped("# Body\n", "1.2.3").main, "# Body\n");
    }

    #[test]
    fn the_skill_displays_as_one_text_with_every_reference_after_skill_md() {
        let skill = Skill::current();
        let text = skill.to_string();
        assert!(text.starts_with(&skill.main));
        for (name, reference) in REFERENCES {
            assert!(text.contains(reference), "{name}");
        }
    }

    #[test]
    fn install_creates_the_directories_and_overwrites_a_stale_copy() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = tmp.path().join("a").join("b");
        let skill = Skill::current();
        let written = skill.install(&dir).expect("installed");
        assert_eq!(written.len(), 1 + REFERENCES.len());
        for path in &written {
            fs::write(path, "stale").expect("write");
        }
        skill.install(&dir).expect("reinstalled");
        for (name, text) in skill.files() {
            assert_eq!(
                fs::read_to_string(dir.join(name)).expect("read"),
                text,
                "{name}"
            );
        }
    }

    #[test]
    fn install_failure_names_the_path_it_could_not_create() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let file = tmp.path().join("afile");
        fs::write(&file, "mine").expect("write");
        let error = Skill::current()
            .install(&file)
            .expect_err("a file is in the way");
        assert!(matches!(&error, Error::SkillInstall { path, .. } if *path == file));
        assert!(error.to_string().contains(&file.display().to_string()));
    }
}
