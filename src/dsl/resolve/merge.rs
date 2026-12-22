//! Merge groups: the `extend` machinery. A top-level component authored as
//! several fragments (one `component` root plus `extend`s) resolves as one
//! flat namespace; this module owns the group bookkeeping, seats each
//! group's canonical fragment, and reports orphans and cross-fragment
//! duplicates.

use std::collections::HashMap;

use crate::dsl::ast;
use crate::dsl::diagnostics::{
    DeclaredName, OrphanFragmentCause, OtherDeclaration, Problem, SpliceClash,
};
use crate::dsl::span::{FileId, Span};

use super::{ComponentScope, DefId, Resolver};

/// Sets of same-named definition fragments — one `component` root plus its
/// `extend` fragments — that elaborate as a single component sharing a flat
/// namespace. Each group keeps its canonical id (the lone non-`extend` root)
/// first. A definition in no group is a singleton: its own canonical.
#[derive(Default)]
pub struct MergeGroups {
    groups: Vec<Vec<DefId>>,
    of: HashMap<DefId, usize>,
}

impl MergeGroups {
    /// The representative id for `d`'s merged component (itself if unmerged).
    pub fn canonical(&self, d: DefId) -> DefId {
        match self.of.get(&d) {
            Some(&g) => self.groups[g][0],
            None => d,
        }
    }

    /// Every fragment id of `d`'s component, canonical first (just `[d]` when
    /// `d` belongs to no merge group).
    pub fn fragments(&self, d: DefId) -> Vec<DefId> {
        match self.of.get(&d) {
            Some(&g) => self.groups[g].clone(),
            None => vec![d],
        }
    }

    /// Union `a` and `b` into one group, creating or joining as needed.
    pub(super) fn link(&mut self, a: DefId, b: DefId) {
        match (self.of.get(&a).copied(), self.of.get(&b).copied()) {
            (None, None) => {
                let g = self.groups.len();
                self.groups.push(vec![a, b]);
                self.of.insert(a, g);
                self.of.insert(b, g);
            }
            (Some(g), None) => {
                self.groups[g].push(b);
                self.of.insert(b, g);
            }
            (None, Some(g)) => {
                self.groups[g].push(a);
                self.of.insert(a, g);
            }
            (Some(ga), Some(gb)) if ga != gb => {
                let moved = std::mem::take(&mut self.groups[gb]);
                for &d in &moved {
                    self.of.insert(d, ga);
                }
                self.groups[ga].extend(moved);
            }
            _ => {}
        }
    }
}

/// Move `id` to the front of `group`, preserving the relative order of the
/// rest. Used to seat a merge group's canonical fragment first.
fn move_first(group: &mut Vec<DefId>, id: DefId) {
    group.retain(|&d| d != id);
    group.insert(0, id);
}

impl<'a> Resolver<'a> {
    /// Settle every merge group's canonical (the lone root `component`) into
    /// first position, and report groups that lack a root (`OrphanFragment`)
    /// or carry two (`DuplicateType`).
    pub(super) fn finalize_groups(&mut self) {
        let mut groups = std::mem::take(&mut self.groups.groups);
        for group in &mut groups {
            if group.is_empty() {
                continue;
            }
            let roots: Vec<DefId> = group
                .iter()
                .copied()
                .filter(|&d| self.defs[d].kind == ast::DefKind::Component)
                .collect();
            match roots.as_slice() {
                // Rootless groups (pure `extend`s) are reported by
                // `report_orphan_fragments`; leave their order untouched.
                [] => {}
                [root] => move_first(group, *root),
                [first, rest @ ..] => {
                    for &dup in rest {
                        let problem = self.duplicate(
                            DeclaredName::ComponentType,
                            self.defs[dup].name,
                            self.defs[dup].ast.name.span,
                            self.defs[*first].ast.name.span,
                        );
                        self.problems.push(problem);
                    }
                    move_first(group, *first);
                }
            }
        }
        self.groups.groups = groups;
    }

