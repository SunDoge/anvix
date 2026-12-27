use super::*;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Allocative)]
#[serde(untagged)]
pub enum Setting {
    Text(String),
    Flag(bool),
}

impl Kind {
    pub fn cc_mut(&mut self) -> Option<&mut Cc> {
        match self {
            Self::CcBinary(c) | Self::CcTest(c) | Self::CcLibrary(c) | Self::CcShared(c) => Some(c),
            _ => None,
        }
    }
}

impl Rule {
    // Source edges follow positional artifact dependencies. Adding a group
    // must never renumber {dep:N} or the executable of a custom action.
    pub(crate) fn prepare_edges(&mut self, name: &str) -> Result<()> {
        let pkg = package(name);
        if let Some(scopes) = &self.visibility {
            ensure!(!scopes.is_empty(), "{name}: empty visibility");
            for scope in scopes {
                if matches!(
                    scope.as_str(),
                    "//visibility:public" | "//visibility:private"
                ) {
                    ensure!(
                        scopes.len() == 1,
                        "{name}: public/private visibility must stand alone"
                    );
                } else {
                    label("", scope)?;
                    ensure!(
                        scope.starts_with("//")
                            && (scope.ends_with(":__pkg__") || scope.ends_with(":__subpackages__")),
                        "{name}: invalid visibility {scope}"
                    );
                }
            }
        }
        for dep in self.deps.iter_mut().chain(&mut self.after) {
            *dep = label(pkg, dep)?;
        }
        if let Some(native) = &mut self.native {
            native.prepare(pkg, &mut self.deps)?;
        }
        if matches!(self.kind, Kind::Alias) {
            ensure!(
                self.deps.len() == 1 && self.srcs.is_empty(),
                "{name}: alias requires one actual target"
            );
        }
        let headers = self.kind.cc_mut().into_iter().flat_map(|cc| &mut cc.hdrs);
        for file in self.srcs.iter_mut().chain(headers) {
            if file.starts_with(':') || file.starts_with("//") {
                *file = label(pkg, file)?;
                self.deps.push(file.clone());
            } else {
                safe(file)?;
            }
        }
        Ok(())
    }

    pub fn artifact_deps(&self) -> &[String] {
        let sources = self
            .srcs
            .iter()
            .chain(self.kind.cc().into_iter().flat_map(|c| &c.hdrs));
        let refs = sources.filter(|s| s.starts_with("//")).count();
        &self.deps[..self.deps.len() - refs]
    }

    pub(crate) fn check_visible(&self, label: &str, caller: &str) -> Result<()> {
        let Some(scopes) = &self.visibility else {
            return Ok(());
        };
        let from = package(caller);
        ensure!(
            from == package(label)
                || scopes.iter().any(|scope| match scope.as_str() {
                    "//visibility:public" => true,
                    "//visibility:private" => false,
                    _ if scope.ends_with(":__pkg__") => package(scope) == from,
                    _ => Path::new(from).starts_with(package(scope)),
                }),
            "visibility: {label} is not visible to {caller}"
        );
        Ok(())
    }
}

impl Graph {
    // Keep the logical graph intact for query, plan and affected. Actions
    // consume concrete files, with generated files bound after DICE builds them.
    pub fn action_rule(&self, name: &str) -> Arc<Rule> {
        let mut shared = self.nodes[name].clone();
        let rule = &*shared;
        let explicit = rule.artifact_deps().len();
        let has_sources = explicit != rule.deps.len();
        if !has_sources
            && !matches!(rule.kind, Kind::Filegroup)
            && !rule
                .deps
                .iter()
                .chain(&rule.after)
                .any(|dep| matches!(self.nodes[dep].kind, Kind::Alias))
        {
            return shared;
        }
        let rule = Arc::make_mut(&mut shared);
        rule.deps.truncate(explicit);
        for dep in rule.deps.iter_mut().chain(&mut rule.after) {
            if matches!(self.nodes[dep.as_str()].kind, Kind::Alias) {
                *dep = self.actual(dep).to_owned();
            }
        }
        if !has_sources {
            if matches!(rule.kind, Kind::Filegroup) {
                let mut seen = BTreeSet::new();
                rule.srcs.retain(|file| seen.insert(file.clone()));
            }
            return shared;
        }
        // Package destinations are positional. One source can be installed twice.
        let positional =
            rule.kind.is_builtin_package() || rule.kind.is_deployment() || rule.kind.is_bundle();
        let cc = rule.kind.cc().is_some();
        let mut generated: HashSet<_> = rule.deps.iter().map(|dep| self.id(dep)).collect();
        let mut expand = |inputs: &mut Vec<String>| {
            let mut files = vec![];
            self.collect_inputs(name, inputs, name, &mut BTreeSet::new(), &mut files);
            let mut seen = BTreeSet::new();
            files.retain(|file| {
                if !positional && !seen.insert(file.clone()) {
                    return false;
                }
                if file.starts_with("//") {
                    if generated.insert(self.id(file)) {
                        rule.deps.push(file.clone());
                    }
                    // The C/C++ driver consumes generated translation units and headers via deps.
                    return !cc;
                }
                true
            });
            *inputs = files;
        };
        expand(&mut rule.srcs);
        if let Some(cc) = rule.kind.cc_mut() {
            expand(&mut cc.hdrs)
        }
        shared
    }

    fn collect_inputs<'a>(
        &'a self,
        owner: &'a str,
        inputs: &[String],
        consumer: &str,
        groups: &mut BTreeSet<&'a str>,
        files: &mut Vec<String>,
    ) {
        for file in inputs {
            if file.starts_with("//") {
                let (label, _) = self.nodes.get_key_value(file).unwrap();
                let actual = self.actual(label);
                let target = &self.nodes[actual];
                if matches!(target.kind, Kind::Filegroup) {
                    if groups.insert(actual) {
                        self.collect_inputs(actual, &target.srcs, consumer, groups, files);
                    }
                } else {
                    files.push(actual.to_owned());
                }
            } else if package(owner) == package(consumer) {
                files.push(file.clone());
            } else {
                // Only resolved external paths can start with '..'. User paths
                // have already passed project-relative validation.
                let mut path = PathBuf::from(package(owner));
                for part in Path::new(file).components() {
                    if part == std::path::Component::ParentDir {
                        path.pop();
                    } else {
                        path.push(part);
                    }
                }
                let prefix = "../".repeat(Path::new(package(consumer)).components().count());
                files.push(format!(
                    "{prefix}{}",
                    path.to_string_lossy()
                        .replace(std::path::MAIN_SEPARATOR, "/")
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concrete_actions_share_rules_and_alias_expansion_is_private() {
        let mut graph = Graph::default();
        for input in [
            r#"{"name":"file","kind":"genrule","tool":"touch","args":["{out}"],"out":"file"}"#,
            r#"{"name":"link","kind":"alias","deps":["//:file"]}"#,
            r#"{"name":"use","kind":"genrule","tool":"cp","args":["{dep:0}","{out}"],"out":"copy","deps":["//:link"]}"#,
        ] {
            let rule: Rule = serde_json::from_str(input).unwrap();
            graph
                .nodes
                .insert(format!("//:{}", rule.name), Arc::new(rule));
        }
        graph.index_dependencies().unwrap();
        assert!(Arc::ptr_eq(
            &graph.nodes["//:file"],
            &graph.action_rule("//:file")
        ));
        assert_eq!(graph.action_rule("//:use").deps, ["//:file"]);
        assert_eq!(graph.nodes["//:use"].deps, ["//:link"]);
    }
}
