//! A subset of Bazel query over the selected Anvix target graph. Parse first
//! so the loader can expand all target patterns in one analysis.
use super::*;
use graph::Graph;
use petgraph::{
    Incoming, Outgoing,
    graph::NodeIndex,
    visit::{VisitMap, Visitable},
};
use std::collections::{BTreeSet, VecDeque};

pub enum Expr {
    Pattern(String),
    Deps(Box<Expr>, usize),
    Rdeps(Box<Expr>, Box<Expr>, usize),
    Path(Box<Expr>, Box<Expr>, bool),
    Set(Box<Expr>, Op, Box<Expr>),
}

pub enum Op {
    Union,
    Intersect,
    Except,
}

pub fn is_expression(input: &str) -> bool {
    input.contains(['(', ')']) || input.contains(char::is_whitespace)
}

pub fn parse(input: &str, targets: &mut Vec<String>) -> Result<Expr> {
    let mut p = Parser {
        rest: input.trim(),
        targets,
    };
    let result = p.expr(0)?;
    ensure!(p.rest.is_empty(), "unexpected query input: {}", p.rest);
    Ok(result)
}

struct Parser<'a> {
    rest: &'a str,
    targets: &'a mut Vec<String>,
}

impl<'a> Parser<'a> {
    fn eat(&mut self, c: char) -> bool {
        if let Some(rest) = self.rest.strip_prefix(c) {
            self.rest = rest.trim_start();
            return true;
        }
        false
    }

    fn expect(&mut self, c: char) -> Result<()> {
        ensure!(self.eat(c), "expected '{c}' before '{}'", self.rest);
        Ok(())
    }

    fn word(&mut self) -> Result<&'a str> {
        let end = self
            .rest
            .find(|c: char| c.is_whitespace() || "(),".contains(c))
            .unwrap_or(self.rest.len());
        ensure!(end > 0, "expected query operand before '{}'", self.rest);
        let (word, rest) = self.rest.split_at(end);
        self.rest = rest.trim_start();
        Ok(word)
    }

    fn depth(&mut self) -> Result<usize> {
        if self.eat(',') {
            self.word()?
                .parse()
                .context("expected a non-negative query depth")
        } else {
            Ok(usize::MAX)
        }
    }

    // As in Bazel, set operators have equal precedence and associate left.
    fn expr(&mut self, level: usize) -> Result<Expr> {
        let mut left = self.term(level)?;
        let mut depth = level;
        while !self.rest.is_empty() && !self.rest.starts_with([',', ')']) {
            let op = match self.word()? {
                "union" | "+" => Op::Union,
                "intersect" | "^" => Op::Intersect,
                "except" | "-" => Op::Except,
                other => bail!("unknown query operator: {other}"),
            };
            depth += 1;
            left = Expr::Set(Box::new(left), op, Box::new(self.term(depth)?));
        }
        Ok(left)
    }

    fn term(&mut self, level: usize) -> Result<Expr> {
        ensure!(level < 64, "query expression too deeply nested");
        if self.eat('(') {
            let inner = self.expr(level + 1)?;
            self.expect(')')?;
            return Ok(inner);
        }
        let word = self.word()?;
        if !self.eat('(') {
            let pattern = if graph::valid(word) {
                format!(":{word}")
            } else {
                word.to_owned()
            };
            ensure!(
                pattern.starts_with("//") || pattern.starts_with(':'),
                "invalid query target: {word}"
            );
            if !self.targets.contains(&pattern) {
                self.targets.push(pattern.clone());
            }
            return Ok(Expr::Pattern(pattern));
        }
        let first = Box::new(self.expr(level + 1)?);
        let value = match word {
            "deps" => Expr::Deps(first, self.depth()?),
            "rdeps" | "somepath" | "allpaths" => {
                self.expect(',')?;
                let second = Box::new(self.expr(level + 1)?);
                match word {
                    "rdeps" => Expr::Rdeps(first, second, self.depth()?),
                    _ => Expr::Path(first, second, word == "allpaths"),
                }
            }
            _ => bail!("unknown query function: {word}"),
        };
        self.expect(')')?;
        Ok(value)
    }
}

type Labels<'a> = Vec<&'a str>;

impl Expr {
    pub fn evaluate<'a>(&self, graph: &'a Graph) -> Labels<'a> {
        let eval = |e: &Expr| e.evaluate(graph);
        match self {
            Self::Pattern(pattern) => graph
                .query_roots
                .get(pattern)
                .into_iter()
                .flatten()
                .filter(|name| graph.nodes.contains_key(*name))
                .map(String::as_str)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect(),
            Self::Deps(e, limit) => walk(graph, eval(e), None, *limit, None),
            Self::Rdeps(scope, seeds, limit) => {
                let universe = walk(graph, eval(scope), None, usize::MAX, None);
                walk(graph, eval(seeds), Some(universe), *limit, None)
            }
            Self::Path(from, to, all) => {
                let goals = eval(to);
                if *all {
                    let universe = walk(graph, eval(from), None, usize::MAX, None);
                    walk(graph, goals, Some(universe), usize::MAX, None)
                } else {
                    walk(
                        graph,
                        eval(from),
                        None,
                        usize::MAX,
                        Some(goals.into_iter().collect()),
                    )
                }
            }
            Self::Set(a, op, b) => {
                let mut left: BTreeSet<_> = eval(a).into_iter().collect();
                let right: BTreeSet<_> = eval(b).into_iter().collect();
                match op {
                    Op::Union => left.extend(right),
                    Op::Intersect => left.retain(|name| right.contains(name)),
                    Op::Except => left.retain(|name| !right.contains(name)),
                }
                left.into_iter().collect()
            }
        }
    }
}

// Reverse traversal is restricted to the dependency closure of the universe.
// For somepath, retain only the first predecessor so a diamond costs O(V)
// queue space even when there are exponentially many paths.
fn walk<'a>(
    graph: &'a Graph,
    seeds: Labels<'a>,
    reverse_within: Option<Labels<'a>>,
    limit: usize,
    goals: Option<BTreeSet<&'a str>>,
) -> Labels<'a> {
    let mut visited = graph.edges.visit_map();
    let direction = if let Some(universe) = reverse_within {
        // Mark everything outside the universe as already visited.
        visited.insert_range(..);
        for name in universe {
            visited.set(graph.id(name).index(), false);
        }
        Incoming
    } else {
        Outgoing
    };
    let mut queue = VecDeque::new();
    let mut parent = goals
        .as_ref()
        .map(|_| vec![NodeIndex::end(); graph.nodes.len()]);
    for seed in seeds {
        let id = graph.id(seed);
        if visited.visit(id) {
            queue.push_back((id, 0));
        }
    }
    let mut result = vec![];
    while let Some((node, depth)) = queue.pop_front() {
        if let (Some(goals), Some(parent)) = (&goals, &parent) {
            if goals.contains(graph.label(node)) {
                let mut current = node;
                while current != NodeIndex::end() {
                    result.push(graph.label(current));
                    current = parent[current.index()];
                }
                result.reverse();
                return result;
            }
        } else {
            result.push(graph.label(node));
        }
        if depth < limit {
            for next in graph.edges.neighbors_directed(node, direction) {
                if visited.visit(next) {
                    if let Some(parent) = &mut parent {
                        parent[next.index()] = node;
                    }
                    queue.push_back((next, depth + 1));
                }
            }
        }
    }
    result
}