    /// Report every top-level `extend` that never found a `component` to
    /// anchor it — a lone fragment, or a group of fragments with no root.
    /// One diagnostic per orphaned component (keyed on the group's canonical).
    pub(super) fn report_orphan_fragments(&mut self) {
        let orphans: Vec<DefId> = (0..self.defs.len())
            .filter(|&d| self.is_orphan(d) && self.groups.canonical(d) == d)
            .collect();
        for d in orphans {
            self.problems.push(Problem::OrphanFragment {
                name: self.defs[d].name.to_string(),
                cause: self.orphan_cause(d),
                src: self.project.source(self.defs[d].file),
                at: self.defs[d].ast.name.span.into(),
            });
        }
    }

    /// Whether `d` is a top-level `extend` whose merge group has no root
    /// `component`.
    pub(super) fn is_orphan(&self, d: DefId) -> bool {
        let canon = self.groups.canonical(d);
        self.defs[d].parent.is_none() && self.defs[canon].kind == ast::DefKind::Extend
    }

    /// Why the orphaned `extend` `d` merged into nothing: no `component` of
    /// its name, or one not in scope in the files whose lines merge the
    /// `extend`s of `d`'s file (its `fragment`s, and its `use`s of the
    /// name, the lines that would have merged it).
    fn orphan_cause(&self, d: DefId) -> OrphanFragmentCause {
        let name = self.defs[d].name;
        let file = self.defs[d].file;
        let mut defined_in: Vec<FileId> = Vec::new();
        for def in &self.defs {
            if def.parent.is_none()
                && def.kind == ast::DefKind::Component
                && def.name == name
                && !defined_in.contains(&def.file)
            {
                defined_in.push(def.file);
            }
        }
        let mut pulled_in_by: Vec<FileId> = Vec::new();
        for (fi, loaded) in self.project.files.iter().enumerate() {
            let from = FileId(fi);
            let names = |path: &str| self.project.import_target(from, path) == Some(file);
            let pulls = loaded.ast.fragments.iter().any(|f| names(&f.path.node))
                || loaded
                    .ast
                    .uses
                    .iter()
                    .any(|u| u.name.node.as_str() == name && names(&u.path.node));
            if from != file && pulls {
                pulled_in_by.push(from);
            }
        }
        match (defined_in.as_slice(), pulled_in_by.as_slice()) {
            ([], _) => OrphanFragmentCause::Undefined,
            (&[defined], &[by]) => OrphanFragmentCause::PulledInWithoutIt {
                defined_in: self.project.display_path(defined),
                pulled_in_by: self.project.display_path(by),
                use_path: self.project.import_path(by, defined),
            },
            (defined, _) => OrphanFragmentCause::NotInScope {
                defined_in: match defined {
                    &[only] => Some(self.project.display_path(only)),
                    _ => None,
                },
            },
        }
    }

    /// Flat-namespace guards: within a merged component, an instance, port,
    /// connector or cable name declared in two fragments is a duplicate,
    /// reported once.
    pub(super) fn validate_merge_groups(&mut self) {
        let mut problems = Vec::new();
        for group in &self.groups.groups {
            let mut seen: HashMap<(DeclaredName, &str), Span> = HashMap::new();
            for &f in group {
                for (what, name, span) in self.defs[f].declared_names() {
                    if let Some(&first) = seen.get(&(what, name)) {
                        problems.push(self.duplicate(what, name, span, first));
                    } else {
                        seen.insert((what, name), span);
                    }
                }
            }
        }
        self.problems.extend(problems);
    }

