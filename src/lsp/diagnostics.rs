//! One check cycle: run the DSL pipeline over every project containing an
//! open document (with the overlay applied) and convert the resulting
//! [`Problem`]s into LSP diagnostics grouped by file URI.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use lsp_types::{
    Diagnostic, DiagnosticRelatedInformation, DiagnosticSeverity, Location, NumberOrString,
    Position, Range, Uri,
};
use miette::Diagnostic as _;

use crate::dsl::diagnostics::Problem;
use crate::dsl::lex::{lex, significant};
use crate::dsl::parse::parse_file;
use crate::dsl::project::{self, Overlay};
use crate::dsl::span::FileId;
use crate::pipeline;

use super::complete::{self, CompletionIndex};
use super::line_index::LineIndex;
use super::uri;

/// Check every distinct project containing an open document: diagnostics
/// grouped by file URI, plus the completion index over everything that
/// resolved. Documents outside any project (no `wirebug.toml` above them)
/// are checked as single-file entries — lex and parse problems still
/// surface, at the cost of project-level noise like `no_root`. An open
/// `.wb` file *inside* a project that no `use` or `fragment` chain from
/// its entry reaches is invisible to the pipeline; it gets an explicit
/// `unlinked_file` notice instead of silence (rust-analyzer's
/// unlinked-file move), though its contents stay unchecked for now.
pub(crate) fn check_open_documents<'a>(
    open: impl Iterator<Item = &'a PathBuf>,
    overlay: &Overlay,
) -> (HashMap<Uri, Vec<Diagnostic>>, CompletionIndex) {
    let docs: Vec<(&PathBuf, PathBuf)> = open
        .map(|doc| {
            let parent = doc.parent().unwrap_or(Path::new("."));
            let entry = project::discover(Some(parent)).unwrap_or_else(|_| doc.clone());
            (doc, entry)
        })
        .collect();
    let entries: BTreeSet<&Path> = docs.iter().map(|(_, entry)| entry.as_path()).collect();

    let mut by_uri: HashMap<Uri, Vec<Diagnostic>> = HashMap::new();
    let mut index = CompletionIndex::default();
    let mut loaded = HashSet::new();
    for entry in entries {
        let (located, contribution) = check_one(entry, overlay, &mut loaded);
        for (uri, diagnostic) in located {
            by_uri.entry(uri).or_default().push(diagnostic);
        }
        if let Some(contribution) = contribution {
            index.absorb(contribution);
        }
    }

    for (doc, entry) in &docs {
        // A doc that is its own entry was loaded (or failed loudly) above;
        // non-`.wb` docs (the manifest) are never in the loaded set.
        if *doc == entry || doc.extension().is_none_or(|ext| ext != "wb") {
            continue;
        }
        let canonical = doc.canonicalize().unwrap_or_else(|_| (*doc).clone());
        if loaded.contains(&canonical) {
            continue;
        }
        if let Some(uri) = uri::to_uri(doc) {
            by_uri.entry(uri).or_default().push(unlinked(entry));
        }
        // Parse the orphan standalone so its top-level names show up in
        // auto-import and `extend` completion — the window in which the
        // author is wiring the new file into the project.
        let text = match overlay.get(&canonical) {
            Some(text) => text.to_string(),
            None => std::fs::read_to_string(&canonical).unwrap_or_default(),
        };
        if let Ok(lexemes) = lex(&text, FileId(0)) {
            let tokens = significant(&lexemes);
            if let Some(file) = parse_file(tokens, FileId(0), &text).file {
                index.add_unlinked(canonical, &file);
            }
        }
    }
    (by_uri, index)
}

