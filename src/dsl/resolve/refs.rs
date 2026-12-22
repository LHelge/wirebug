//! Reference binding: the flat-namespace lookups (instances, inlines,
//! ports — merge-group aware) and the passes that bind every reference to
//! its declaration: instance types, connector-instance and inline-half
//! connector types, and wire endpoints.

use std::collections::HashMap;

use crate::dsl::ast::{self, Member};
use crate::dsl::diagnostics::Problem;
use crate::dsl::ir::{CableName, ConnectorName, InstanceName, PortName, SpliceName};
use crate::dsl::span::{FileId, Span, Spanned};

use super::{ConnectorTypeId, DefId, InlineFacts, InstFacts, PortFacts, Resolver};

/// What an endpoint ends: a conductor (a wire, or a cable's) or a shield's
/// drain, which may not land on a splice.
#[derive(Clone, Copy)]
enum EndOwner {
    Conductor,
    Shield,
}

impl<'a> Resolver<'a> {
    /// Find an instance by name across every fragment of `d`'s merged
    /// component (the flat namespace).
    pub(super) fn lookup_instance(&self, d: DefId, name: &InstanceName) -> Option<&InstFacts<'a>> {
        self.groups
            .fragments(d)
            .into_iter()
            .find_map(|f| self.defs[f].instances.get(name))
    }

    /// Find an inline connector by name across every fragment of `d`'s
    /// merged component (inlines share the instance namespace).
    pub(super) fn lookup_inline(&self, d: DefId, name: &InstanceName) -> Option<&InlineFacts<'a>> {
        self.groups
            .fragments(d)
            .into_iter()
            .find_map(|f| self.defs[f].inlines.get(name))
    }

    /// Find a port by name across every fragment of `d`'s merged component.
    pub(super) fn lookup_port(&self, d: DefId, name: &PortName) -> Option<&PortFacts<'a>> {
        self.groups
            .fragments(d)
            .into_iter()
            .find_map(|f| self.defs[f].ports.get(name))
    }

    /// Find a splice by name across every fragment of `d`'s merged
    /// component (splices share the own ports' namespace).
    pub(super) fn lookup_splice(&self, d: DefId, name: &SpliceName) -> Option<&'a ast::Splice> {
        self.groups
            .fragments(d)
            .into_iter()
            .find_map(|f| self.defs[f].splices.get(name).copied())
    }

    /// Find a cable by name across every fragment of `d`'s merged component.
    pub(super) fn lookup_cable(&self, d: DefId, name: &CableName) -> Option<&'a ast::Cable> {
        self.groups
            .fragments(d)
            .into_iter()
            .find_map(|f| self.defs[f].cable(name))
    }

    pub(super) fn resolve_instances(&mut self, envs: &[HashMap<String, DefId>]) {
        for (d, env) in envs.iter().enumerate() {
            let pending: Vec<(InstanceName, String, Span)> = self.defs[d]
                .instances
                .iter()
                .map(|(name, facts)| {
                    (
                        name.clone(),
                        facts.ast.type_name.node.as_str().to_string(),
                        facts.ast.type_name.span,
                    )
                })
                .collect();
            let file = self.defs[d].file;
            for (name, type_name, span) in pending {
                match env.get(&type_name) {
                    Some(&tid) => {
                        if let Some(facts) = self.defs[d].instances.get_mut(&name) {
                            facts.type_id = Some(tid);
                        }
                    }
                    None => self.problems.push(Problem::UndefinedType {
                        name: type_name,
                        src: self.project.source(file),
                        at: span.into(),
                    }),
                }
            }
        }
    }

    pub(super) fn resolve_connector_instances(
        &mut self,
        connector_type_scope: &HashMap<FileId, HashMap<String, ConnectorTypeId>>,
    ) {
        for d in 0..self.defs.len() {
            let pending: Vec<(ConnectorName, String, Span)> = self.defs[d]
                .connectors
                .iter()
                .map(|(name, facts)| {
                    (
                        name.clone(),
                        facts.ast.type_name.node.as_str().to_string(),
                        facts.ast.type_name.span,
                    )
                })
                .collect();
            let file = self.defs[d].file;
            let env = &connector_type_scope[&file];
            for (name, type_name, span) in pending {
                match env.get(&type_name) {
                    Some(&tid) => {
                        if let Some(facts) = self.defs[d].connectors.get_mut(&name) {
                            facts.type_id = Some(tid);
                        }
                    }
                    None => self.problems.push(Problem::UndefinedConnectorType {
                        name: type_name,
                        src: self.project.source(file),
                        at: span.into(),
                    }),
                }
            }
        }
    }

    /// Resolve each inline's `male:`/`female:` housing-half lines: validate
    /// the keys and bind each half's connector type through the defining
    /// file's connector-type scope.
    pub(super) fn resolve_inline_halves(
        &mut self,
        connector_type_scope: &HashMap<FileId, HashMap<String, ConnectorTypeId>>,
    ) {
        for d in 0..self.defs.len() {
            let file = self.defs[d].file;
            let env = &connector_type_scope[&file];
            let inline_names: Vec<InstanceName> = self.defs[d].inlines.keys().cloned().collect();
            for name in inline_names {
                let inline_ast = self.defs[d].inlines[&name].ast;
                let mut seen: HashMap<&str, Span> = HashMap::new();
                for half in &inline_ast.halves {
                    let key = half.key.node.as_str();
                    if key != "male" && key != "female" {
                        self.problems.push(Problem::UnknownInlineProperty {
                            key: key.to_string(),
                            src: self.project.source(file),
                            at: half.key.span.into(),
                        });
                        continue;
                    }
                    if let Some(&first) = seen.get(key) {
                        self.problems.push(Problem::DuplicateInlineHalf {
                            half: key.to_string(),
                            src: self.project.source(file),
                            at: half.key.span.into(),
                            first: first.into(),
                        });
                        continue;
                    }
                    seen.insert(key, half.key.span);
                    let type_id = env.get(half.type_name.node.as_str()).copied();
                    if type_id.is_none() {
                        self.problems.push(Problem::UndefinedConnectorType {
                            name: half.type_name.node.as_str().to_string(),
                            src: self.project.source(file),
                            at: half.type_name.span.into(),
                        });
                    }
                    let facts = &mut self.defs[d].inlines[&name];
                    match key {
                        "male" => facts.male = type_id,
                        _ => facts.female = type_id,
                    }
                }
            }
        }
    }

    /// Fill each typed connector's port `ConnectorRef.description` from its
    /// resolved connector type. Pass 1 registered the ports without one —
    /// the type wasn't resolved yet.
    pub(super) fn apply_connector_types(&mut self) {
        for d in 0..self.defs.len() {
            let typed: Vec<(&'a str, &'a str, Vec<PortName>)> = self.defs[d]
                .connectors
                .values()
                .filter_map(|facts| {
                    let type_id = facts.type_id?;
                    Some((
                        facts.ast.name.node.as_str(),
                        self.connector_types[type_id].ast.description.node.as_str(),
                        facts
                            .ast
                            .ports
                            .iter()
                            .map(|p| PortName::from(p.name.node.as_str()))
                            .collect(),
                    ))
                })
                .collect();
            for (connector_name, description, port_names) in typed {
                for name in port_names {
                    // A duplicate-named port kept the *first* declaration in
                    // the registry; the name guard skips it if that one
                    // belongs to a different connector.
                    if let Some(port) = self.defs[d].ports.get_mut(&name)
                        && let Some(cref) = &mut port.connector
                        && cref.name == connector_name
                    {
                        cref.description = Some(description);
                    }
                }
            }
        }
    }

    pub(super) fn resolve_endpoints(&mut self) {
        let mut problems = Vec::new();
        // An orphaned `extend`'s wires reach members its missing component
        // would have held, so they would only echo the `orphan_fragment`.
        for d in (0..self.defs.len()).filter(|&d| !self.is_orphan(d)) {
            let ast = self.defs[d].ast;
            for member in &ast.members {
                // A cable's shields name their drain pins like its
                // conductors name their ends, so they resolve alike, but a
                // drain lands on a pin, never on a splice.
                let (conductors, shields): (Vec<&ast::Endpoint>, Vec<&ast::Endpoint>) = match member
                {
                    Member::Wire(wire) => (wire.endpoints.iter().collect(), Vec::new()),
                    Member::Cable(cable) => (
                        cable.wires().flat_map(|w| &w.endpoints).collect(),
                        cable.shield_ends().collect(),
                    ),
                    _ => continue,
                };
                let ends = conductors
                    .into_iter()
                    .map(|ep| (ep, EndOwner::Conductor))
                    .chain(shields.into_iter().map(|ep| (ep, EndOwner::Shield)));
                for (ep, owner) in ends {
                    if let Some(problem) = self.check_endpoint(d, ep, owner) {
                        problems.push(problem);
                    }
                }
            }
        }
        self.problems.extend(problems);
    }

    fn check_endpoint(&self, d: DefId, ep: &ast::Endpoint, owner: EndOwner) -> Option<Problem> {
        let file = self.defs[d].file;
        let port = ep.port.node.as_str();
        // Flat namespace: an endpoint resolves against the merged instances,
        // ports and splices of `d`'s whole component, so one fragment's wire
        // may reach an instance, own port or splice declared in another.
        match &ep.instance {
            None => {
                let is_splice = self.lookup_splice(d, &SpliceName::from(port)).is_some();
                match owner {
                    EndOwner::Shield if is_splice => Some(Problem::ShieldOnSplice {
                        splice: port.to_string(),
                        src: self.project.source(file),
                        at: ep.port.span.into(),
                    }),
                    _ if is_splice || self.lookup_port(d, &PortName::from(port)).is_some() => None,
                    EndOwner::Conductor => Some(Problem::UnknownPort {
                        port: port.to_string(),
                        on: String::new(),
                        help: Some(format!(
                            "a bare name is one of this component's own ports or splices: declare `port {port} \"…\";` or `splice {port};`, or name a child's port as `<instance>.{port}`"
                        )),
                        src: self.project.source(file),
                        at: ep.port.span.into(),
                    }),
                    EndOwner::Shield => Some(Problem::UnknownPort {
                        port: port.to_string(),
                        on: String::new(),
                        help: None,
                        src: self.project.source(file),
                        at: ep.port.span.into(),
                    }),
                }
            }
            Some(inst) => self.check_child_port(d, inst, &ep.port, file),
        }
    }

    /// Check `inst.port`, written in `file`, against `d`'s merged component:
    /// a `pub` port of an instance, or any port of an inline connector.
    pub(super) fn check_child_port(
        &self,
        d: DefId,
        inst: &Spanned<ast::Ident>,
        port: &Spanned<ast::Ident>,
        file: FileId,
    ) -> Option<Problem> {
        let iname = inst.node.as_str();
        let at = port.span;
        let port = port.node.as_str();
        let Some(facts) = self.lookup_instance(d, &InstanceName::from(iname)) else {
            // Not an instance — an inline connector, perhaps. Its
            // ports are addressable regardless of `pub`.
            if let Some(inline) = self.lookup_inline(d, &InstanceName::from(iname)) {
                return if inline.ports.contains_key(&PortName::from(port)) {
                    None
                } else {
                    Some(Problem::UnknownPort {
                        port: port.to_string(),
                        on: format!(" on inline `{iname}`"),
                        help: None,
                        src: self.project.source(file),
                        at: at.into(),
                    })
                };
            }
            return Some(Problem::UnknownInstance {
                name: iname.to_string(),
                src: self.project.source(file),
                at: inst.span.into(),
            });
        };
        let tid = facts.type_id?; // undefined type already reported
        match self.defs[tid].ports.get(&PortName::from(port)) {
            None => Some(Problem::UnknownPort {
                port: port.to_string(),
                on: format!(" on `{}`", self.defs[tid].name),
                help: None,
                src: self.project.source(file),
                at: at.into(),
            }),
            Some(facts) if facts.visibility != ast::Visibility::Public => {
                Some(Problem::PrivatePort {
                    port: port.to_string(),
                    ty: self.defs[tid].name.to_string(),
                    src: self.project.source(file),
                    at: at.into(),
                })
            }
            Some(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::dsl::resolve::testkit::{LEAF, codes, has, inline_project, problems};

    #[test]
    fn undefined_type_is_reported() {
        let p = problems(&[("main.wb", "component m { g: ghost; }\n")]);
        assert!(has(&p, "wirebug::undefined_type"), "{:?}", codes(&p));
    }

    #[test]
    fn private_port_access_is_reported() {
        let p = problems(&[(
            "main.wb",
            "component leaf { port secret \"S\"; }\ncomponent m { l: leaf; wire red 1 [l.secret, l.secret]; }\n",
        )]);
        assert!(has(&p, "wirebug::private_port"), "{:?}", codes(&p));
    }

    #[test]
    fn unknown_port_on_instance_is_reported() {
        let p = problems(&[(
            "main.wb",
            "component leaf { pub port a \"A\"; }\ncomponent m { l: leaf; wire red 1 [l.nope, l.a]; }\n",
        )]);
        assert!(has(&p, "wirebug::unknown_port"), "{:?}", codes(&p));
    }

    #[test]
    fn unknown_instance_in_wire_is_reported() {
        let p = problems(&[(
            "main.wb",
            "component m { wire red 1 [ghost.a, ghost.b]; }\n",
        )]);
        assert!(has(&p, "wirebug::unknown_instance"), "{:?}", codes(&p));
    }

    #[test]
    fn inline_wire_endpoint_resolves() {
        let p = inline_project(
            "male: M2; female: F2; port a \"A\" pin 1;",
            "wire red 1 [l.a, ic.a];",
        );
        assert!(p.is_empty(), "{:?}", codes(&p));
    }

    #[test]
    fn unknown_inline_property_is_reported() {
        let p = inline_project("plug: M2; port a \"A\" pin 1;", "");
        assert!(
            has(&p, "wirebug::unknown_inline_property"),
            "{:?}",
            codes(&p)
        );
    }

    #[test]
    fn duplicate_inline_half_is_reported() {
        let p = inline_project("male: M2; male: F2; port a \"A\" pin 1;", "");
        assert!(has(&p, "wirebug::duplicate_inline_half"), "{:?}", codes(&p));
    }

    #[test]
    fn undefined_inline_half_type_is_reported() {
        let p = inline_project("male: Ghost2p; port a \"A\" pin 1;", "");
        assert!(
            has(&p, "wirebug::undefined_connector_type"),
            "{:?}",
            codes(&p)
        );
    }

    #[test]
    fn unknown_port_on_inline_is_reported() {
        let p = inline_project("port a \"A\" pin 1;", "wire red 1 [l.a, ic.nope];");
        assert!(has(&p, "wirebug::unknown_port"), "{:?}", codes(&p));
    }

    #[test]
    fn cable_endpoints_resolve_like_loose_wires() {
        // An unknown port inside a cable wire is caught just like a loose wire.
        let p = problems(&[(
            "main.wb",
            "component m { pub port a \"A\"; cable c { wire red 1 [a, ghost]; } }\n",
        )]);
        assert!(has(&p, "wirebug::unknown_port"), "{:?}", codes(&p));
    }

    #[test]
    fn shield_ends_resolve_like_wire_endpoints() {
        // A drain end on an unknown port, an unknown instance or a private
        // port, in a cable body or a twisted pair, is reported as a wire's.
        let p = problems(&[(
            "main.wb",
            "component leaf { pub port a \"A\"; port secret \"S\"; }\n\
             component m { pub port a \"A\"; l: leaf;\n\
             cable c { wire red 1 [a, l.a]; shield [ghost, nobody.a];\n\
             twisted { wire red 1 [a, l.a]; wire blue 1 [l.a, a]; shield [l.secret]; } } }\n",
        )]);
        assert_eq!(
            codes(&p),
            [
                "wirebug::unknown_port",
                "wirebug::unknown_instance",
                "wirebug::private_port"
            ]
        );
    }

    #[test]
    fn a_bare_endpoint_may_name_a_splice() {
        let p = problems(&[(
            "main.wb",
            "component leaf { pub port a \"A\"; }\n\
             component m { l: leaf; splice sp;\n\
             wire red 1 [l.a, sp];\n\
             cable c { wire red 1 [sp, l.a]; } }\n",
        )]);
        assert!(p.is_empty(), "{:?}", codes(&p));
    }

    #[test]
    fn a_splice_is_visible_to_every_fragment_of_its_component() {
        let p = problems(&[
            (
                "main.wb",
                "fragment \"loom.wb\";\nuse leaf from \"leaf.wb\";\n\
                 component m { l: leaf; splice sp; wire red 1 [l.a, sp]; }\n",
            ),
            ("loom.wb", "extend m { wire red 1 [sp, l.b]; }\n"),
            ("leaf.wb", LEAF),
        ]);
        assert!(p.is_empty(), "{:?}", codes(&p));
    }

    #[test]
    fn an_unknown_bare_endpoint_is_told_it_may_be_a_port_or_a_splice() {
        use miette::Diagnostic;
        let p = problems(&[(
            "main.wb",
            "component m { pub port a \"A\"; wire red 1 [a, sp_gnd]; }\n",
        )]);
        let [problem] = p.as_slice() else {
            panic!("one problem: {:?}", codes(&p));
        };
        assert_eq!(problem.to_string(), "unknown port `sp_gnd`");
        let help = problem.help().expect("help").to_string();
        assert!(help.contains("`splice sp_gnd;`"), "{help}");
    }

    #[test]
    fn a_shield_end_on_a_splice_errors() {
        let p = problems(&[(
            "main.wb",
            "component leaf { pub port a \"A\"; pub port b \"B\"; }\n\
             component m { l: leaf; r: leaf; splice sp;\n\
             wire red 1 [l.b, sp]; wire red 1 [sp, r.b];\n\
             cable c { wire red 1 [l.a, r.a]; shield [sp]; } }\n",
        )]);
        assert_eq!(codes(&p), ["wirebug::shield_on_splice"]);
        assert_eq!(
            p[0].to_string(),
            "a shield's drain cannot land on splice `sp`"
        );
    }

    #[test]
    fn connector_instance_resolves_local_connector_type() {
        let p = problems(&[(
            "main.wb",
            "connector_type ampseal \"AMPSEAL\" { part: \"TE\"; }\ncomponent m { connector x1: ampseal { pub port can_h \"CAN H\" pin 1; } }\n",
        )]);
        assert!(p.is_empty(), "unexpected problems: {:?}", codes(&p));
    }

    #[test]
    fn connector_instance_resolves_imported_connector_type() {
        let p = problems(&[
            (
                "main.wb",
                "use ampseal from \"connectors.wb\";\ncomponent m { connector x1: ampseal { pub port can_h \"CAN H\" pin 1; } }\n",
            ),
            (
                "connectors.wb",
                "connector_type ampseal \"AMPSEAL\" { part: \"TE\"; }\n",
            ),
        ]);
        assert!(p.is_empty(), "unexpected problems: {:?}", codes(&p));
    }

    #[test]
    fn unknown_connector_type_errors() {
        let p = problems(&[(
            "main.wb",
            "component m { connector x1: ghost { pub port can_h \"CAN H\" pin 1; } }\n",
        )]);
        assert!(
            has(&p, "wirebug::undefined_connector_type"),
            "{:?}",
            codes(&p)
        );
    }

    #[test]
    fn fragment_wire_reaches_an_instance_from_another_fragment() {
        // `traction` wires to `pack`, declared only in `main`'s fragment.
        let p = problems(&[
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
        ]);
        assert!(p.is_empty(), "{:?}", codes(&p));
    }

    #[test]
    fn wire_to_an_instance_in_no_fragment_is_unknown() {
        let p = problems(&[
            (
                "main.wb",
                "use vehicle from \"traction.wb\";\nuse leaf from \"leaf.wb\";\n\
                 component vehicle { pack: leaf \"Pack\"; }\n",
            ),
            (
                "traction.wb",
                "use leaf from \"leaf.wb\";\n\
                 extend vehicle { inv: leaf \"Inv\"; wire red 1 [ghost.a, inv.a]; }\n",
            ),
            ("leaf.wb", LEAF),
        ]);
        assert!(has(&p, "wirebug::unknown_instance"), "{:?}", codes(&p));
    }

    #[test]
    fn inline_is_wireable_from_another_fragment() {
        let p = problems(&[
            (
                "main.wb",
                "use m from \"loom.wb\";\nuse leaf from \"leaf.wb\";\ncomponent m { l: leaf; }\n",
            ),
            (
                "loom.wb",
                "extend m { inline ic { port a \"A\" pin 1; } wire red 1 [l.a, ic.a]; }\n",
            ),
            ("leaf.wb", "component leaf { pub port a \"A\"; }\n"),
        ]);
        assert!(p.is_empty(), "{:?}", codes(&p));
    }
}