    /// A splice's name is unique in its merged component: no port (bare
    /// endpoints name either), instance, inline connector, connector,
    /// cable or other splice of any fragment has it. One problem per
    /// splice that clashes, on the splice, naming the first clash.
    pub(super) fn check_splice_names(&mut self) {
        let mut problems = Vec::new();
        for d in 0..self.defs.len() {
            if self.groups.canonical(d) != d {
                continue;
            }
            let fragments = self.groups.fragments(d);
            let mut taken: Vec<(&str, SpliceClash, Span)> = Vec::new();
            for &f in &fragments {
                let info = &self.defs[f];
                taken.extend(
                    info.ports
                        .iter()
                        .map(|(name, facts)| (name.as_str(), SpliceClash::Port, facts.span)),
                );
                taken.extend(info.instances.iter().map(|(name, facts)| {
                    (name.as_str(), SpliceClash::Instance, facts.ast.name.span)
                }));
                taken.extend(info.inlines.iter().map(|(name, facts)| {
                    (
                        name.as_str(),
                        SpliceClash::InlineConnector,
                        facts.ast.name.span,
                    )
                }));
                for member in &info.ast.members {
                    let (name, what) = match member {
                        ast::Member::Connector(c) => (&c.name, SpliceClash::Connector),
                        ast::Member::ConnectorInstance(c) => (&c.name, SpliceClash::Connector),
                        ast::Member::Cable(c) => (&c.name, SpliceClash::Cable),
                        _ => continue,
                    };
                    taken.push((name.node.as_str(), what, name.span));
                }
            }
            for &f in &fragments {
                for splice in self.defs[f].ast.splices() {
                    let name = splice.name.node.as_str();
                    let at = splice.name.span;
                    if let Some(&(_, other, first)) = taken.iter().find(|(n, ..)| *n == name) {
                        let file = self.defs[f].file;
                        let same_file = first.file == file;
                        problems.push(Problem::DuplicateSpliceName {
                            name: name.to_string(),
                            other,
                            component: self.defs[d].name.to_string(),
                            src: self.project.source(file),
                            at: at.into(),
                            here: same_file.then(|| first.into()),
                            elsewhere: (!same_file)
                                .then(|| OtherDeclaration {
                                    what: other,
                                    name: name.to_string(),
                                    src: self.project.source(first.file),
                                    at: first.into(),
                                })
                                .into_iter()
                                .collect(),
                        });
                    }
                    taken.push((name, SpliceClash::Splice, at));
                }
            }
        }
        self.problems.extend(problems);
    }

