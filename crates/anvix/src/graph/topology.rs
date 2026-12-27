use super::*;
use petgraph::{
    Direction, Incoming, Outgoing,
    algo::{astar, toposort},
    visit::{Dfs, Reversed, Visitable},
};

impl Graph {
    pub fn id(&self, name: &str) -> NodeIndex {
        NodeIndex::new(self.nodes.get_index_of(name).expect("loaded target"))
    }

    pub fn label(&self, id: NodeIndex) -> &str {
        self.nodes.get_index(id.index()).unwrap().0
    }

    pub fn actual(&self, name: &str) -> &str {
        self.label(self.actuals[self.id(name).index()])
    }

    // IndexMap owns each label and rule. Its dense positions are the node IDs.
    // Rebuild after pruning, which can change those positions.
    pub(super) fn index_dependencies(&mut self) -> Result<()> {
        let count = self.nodes.len();
        let mut edges = DiGraph::with_capacity(
            count,
            self.nodes
                .values()
                .map(|r| r.deps.len() + r.after.len())
                .sum(),
        );
        for _ in 0..count {
            edges.add_node(());
        }
        // petgraph prepends edges. Reverse both loops so outgoing neighbors
        // follow declaration order and incoming neighbors follow label order.
        for (i, rule) in self.nodes.values().enumerate().rev() {
            for dep in rule.deps.iter().chain(&rule.after).rev() {
                edges.add_edge(NodeIndex::new(i), self.id(dep), ());
            }
        }
        self.edges = edges;
        let order = toposort(&self.edges, None).map_err(|cycle| {
            let start = cycle.node_id();
            let predecessors: BTreeSet<_> =
                self.edges.neighbors_directed(start, Incoming).collect();
            let (_, mut path) = astar(
                &self.edges,
                start,
                |n| predecessors.contains(&n),
                |_| 1usize,
                |_| 0,
            )
            .expect("cycle has a return path");
            path.push(start);
            anyhow::anyhow!(
                "dependency cycle: {}",
                path.into_iter()
                    .map(|id| self.label(id))
                    .collect::<Vec<_>>()
                    .join(" -> ")
            )
        })?;
        // Edges point to prerequisites. Resolve aliases once, dependencies first.
        self.actuals = self.edges.node_indices().collect();
        for node in order.into_iter().rev() {
            let name = self.label(node);
            let rule = &self.nodes[node.index()];
            // Outgoing neighbors are deps followed by after in declaration order.
            // Check overlaps once, even for targets with thousands of prerequisites.
            if !rule.after.is_empty() && !rule.deps.is_empty() {
                let after: HashSet<_> = rule.after.iter().collect();
                if let Some(dep) = rule.deps.iter().find(|dep| after.contains(dep)) {
                    bail!(
                        "{name}: {dep} cannot be both an artifact and an order-only prerequisite"
                    );
                }
            }
            for (position, dependency) in self.edges.neighbors(node).enumerate() {
                let dep = self.label(dependency);
                self.nodes[dependency.index()].check_visible(dep, name)?;
                let actual = &self.nodes[self.actuals[dependency.index()].index()].kind;
                ensure!(
                    !matches!(actual, Kind::ConfigSetting { .. }),
                    "{dep} is a configuration condition, not an artifact"
                );
                if position >= rule.deps.len() {
                    ensure!(
                        matches!(actual, Kind::ToolBuild { out: None, .. }),
                        "{name}: after requires a toolBuild without out, got {dep}"
                    );
                    continue;
                }
                // Each destination in a package maps to one file. Expanding a
                // group here would silently shift the remaining destinations.
                if rule.kind.is_builtin_package()
                    || rule.kind.is_deployment()
                    || rule.kind.is_bundle()
                    || rule.kind.is_app()
                {
                    ensure!(
                        !matches!(actual, Kind::Filegroup | Kind::JsTask(_)),
                        "{name}: {dep} must produce a single file or a staged tree marker"
                    );
                }
                if matches!(rule.kind, Kind::Alias) {
                    continue;
                }
                ensure!(
                    !actual.service(),
                    "persistent task {dep} cannot be a dependency"
                );
                ensure!(
                    !matches!(
                        actual,
                        Kind::CommandTest { .. }
                            | Kind::RuleTest { .. }
                            | Kind::CargoTest(_)
                            | Kind::UvTest(_)
                            | Kind::UvRun(_)
                            | Kind::UvSync(_)
                            | Kind::CommandRun { .. }
                            | Kind::ToolBuild { out: None, .. }
                    ),
                    "command {dep} does not produce a dependency artifact (use after for a toolBuild without out)"
                );
            }

            if matches!(rule.kind, Kind::Alias) {
                let dep = self.edges.neighbors(node).next().expect("validated alias");
                self.actuals[node.index()] = self.actuals[dep.index()];
            }
        }
        Ok(())
    }

    pub(crate) fn reachable(
        &self,
        seeds: impl Iterator<Item = NodeIndex>,
        direction: Direction,
    ) -> <DiGraph<(), ()> as Visitable>::Map {
        let mut dfs = Dfs::empty(&self.edges);
        dfs.stack.extend(seeds);
        match direction {
            Incoming => while dfs.next(Reversed(&self.edges)).is_some() {},
            Outgoing => while dfs.next(&self.edges).is_some() {},
        }
        dfs.discovered
    }

    pub fn retain_affected(&mut self, selected: &BTreeSet<&str>) -> Result<()> {
        let seeds = self.edges.node_indices().filter(|&id| {
            let name = self.label(id);
            selected.contains(name.strip_suffix("[host]").unwrap_or(name))
        });
        let affected = self.reachable(seeds, Incoming);
        self.roots
            .retain(|name| affected[self.nodes.get_index_of(name).unwrap()]);
        // Unchanged dependencies of a changed root still have to build.
        let needed = self.reachable(self.roots.iter().map(|name| self.id(name)), Outgoing);
        if needed.count_ones(..) != self.nodes.len() {
            let mut keep = self.edges.node_indices();
            self.nodes
                .retain(|_, _| needed[keep.next().unwrap().index()]);
            self.index_dependencies()?;
        }
        Ok(())
    }
}