/// The notice for an open file its project never loads: anchored at the
/// top of the file, severity information. It is the only diagnostic such
/// a file can carry — nothing else looks at its contents.
fn unlinked(entry: &Path) -> Diagnostic {
    let entry = entry
        .file_name()
        .map_or_else(|| entry.display().to_string(), |n| n.display().to_string());
    Diagnostic {
        range: Range::default(),
        severity: Some(DiagnosticSeverity::INFORMATION),
        code: Some(NumberOrString::String("wirebug::unlinked_file".to_string())),
        source: Some("wirebug".to_string()),
        message: format!(
            "file is not included in the project: no `use` or `fragment` chain from `{entry}` reaches it, so it is not checked\nadd `use <Component> from \"<path>\";`, or `fragment \"<path>\";` for a file of `extend`s and views, in a project file to include it"
        ),
        ..Diagnostic::default()
    }
}

/// Run the pipeline for one project entry — `check_project`'s stages over
/// the overlay, through the same `pipeline::check_loaded` — converting each
/// problem to a located diagnostic and snapshotting the resolved registry
/// for completion. Every file the load
/// pulled in is recorded (by its loader-canonical path) into `loaded`, so
/// the caller can spot open documents no project reached.
fn check_one(
    entry: &Path,
    overlay: &Overlay,
    loaded: &mut HashSet<PathBuf>,
) -> (Vec<(Uri, Diagnostic)>, Option<CompletionIndex>) {
    let (project, mut problems) = project::load_with(entry, overlay);

    let mut files = HashMap::new();
    let mut index = None;
    if let Some(project) = &project {
        for file in &project.files {
            loaded.insert(file.path.clone());
            if let Some(uri) = uri::to_uri(&file.path) {
                let key = file.path.display().to_string();
                files.insert(key, (uri, LineIndex::new(&file.src), file.src.as_str()));
            }
        }

        let checked = pipeline::check_loaded(project, std::mem::take(&mut problems));
        index = Some(complete::build_index(project, &checked.resolved));
        problems = checked.problems;
    }

    let located = problems
        .iter()
        .filter_map(|problem| convert(problem, &files, entry))
        .collect();
    (located, index)
}

type FileTable<'a> = HashMap<String, (Uri, LineIndex, &'a str)>;

/// Convert one [`Problem`] to `(uri, diagnostic)` via its miette surface:
/// the primary label gives the range, secondary labels and the labels of
/// related notes become related information, and a span-less problem anchors at the top of the entry
/// file.
fn convert(problem: &Problem, files: &FileTable, entry: &Path) -> Option<(Uri, Diagnostic)> {
    let labels: Vec<miette::LabeledSpan> =
        problem.labels().map(Iterator::collect).unwrap_or_default();

    let (uri, range) = match labels.first() {
        Some(primary) => locate(problem, primary, files)?,
        None => (uri::to_uri(entry)?, Range::default()),
    };

    // Secondary labels share the problem's file; a related note (e.g. the
    // first of two same-titled views) brings its own, possibly another, file.
    let secondary = labels
        .into_iter()
        .skip(1)
        .map(|label| (problem as &dyn miette::Diagnostic, label));
    let notes = problem.related().into_iter().flatten().flat_map(|note| {
        note.labels()
            .into_iter()
            .flatten()
            .map(move |label| (note, label))
    });
    let related: Vec<DiagnosticRelatedInformation> = secondary
        .chain(notes)
        .filter_map(|(owner, label)| {
            let (uri, range) = locate(owner, &label, files)?;
            Some(DiagnosticRelatedInformation {
                location: Location { uri, range },
                message: label.label().unwrap_or("related").to_string(),
            })
        })
        .collect();

    let severity = match problem.severity() {
        Some(miette::Severity::Warning) => DiagnosticSeverity::WARNING,
        _ => DiagnosticSeverity::ERROR,
    };

    let mut message = problem.to_string();
    if let Some(help) = problem.help() {
        message = format!("{message}\n{help}");
    }

    Some((
        uri,
        Diagnostic {
            range,
            severity: Some(severity),
            code: problem
                .code()
                .map(|code| NumberOrString::String(code.to_string())),
            source: Some("wirebug".to_string()),
            message,
            related_information: (!related.is_empty()).then_some(related),
            ..Diagnostic::default()
        },
    ))
}