    /// Rewrite every type-scope entry to its group's canonical id, so an
    /// instance of a merged type resolves to the one representative def.
    pub(super) fn canonicalize_scopes(&self, scopes: &mut HashMap<FileId, ComponentScope>) {
        for scope in scopes.values_mut() {
            for id in scope.values_mut() {
                *id = self.groups.canonical(*id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use miette::Diagnostic;

    use crate::dsl::diagnostics::Problem;
    use crate::dsl::resolve::testkit::{LEAF, codes, has, placed, problems, with_resolved};

    #[test]
    fn extend_fragment_merges_into_the_root_component() {
        with_resolved(
            &[
                (
                    "main.wb",
                    "use vehicle from \"traction.wb\";\nuse leaf from \"leaf.wb\";\n\
                     component vehicle { pack: leaf \"Pack\"; }\n",
                ),
                (
                    "traction.wb",
                    "use leaf from \"leaf.wb\";\n\
                     extend vehicle { inv: leaf \"Inv\"; wire red 1 [pack.a, inv.a]; }\n",
                ),
                ("leaf.wb", LEAF),
            ],
            |r| {
                assert!(r.problems.is_empty(), "problems: {:?}", codes(&r.problems));
                let root = r.root.expect("vehicle is the root");
                // The merged component owns instances from both fragments,
                // flat in one namespace.
                let names: Vec<&str> = r
                    .fragments(root)
                    .into_iter()
                    .flat_map(|f| r.defs[f].instances.keys())
                    .map(|n| n.as_str())
                    .collect();
                assert!(names.contains(&"pack"), "{names:?}");
                assert!(names.contains(&"inv"), "{names:?}");
            },
        );
    }

    #[test]
    fn extend_without_a_root_component_is_orphan() {
        // `main` is its own root (`shell`); the imported `extend vehicle` has
        // no `component vehicle` anywhere.
        let p = problems(&[
            (
                "main.wb",
                "use vehicle from \"frag.wb\";\ncomponent shell { }\n",
            ),
            ("frag.wb", "extend vehicle { }\n"),
        ]);
        assert!(has(&p, "wirebug::orphan_fragment"), "{:?}", codes(&p));
        assert_eq!(
            orphan_helps(&p),
            [
                "introduce the component once with `component vehicle { … }`; other files add to it with `extend vehicle`"
            ]
        );
    }

    /// The help of each `orphan_fragment` among `problems`.
    fn orphan_helps(problems: &[Problem]) -> Vec<String> {
        problems
            .iter()
            .filter(|p| matches!(p, Problem::OrphanFragment { .. }))
            .map(|p| p.help().expect("a help").to_string())
            .collect()
    }

    #[test]
    fn extend_pulled_in_where_its_component_is_not_in_scope_says_where_to_use_it() {
        let p = problems(&[
            (
                "main.wb",
                "fragment \"systems/all.wb\";\ncomponent Vehicle { }\n",
            ),
            ("systems/all.wb", "fragment \"a.wb\";\n"),
            ("systems/a.wb", "extend Vehicle { pub port x \"X\"; }\n"),
        ]);
        assert_eq!(
            p.iter()
                .find(|p| matches!(p, Problem::OrphanFragment { .. }))
                .map(ToString::to_string),
            Some("`extend Vehicle` merges into no `component Vehicle`".to_string())
        );
        assert_eq!(
            orphan_helps(&p),
            [
                "`component Vehicle` is defined in `main.wb`, but `systems/all.wb`, whose line pulls this file in, does not have it in scope, and an `extend` merges only into a component in scope where that line is written: add `use Vehicle from \"../main.wb\";` to `systems/all.wb`, or pull this file in from a file that has `Vehicle` in scope, such as `main.wb`"
            ]
        );
    }

    #[test]
    fn extend_pulled_in_by_several_files_without_its_component_names_where_it_is_defined() {
        let p = problems(&[
            (
                "main.wb",
                "fragment \"b.wb\";\nfragment \"c.wb\";\ncomponent Vehicle { }\n",
            ),
            ("b.wb", "fragment \"a.wb\";\n"),
            ("c.wb", "fragment \"a.wb\";\n"),
            ("a.wb", "extend Vehicle { }\n"),
        ]);
        assert_eq!(
            orphan_helps(&p),
            [
                "`component Vehicle` is defined in `main.wb`, but not in scope where this file is pulled in, and an `extend` merges only into a component in scope where the `fragment` line naming its file is written: `use Vehicle` in the file that holds that line, or in this file"
            ]
        );
    }

    #[test]
    fn extend_loaded_only_by_a_use_of_another_name_is_not_in_scope() {
        // `use lamp` loads a.wb but merges nothing of it: no line that
        // merges a.wb's `extend`s names the file.
        let p = problems(&[
            (
                "main.wb",
                "use lamp from \"a.wb\";\nuse vehicle from \"v.wb\";\n\
                 component m { l: lamp; v: vehicle; }\n",
            ),
            ("a.wb", "component lamp { }\nextend vehicle { }\n"),
            ("v.wb", "component vehicle { }\n"),
        ]);
        assert_eq!(
            orphan_helps(&p),
            [
                "`component vehicle` is defined in `v.wb`, but not in scope where this file is pulled in, and an `extend` merges only into a component in scope where the `fragment` line naming its file is written: `use vehicle` in the file that holds that line, or in this file"
            ]
        );
    }

    #[test]
    fn an_orphaned_extends_wires_are_not_checked() {
        // `pack` lives in the component the `extend` never merged into.
        let p = problems(&[
            (
                "main.wb",
                "use leaf from \"leaf.wb\";\nfragment \"all.wb\";\n\
                 component vehicle { pack: leaf \"Pack\"; }\n",
            ),
            ("all.wb", "fragment \"a.wb\";\n"),
            (
                "a.wb",
                "use leaf from \"leaf.wb\";\n\
                 extend vehicle { inv: leaf \"Inv\"; wire red 1 [pack.a, inv.a]; }\n\
                 view schematic \"A\" { include pack at (2, 2) ports { east: a; } }\n",
            ),
            ("leaf.wb", LEAF),
        ]);
        assert!(has(&p, "wirebug::orphan_fragment"), "{:?}", codes(&p));
        assert!(!has(&p, "wirebug::unknown_instance"), "{:?}", codes(&p));
        assert!(!has(&p, "wirebug::unknown_include"), "{:?}", codes(&p));
    }

    /// The code and the message of each problem of a one-file component
    /// `m` with `members`.
    fn clashes(members: &str) -> Vec<String> {
        problems(&[(
            "main.wb",
            &format!("component leaf {{ pub port a \"A\"; }}\ncomponent m {{ {members} }}\n"),
        )])
        .iter()
        .map(ToString::to_string)
        .collect()
    }

    #[test]
    fn a_splice_takes_a_name_nothing_else_in_its_component_has() {
        for (members, other) in [
            ("pub port sp \"SP\"; splice sp;", "a port"),
            ("splice sp; port sp \"SP\";", "a port"),
            ("sp: leaf; splice sp;", "an instance"),
            (
                "inline sp { port a \"A\" pin 1; } splice sp;",
                "an inline connector",
            ),
            (
                "connector sp { port a \"A\" pin 1; } splice sp;",
                "a connector",
            ),
            ("cable sp { } splice sp;", "a cable"),
            ("splice sp; splice sp;", "another splice"),
        ] {
            let found = clashes(members);
            assert!(
                found.contains(&format!("splice `sp` has the same name as {other} of `m`")),
                "{members}: {found:?}"
            );
        }
        assert!(clashes("splice sp; splice sq;").is_empty());
    }

    #[test]
    fn a_splice_clashing_with_a_port_of_another_fragment_points_at_both() {
        use miette::Diagnostic;
        let p = problems(&[
            (
                "main.wb",
                "fragment \"loom.wb\";\ncomponent m { pub port gnd \"GND\"; }\n",
            ),
            ("loom.wb", "extend m { splice gnd; }\n"),
        ]);
        let [problem] = p.as_slice() else {
            panic!("one problem: {:?}", codes(&p));
        };
        assert!(has(&p, "wirebug::duplicate_splice_name"));
        // One label, on the splice; the port is a related note in its file.
        assert_eq!(problem.labels().into_iter().flatten().count(), 1);
        let related: Vec<String> = problem
            .related()
            .into_iter()
            .flatten()
            .map(ToString::to_string)
            .collect();
        assert_eq!(related, ["a port `gnd` is declared here"]);
    }

    #[test]
    fn a_name_declared_in_two_fragment_files_labels_each_declaration_in_its_file() {
        for (root, extend, repeat, first) in [
            (
                "dup: leaf \"D\";",
                "dup: leaf \"D2\";",
                "wirebug::duplicate_instance @ loom.wb: reused here `dup`",
                "instance name `dup` first used here @ main.wb: first used here `dup`",
            ),
            // An inline connector shares the instances' namespace.
            (
                "dup: leaf \"D\";",
                "inline dup { port x \"X\" pin 1; }",
                "wirebug::duplicate_instance @ loom.wb: reused here `dup`",
                "instance name `dup` first used here @ main.wb: first used here `dup`",
            ),
            (
                "pub port gnd \"GND\";",
                "port gnd \"GND\";",
                "wirebug::duplicate_port @ loom.wb: redeclared here `gnd`",
                "port name `gnd` first declared here @ main.wb: first declared here `gnd`",
            ),
            (
                "connector j1 { port a \"A\" pin 1; }",
                "connector j1 { port b \"B\" pin 1; }",
                "wirebug::duplicate_connector_name @ loom.wb: reused here `j1`",
                "connector designator `j1` first used here @ main.wb: first used here `j1`",
            ),
            // A typed connector's designator is one like an inline body's.
            (
                "connector j1 { port a \"A\" pin 1; }",
                "connector j1: Plug { port b \"B\" pin 1; }",
                "wirebug::duplicate_connector_name @ loom.wb: reused here `j1`",
                "connector designator `j1` first used here @ main.wb: first used here `j1`",
            ),
            (
                "cable w1 { }",
                "cable w1 { }",
                "wirebug::duplicate_cable_name @ loom.wb: reused here `w1`",
                "cable designator `w1` first used here @ main.wb: first used here `w1`",
            ),
        ] {
            let p = problems(&[
                (
                    "main.wb",
                    &format!(
                        "use leaf from \"leaf.wb\";\nfragment \"loom.wb\";\n\
                         component vehicle {{ {root} }}\n"
                    ),
                ),
                (
                    "loom.wb",
                    &format!(
                        "use leaf from \"leaf.wb\";\nconnector_type Plug \"Plug 1p\" {{ }}\n\
                         extend vehicle {{ {extend} }}\n"
                    ),
                ),
                ("leaf.wb", LEAF),
            ]);
            assert_eq!(placed(&p), [repeat, first], "{extend}");
        }
    }

    #[test]
    fn two_fragments_of_one_file_label_both_declarations_of_a_name() {
        let p = problems(&[(
            "main.wb",
            "component vehicle { pub port gnd \"GND\"; }\nextend vehicle { port gnd \"GND\"; }\n",
        )]);
        assert_eq!(
            placed(&p),
            ["wirebug::duplicate_port @ main.wb: redeclared here `gnd`, first declared here `gnd`"]
        );
    }

    #[test]
    fn each_repeat_of_a_designator_is_reported_once() {
        for (one, code, noun) in [
            (
                "connector x { }",
                "duplicate_connector_name",
                "connector designator",
            ),
            ("cable x { }", "duplicate_cable_name", "cable designator"),
        ] {
            let repeat = format!("wirebug::{code} @ loom.wb: reused here `x`");
            let note = format!("{noun} `x` first used here @ main.wb: first used here `x`");
            // The repeat within the one body, and no echo from the merge.
            let p = problems(&[
                ("main.wb", "fragment \"loom.wb\";\ncomponent vehicle { }\n"),
                ("loom.wb", &format!("extend vehicle {{ {one} {one} }}\n")),
            ]);
            assert_eq!(placed(&p), [format!("{repeat}, first used here `x`")]);

            // One in the root, one in each of two fragments.
            let p = problems(&[
                (
                    "main.wb",
                    &format!(
                        "fragment \"loom.wb\";\nfragment \"aft.wb\";\n\
                         component vehicle {{ {one} }}\n"
                    ),
                ),
                ("loom.wb", &format!("extend vehicle {{ {one} }}\n")),
                ("aft.wb", &format!("extend vehicle {{ {one} }}\n")),
            ]);
            assert_eq!(
                placed(&p),
                [
                    repeat.clone(),
                    note.clone(),
                    repeat.replace("loom.wb", "aft.wb"),
                    note
                ]
            );
        }
    }

    #[test]
    fn a_connector_a_cable_and_an_instance_may_share_a_name_across_fragments() {
        // As within one body: each kind has a namespace of its own.
        let p = problems(&[(
            "main.wb",
            "component leaf { }\ncomponent vehicle { connector x { } }\n\
             extend vehicle { cable x { } }\nextend vehicle { x: leaf; }\n",
        )]);
        assert!(p.is_empty(), "unexpected problems: {:?}", codes(&p));
    }

    #[test]
    fn two_root_components_one_extend_joins_are_each_labelled_in_their_file() {
        // Each file's `fragment` line merges the one `extend` into its own
        // `component`, so the group ends up with two roots.
        let p = problems(&[
            (
                "main.wb",
                "// the first of the two\nfragment \"loom.wb\";\nfragment \"other.wb\";\n\
                 component vehicle { }\n",
            ),
            ("loom.wb", "extend vehicle { }\n"),
            (
                "other.wb",
                "fragment \"loom.wb\";\ncomponent vehicle { }\nview schematic \"V\" { }\n",
            ),
        ]);
        assert_eq!(
            placed(&p),
            [
                "wirebug::duplicate_type @ other.wb: redefined here `vehicle`",
                "component type `vehicle` first defined here @ main.wb: first defined here `vehicle`"
            ]
        );
    }
}