/// Resolve one label to a file URI and range. The label's file comes back
/// out of its diagnostic's own `#[source_code]` (its `NamedSource` name is the
/// path string the loader stamped); a file the project also loaded gets a
/// precise UTF-16 range via its [`LineIndex`], anything else (e.g.
/// `wirebug.toml`) falls back to miette's char-counted line/column.
fn locate(
    problem: &dyn miette::Diagnostic,
    label: &miette::LabeledSpan,
    files: &FileTable,
) -> Option<(Uri, Range)> {
    let source = problem.source_code()?;
    let contents = source.read_span(label.inner(), 0, 0).ok()?;
    let name = contents.name()?.to_string();

    if let Some((uri, index, src)) = files.get(&name) {
        let start = index.position(src, label.offset());
        let end = index.position(src, label.offset() + label.len());
        return Some((uri.clone(), Range::new(start, end)));
    }

    // Not a loaded `.wb` file: trust miette's line/column for the start
    // and leave the range zero-width. Char columns equal UTF-16 columns
    // for the ASCII content this covers in practice.
    let start = Position::new(contents.line() as u32, contents.column() as u32);
    let uri = uri::to_uri(Path::new(&name))?;
    Some((uri, Range::new(start, start)))
}

/// Fold the previously-published URI set into a fresh result: any URI we
/// reported on last cycle but not this one gets an explicit empty entry,
/// clearing its squiggles client-side.
pub(crate) fn clear_stale(
    by_uri: &mut HashMap<Uri, Vec<Diagnostic>>,
    published: &std::collections::HashSet<Uri>,
) {
    for stale in published {
        by_uri.entry(stale.clone()).or_default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::str::FromStr;

    fn write(dir: &Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, body).expect("write");
        path
    }

    fn manifest(dir: &Path) {
        write(
            dir,
            "wirebug.toml",
            "[project]\nname = \"test\"\nversion = \"0.0.0\"\n",
        );
    }

    /// A two-file project where main.wb wires a port that `lamp.wb`
    /// doesn't declare — the error must land on main.wb with a real span.
    #[test]
    fn unknown_port_lands_on_the_wiring_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        manifest(dir.path());
        write(
            dir.path(),
            "lamp.wb",
            "component Lamp { pub port a \"A\"; }\n",
        );
        let main = write(
            dir.path(),
            "main.wb",
            "use Lamp from \"lamp.wb\";\ncomponent Root {\n    l: Lamp;\n    pub port p \"P\";\n    wire red 1 [p, l.bogus];\n}\n",
        );

        let (by_uri, _) = check_open_documents([main.clone()].iter(), &Overlay::default());
        let main_uri = uri::to_uri(&main.canonicalize().unwrap()).unwrap();
        let diags = by_uri.get(&main_uri).expect("diagnostics on main.wb");

        let unknown = diags
            .iter()
            .find(|d| {
                matches!(&d.code, Some(NumberOrString::String(c)) if c == "wirebug::unknown_port")
            })
            .expect("an unknown_port diagnostic");
        assert_eq!(unknown.severity, Some(DiagnosticSeverity::ERROR));
        assert_eq!(unknown.range.start.line, 4, "the wire line");
        assert_ne!(unknown.range.start, unknown.range.end, "non-empty span");
    }

    /// Every broken statement of a buffer gets its own squiggle at once,
    /// with none for what the skipped statements leave missing (the wire
    /// to `p`, whose port is the first broken line).
    #[test]
    fn each_broken_statement_is_its_own_diagnostic() {
        let dir = tempfile::tempdir().expect("tempdir");
        manifest(dir.path());
        write(
            dir.path(),
            "lamp.wb",
            "component Lamp { pub port a \"A\"; pub port b \"B\"; }\n",
        );
        let main = write(
            dir.path(),
            "main.wb",
            "use Lamp from \"lamp.wb\";\ncomponent Root { l: Lamp; }\n",
        );

        let mut overlay = Overlay::default();
        overlay.insert(
            &main,
            "use Lamp from \"lamp.wb\";\ncomponent Root {\n    l: Lamp;\n    pub port p \"P\" pin;\n    wire red [p, l.a];\n    wire red 1 [p, l.a];\n}\nview schematic \"S\" {\n    include l at (0 0);\n}\n"
                .to_string(),
        );
        let (by_uri, _) = check_open_documents([main.clone()].iter(), &overlay);
        let main_uri = uri::to_uri(&main.canonicalize().unwrap()).unwrap();
        let lines: Vec<(String, u32)> = by_uri
            .get(&main_uri)
            .expect("diagnostics on main.wb")
            .iter()
            .map(|d| {
                let Some(NumberOrString::String(code)) = &d.code else {
                    panic!("diagnostic without a code: {d:?}");
                };
                (code.clone(), d.range.start.line)
            })
            .collect();
        let parse = || "wirebug::parse".to_string();
        assert_eq!(lines, [(parse(), 3), (parse(), 4), (parse(), 8)]);
    }

    /// The overlay drives the check: an error introduced only in the
    /// buffer must surface without touching the disk.
    #[test]
    fn overlay_text_is_what_gets_checked() {
        let dir = tempfile::tempdir().expect("tempdir");
        manifest(dir.path());
        let main = write(
            dir.path(),
            "main.wb",
            "component Root { pub port p \"P\"; }\n",
        );

        let mut overlay = Overlay::default();
        overlay.insert(&main, "component Root { pub port p \"P\" @ }\n".to_string());
        let (by_uri, _) = check_open_documents([main.clone()].iter(), &overlay);
        let main_uri = uri::to_uri(&main.canonicalize().unwrap()).unwrap();
        assert!(
            by_uri.get(&main_uri).is_some_and(|d| !d.is_empty()),
            "expected the overlay's lex error: {by_uri:?}"
        );
    }

    /// Two views titled alike in different files: the warning lands on the
    /// repeat's file and points at the first view, in the other file, as
    /// related information.
    #[test]
    fn duplicate_view_title_relates_the_first_view_in_another_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        manifest(dir.path());
        let main = write(
            dir.path(),
            "main.wb",
            "use Root from \"more.wb\";\ncomponent Root { }\nview schematic \"S\" { }\n",
        );
        let more = write(
            dir.path(),
            "more.wb",
            "extend Root { }\nview schematic \"S\" { }\n",
        );

        let (by_uri, _) = check_open_documents([main.clone()].iter(), &Overlay::default());
        let main_uri = uri::to_uri(&main.canonicalize().unwrap()).unwrap();
        let more_uri = uri::to_uri(&more.canonicalize().unwrap()).unwrap();
        let diags = by_uri.get(&more_uri).expect("diagnostics on more.wb");
        let dup = diags
            .iter()
            .find(|d| {
                matches!(&d.code, Some(NumberOrString::String(c)) if c == "wirebug::duplicate_view_title")
            })
            .expect("a duplicate_view_title diagnostic");
        assert_eq!(dup.severity, Some(DiagnosticSeverity::WARNING));
        assert_eq!(dup.range.start.line, 1, "the repeat's view line");
        let related = dup.related_information.as_deref().expect("related info");
        let [first] = related else {
            panic!("expected one related location, got {related:?}");
        };
        assert_eq!(first.location.uri, main_uri);
        assert_eq!(first.location.range.start.line, 2, "the first view's line");
        assert_eq!(first.message, "first titled here");
    }

    /// A name of each kind declared in two fragment files: each error is on the
    /// repeat and points at the first declaration in its own file.
    #[test]
    fn a_name_declared_in_two_fragment_files_relates_the_first_in_its_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        manifest(dir.path());
        let main = write(
            dir.path(),
            "main.wb",
            "fragment \"loom.wb\";\n\n\ncomponent Lamp { }\ncomponent Root {\n    \
             horn: Lamp;\n    pub port gnd \"GND\";\n    connector j1 { }\n    cable w1 { }\n}\n",
        );
        let loom = write(
            dir.path(),
            "loom.wb",
            "use Lamp from \"main.wb\";\nextend Root {\n    horn: Lamp;\n    port gnd \"GND\";\n    \
             connector j1 { }\n    cable w1 { }\n}\n",
        );

        let (by_uri, _) = check_open_documents([main.clone()].iter(), &Overlay::default());
        let main_uri = uri::to_uri(&main.canonicalize().unwrap()).unwrap();
        let loom_uri = uri::to_uri(&loom.canonicalize().unwrap()).unwrap();
        let diags = by_uri.get(&loom_uri).expect("diagnostics on loom.wb");
        for (code, repeat_line, first_line, message) in [
            ("wirebug::duplicate_instance", 2, 5, "first used here"),
            ("wirebug::duplicate_port", 3, 6, "first declared here"),
            ("wirebug::duplicate_connector_name", 4, 7, "first used here"),
            ("wirebug::duplicate_cable_name", 5, 8, "first used here"),
        ] {
            let dup = diags
                .iter()
                .find(|d| matches!(&d.code, Some(NumberOrString::String(c)) if c == code))
                .unwrap_or_else(|| panic!("no {code}: {diags:?}"));
            assert_eq!(dup.severity, Some(DiagnosticSeverity::ERROR));
            assert_eq!(dup.range.start.line, repeat_line, "{code}");
            let related = dup.related_information.as_deref().expect("related info");
            let [first] = related else {
                panic!("expected one related location, got {related:?}");
            };
            assert_eq!(first.location.uri, main_uri, "{code}");
            assert_eq!(first.location.range.start.line, first_line, "{code}");
            assert_eq!(first.message, message);
        }
    }

    #[test]
    fn overlapping_includes_are_published_with_both_includes() {
        let dir = tempfile::tempdir().expect("tempdir");
        manifest(dir.path());
        write(
            dir.path(),
            "lamp.wb",
            "component Lamp { pub port a \"A\"; }\n",
        );
        let main = write(
            dir.path(),
            "main.wb",
            "use Lamp from \"lamp.wb\";\ncomponent Root {\n    l: Lamp;\n    m: Lamp;\n}\nview schematic \"S\" {\n    include l at (0, 0);\n    include m at (1, 1);\n}\n",
        );

        let (by_uri, _) = check_open_documents([main.clone()].iter(), &Overlay::default());
        let main_uri = uri::to_uri(&main.canonicalize().unwrap()).unwrap();
        let diags = by_uri.get(&main_uri).expect("diagnostics on main.wb");
        let overlap = diags
            .iter()
            .find(|d| {
                matches!(&d.code, Some(NumberOrString::String(c)) if c == "wirebug::overlapping_includes")
            })
            .expect("an overlapping_includes diagnostic");
        assert_eq!(overlap.severity, Some(DiagnosticSeverity::ERROR));
        assert_eq!(overlap.range.start.line, 7, "the later include's line");
        let related = overlap
            .related_information
            .as_deref()
            .expect("related info");
        let [first] = related else {
            panic!("expected one related location, got {related:?}");
        };
        assert_eq!(
            first.location.range.start.line, 6,
            "the earlier include's line"
        );
        assert_eq!(first.message, "`l` is placed here");
    }

    #[test]
    fn warning_severity_maps_to_warning() {
        let dir = tempfile::tempdir().expect("tempdir");
        manifest(dir.path());
        write(
            dir.path(),
            "lamp.wb",
            "component Lamp { pub port a \"A\"; }\n",
        );
        // Imported but never instantiated — the unused-import warning.
        let main = write(
            dir.path(),
            "main.wb",
            "use Lamp from \"lamp.wb\";\ncomponent Root { pub port p \"P\"; }\n",
        );

        let (by_uri, _) = check_open_documents([main.clone()].iter(), &Overlay::default());
        let main_uri = uri::to_uri(&main.canonicalize().unwrap()).unwrap();
        let diags = by_uri.get(&main_uri).expect("diagnostics on main.wb");
        assert!(
            diags
                .iter()
                .any(|d| d.severity == Some(DiagnosticSeverity::WARNING)),
            "expected a warning: {diags:?}"
        );
    }

    fn unlinked_notice(diags: &[Diagnostic]) -> Option<&Diagnostic> {
        diags.iter().find(
            |d| matches!(&d.code, Some(NumberOrString::String(c)) if c == "wirebug::unlinked_file"),
        )
    }

    /// A `.wb` file inside a project that nothing `use`s from the entry is
    /// never loaded — it must get the explicit unlinked-file notice rather
    /// than silence.
    #[test]
    fn file_outside_the_use_tree_gets_an_unlinked_notice() {
        let dir = tempfile::tempdir().expect("tempdir");
        manifest(dir.path());
        write(
            dir.path(),
            "main.wb",
            "component Root { pub port p \"P\"; }\n",
        );
        let orphan = write(
            dir.path(),
            "orphan.wb",
            "component Orphan { pub port a \"A\"; }\n",
        );

        let (by_uri, _) = check_open_documents([orphan.clone()].iter(), &Overlay::default());
        let orphan_uri = uri::to_uri(&orphan).unwrap();
        let diags = by_uri.get(&orphan_uri).expect("a notice on orphan.wb");
        let notice = unlinked_notice(diags).expect("the unlinked_file notice");
        assert_eq!(notice.severity, Some(DiagnosticSeverity::INFORMATION));
        assert_eq!(notice.range, Range::default(), "anchored at the top");
        assert!(
            notice.message.contains("main.wb"),
            "names the entry: {}",
            notice.message
        );
    }

    /// An unlinked file's top-level names still reach the completion
    /// index, so `use ‸` in a project file can auto-import the fragment
    /// being wired in.
    #[test]
    fn unlinked_file_definitions_are_auto_import_candidates() {
        let dir = tempfile::tempdir().expect("tempdir");
        manifest(dir.path());
        let main = write(dir.path(), "main.wb", "component Root { }\n");
        let orphan = write(
            dir.path(),
            "charging.wb",
            "extend Root { }\nconnector_type Ccs2 \"CCS2 inlet\" {\n}\n",
        );

        let (_, index) = check_open_documents([main.clone(), orphan].iter(), &Overlay::default());
        let main = main.canonicalize().expect("canonical main");
        let items = index.complete(&main, "use \n", "use ".len());
        let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
        assert!(labels.contains(&"Root"), "{labels:?}"); // the orphan's extend
        assert!(labels.contains(&"Ccs2"), "{labels:?}");
        let root = items.iter().find(|i| i.label == "Root").unwrap();
        assert_eq!(
            root.insert_text.as_deref(),
            Some("Root from \"charging.wb\";")
        );
    }

    /// A file the entry's `use` chain reaches is loaded and checked — no
    /// unlinked notice.
    #[test]
    fn used_file_gets_no_unlinked_notice() {
        let dir = tempfile::tempdir().expect("tempdir");
        manifest(dir.path());
        let lamp = write(
            dir.path(),
            "lamp.wb",
            "component Lamp { pub port a \"A\"; }\n",
        );
        write(
            dir.path(),
            "main.wb",
            "use Lamp from \"lamp.wb\";\ncomponent Root { l: Lamp; }\n",
        );

        let (by_uri, _) = check_open_documents([lamp.clone()].iter(), &Overlay::default());
        let lamp_uri = uri::to_uri(&lamp).unwrap();
        let diags = by_uri.get(&lamp_uri).map(Vec::as_slice).unwrap_or(&[]);
        assert!(unlinked_notice(diags).is_none(), "{diags:?}");
    }

    /// A file only a `fragment` reaches is part of the project as much as
    /// a `use`d one: it is checked, and gets no unlinked notice.
    #[test]
    fn file_only_a_fragment_reaches_gets_no_unlinked_notice() {
        let dir = tempfile::tempdir().expect("tempdir");
        manifest(dir.path());
        std::fs::create_dir(dir.path().join("systems")).expect("mkdir");
        let lamps = write(
            dir.path(),
            "systems/lamps.wb",
            "extend Root {\n    pub port wire \"W\";\n}\n",
        );
        write(
            dir.path(),
            "main.wb",
            "fragment \"systems/lamps.wb\";\ncomponent Root { }\n",
        );

        let (by_uri, _) = check_open_documents([lamps.clone()].iter(), &Overlay::default());
        let lamps_uri = uri::to_uri(&lamps).unwrap();
        let diags = by_uri.get(&lamps_uri).map(Vec::as_slice).unwrap_or(&[]);
        assert!(unlinked_notice(diags).is_none(), "{diags:?}");
        assert!(
            diags.iter().any(
                |d| matches!(&d.code, Some(NumberOrString::String(c)) if c == "wirebug::reserved_word")
            ),
            "the file is checked: {diags:?}"
        );
    }

    /// An unlinked file of `extend`s is what `fragment ‸` offers, so the
    /// fresh fragment can be wired in by its path.
    #[test]
    fn unlinked_extend_file_is_a_fragment_candidate() {
        let dir = tempfile::tempdir().expect("tempdir");
        manifest(dir.path());
        // `parts.wb` is in the project, but holds nothing to pull in.
        write(dir.path(), "parts.wb", "component Part { }\n");
        let main = write(
            dir.path(),
            "main.wb",
            "use Part from \"parts.wb\";\ncomponent Root { p: Part; }\n",
        );
        std::fs::create_dir(dir.path().join("systems")).expect("mkdir");
        let orphan = write(dir.path(), "systems/charging.wb", "extend Root { }\n");

        let (_, index) = check_open_documents([main.clone(), orphan].iter(), &Overlay::default());
        let main = main.canonicalize().expect("canonical main");
        let items = index.complete(&main, "fragment \n", "fragment ".len());
        let offered: Vec<(&str, Option<&str>)> = items
            .iter()
            .map(|i| (i.label.as_str(), i.insert_text.as_deref()))
            .collect();
        assert_eq!(
            offered,
            [("systems/charging.wb", Some("\"systems/charging.wb\";"))]
        );
    }

    /// A `.wb` file with no `wirebug.toml` above it is checked as its own
    /// single-file entry — out of scope for the unlinked notice.
    #[test]
    fn file_outside_any_project_gets_no_unlinked_notice() {
        let dir = tempfile::tempdir().expect("tempdir");
        let lone = write(
            dir.path(),
            "lone.wb",
            "component Lone { pub port a \"A\"; }\n",
        );

        let (by_uri, _) = check_open_documents([lone.clone()].iter(), &Overlay::default());
        let lone_uri = uri::to_uri(&lone).unwrap();
        let diags = by_uri.get(&lone_uri).map(Vec::as_slice).unwrap_or(&[]);
        assert!(unlinked_notice(diags).is_none(), "{diags:?}");
    }

    #[test]
    fn fixed_file_gets_an_explicit_empty_publish() {
        let healed = Uri::from_str("file:///tmp/healed.wb").unwrap();
        let still = Uri::from_str("file:///tmp/still.wb").unwrap();
        let mut by_uri: HashMap<Uri, Vec<Diagnostic>> =
            HashMap::from([(still.clone(), vec![Diagnostic::default()])]);
        let published = HashSet::from([healed.clone(), still.clone()]);

        clear_stale(&mut by_uri, &published);
        assert_eq!(by_uri.get(&healed).map(Vec::len), Some(0), "cleared");
        assert_eq!(by_uri.get(&still).map(Vec::len), Some(1), "kept");
    }
}
