//! Types that can lead back to themselves (docs/reference.md §7.5).
//!
//! An object of such a type can be reached from itself, or stands in a chain
//! of any length, so counting references alone cannot free it well: it may
//! only be built in an arena. This module has the graph of types, finds the
//! groups and words the error and the `-loops` report. What the links are is
//! decided where the graph is built, in src/middle/lower/loops.rs.

use std::collections::{BTreeMap, HashSet};

use crate::front::diag::Span;

/// A place in the source: module and position.
pub type Place = (String, Span);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A struct or an enum, an instantiation of a generic one included.
    User,
    /// A lambda: its links are the variables it captured.
    Lambda,
    Interface,
    /// What only stands between two of the others: `List`, `Map`, `Option`,
    /// `Chan`, a distinct type.
    Through,
}

#[derive(Debug, Clone)]
pub struct Node {
    /// As the entry file would spell it: `Node`, `lib.Pair<int>`.
    pub name: String,
    pub kind: Kind,
}

#[derive(Debug, Clone)]
pub struct Link {
    pub from: usize,
    pub to: usize,
    /// The field, the variant or the captured variable; empty from an
    /// `Interface` or a `Through`.
    pub label: String,
    /// The declaration of the field or variant; for an interface, the first
    /// place where `to` is converted to it.
    pub at: Option<Place>,
}

#[derive(Debug, Default)]
pub struct Graph {
    pub nodes: Vec<Node>,
    pub links: Vec<Link>,
    /// Every place that builds a `User` or `Lambda` object on the heap.
    pub built: Vec<(usize, Place)>,
}

/// Types that lead back to each other, at least one of them built on the heap.
#[derive(Default)]
pub struct Group {
    /// The user types and lambdas in it, in order of declaration.
    pub members: Vec<usize>,
    /// The shortest loop through a type that is built, starting there.
    pub path: Vec<usize>,
    /// Positions in `Graph::built`, one per type and place.
    pub built: Vec<usize>,
}

/// Turns a place into what a reader is shown (`ui/form.m31:12`).
pub type Show<'a> = &'a dyn Fn(&Place) -> String;

impl Graph {
    fn out(&self) -> Vec<Vec<usize>> {
        let mut out = vec![Vec::new(); self.nodes.len()];
        for (i, l) in self.links.iter().enumerate() {
            out[l.from].push(i);
        }
        out
    }

    /// The strongly connected component of every node (Tarjan, iterative so
    /// that a long chain of types cannot overflow the compiler's stack).
    fn components(&self, out: &[Vec<usize>]) -> Vec<usize> {
        const NONE: usize = usize::MAX;
        let n = self.nodes.len();
        let (mut index, mut low) = (vec![NONE; n], vec![0; n]);
        let mut comp = vec![NONE; n];
        let (mut stack, mut next, mut comps) = (Vec::new(), 0, 0);
        for root in 0..n {
            if index[root] != NONE {
                continue;
            }
            let mut call = vec![(root, 0)];
            while let Some(top) = call.last_mut() {
                let v = top.0;
                if top.1 == 0 {
                    (index[v], low[v]) = (next, next);
                    next += 1;
                    stack.push(v);
                }
                if let Some(&l) = out[v].get(top.1) {
                    top.1 += 1;
                    let w = self.links[l].to;
                    if index[w] == NONE {
                        call.push((w, 0));
                    } else if comp[w] == NONE {
                        low[v] = low[v].min(index[w]);
                    }
                    continue;
                }
                call.pop();
                if let Some(&(u, _)) = call.last() {
                    low[u] = low[u].min(low[v]);
                }
                if low[v] == index[v] {
                    while let Some(w) = stack.pop() {
                        comp[w] = comps;
                        if w == v {
                            break;
                        }
                    }
                    comps += 1;
                }
            }
        }
        comp
    }

    /// The number of the loop each type is in, from 1, and 0 for a type that
    /// is in none.
    pub fn group_of(&self) -> Vec<u32> {
        let comp = self.components(&self.out());
        let mut looped = vec![false; self.nodes.len()];
        for l in self.links.iter().filter(|l| comp[l.from] == comp[l.to]) {
            looped[comp[l.from]] = true;
        }
        comp.iter()
            .map(|&c| if looped[c] { c as u32 + 1 } else { 0 })
            .collect()
    }

    /// The shortest way from `start` back to `start`, as links.
    fn shortest(&self, out: &[Vec<usize>], comp: &[usize], start: usize) -> Option<Vec<usize>> {
        let mut came: Vec<Option<usize>> = vec![None; self.nodes.len()];
        let mut queue = std::collections::VecDeque::from([start]);
        while let Some(u) = queue.pop_front() {
            for &l in &out[u] {
                let v = self.links[l].to;
                if comp[v] != comp[start] || came[v].is_some() {
                    continue;
                }
                came[v] = Some(l);
                if v == start {
                    let mut path = vec![l];
                    while self.links[path[path.len() - 1]].from != start {
                        let from = self.links[path[path.len() - 1]].from;
                        path.push(came[from].expect("reached before"));
                    }
                    path.reverse();
                    return Some(path);
                }
                queue.push_back(v);
            }
        }
        None
    }

    /// Every group with a member that is built on the heap.
    pub fn groups(&self) -> Vec<Group> {
        let out = self.out();
        let comp = self.components(&out);
        // A component is a loop when a link stays inside it.
        let looped: HashSet<usize> = self
            .links
            .iter()
            .filter(|l| comp[l.from] == comp[l.to])
            .map(|l| comp[l.from])
            .collect();
        let mut by_comp: BTreeMap<usize, Group> = BTreeMap::new();
        for (i, (n, _)) in self.built.iter().enumerate() {
            if looped.contains(&comp[*n]) {
                by_comp.entry(comp[*n]).or_default().built.push(i);
            }
        }
        for (i, n) in self.nodes.iter().enumerate() {
            if let (Kind::User | Kind::Lambda, Some(g)) = (n.kind, by_comp.get_mut(&comp[i])) {
                g.members.push(i);
            }
        }
        for g in by_comp.values_mut() {
            // One entry per type and line.
            let mut seen = HashSet::new();
            g.built.retain(|&b| {
                let (n, (module, span)) = &self.built[b];
                seen.insert((*n, module, span.line))
            });
            // The shortest loop from a named type; from a lambda only when
            // no named type of the group is built.
            let mut starts: Vec<usize> = g.built.iter().map(|&b| self.built[b].0).collect();
            starts.sort_unstable();
            starts.dedup();
            g.path = starts
                .iter()
                .filter_map(|&s| Some((s, self.shortest(&out, &comp, s)?)))
                .min_by_key(|(s, p)| (self.nodes[*s].kind == Kind::Lambda, p.len()))
                .expect("every member is on a loop")
                .1;
        }
        let mut groups: Vec<Group> = by_comp.into_values().collect();
        groups.sort_by_key(|g| g.members[0]);
        groups
    }

    /// A path as steps from one user type or lambda to the next: the left
    /// side, the right side, and the place to look at.
    fn steps(&self, path: &[usize]) -> Vec<[String; 3]> {
        self.steps_with(path, &|_| String::new())
    }

    fn steps_with(&self, path: &[usize], show: Show) -> Vec<[String; 3]> {
        let mut steps: Vec<[String; 3]> = Vec::new();
        for &l in path {
            let l = &self.links[l];
            let from = &self.nodes[l.from];
            let to = self.nodes[l.to].name.as_str();
            let at = l.at.as_ref().map(show).unwrap_or_default();
            match (from.kind, steps.last_mut()) {
                (Kind::Interface, Some(s)) => {
                    s[1].push_str(&format!(" = {to}"));
                    s[2] = at;
                }
                // `Map<str, Option<T>>` says the `Option<T>` already.
                (Kind::Through, Some(_)) if self.nodes[l.to].kind == Kind::Through => {}
                (Kind::Through, Some(s)) => s[1].push_str(&format!(" -> {to}")),
                (Kind::Lambda, _) => {
                    steps.push([format!("lambda captures {}", l.label), to.to_string(), at])
                }
                _ => steps.push([format!("{}.{}", from.name, l.label), to.to_string(), at]),
            }
        }
        steps
    }

    fn write_path(&self, path: &[usize], indent: &str, show: Show) -> String {
        let steps = self.steps_with(path, show);
        let wide = |i: usize| {
            steps
                .iter()
                .map(|s| s[i].chars().count())
                .max()
                .unwrap_or(0)
        };
        let (a, b) = (wide(0), wide(1));
        steps
            .iter()
            .map(|[l, r, at]| format!("\n{indent}{l:a$} -> {r:b$}  ({at})"))
            .collect()
    }

    /// The error for one group: where, and the whole text.
    pub fn error(&self, g: &Group, show: Show) -> (Place, String) {
        let start = self.links[g.path[0]].from;
        let at = g
            .built
            .iter()
            .map(|&b| &self.built[b])
            .find(|(n, _)| *n == start)
            .expect("the path starts at a type that is built");
        let name = match self.nodes[start].kind {
            Kind::Lambda => "this lambda",
            _ => self.nodes[start].name.as_str(),
        };
        let mut text = format!(
            "{name} can lead back to itself, so it cannot be built on the heap{}\n  \
             fix: pass it as a parameter if it is only needed during a call\n  \
             fix: build it in an arena if all of it is built, used and thrown away together",
            self.write_path(&g.path, "  ", show)
        );
        if let Some(i) = self.wrapped(&g.path) {
            text.push_str(&format!(
                "\n  fix: use a type parameter in place of the interface {}",
                self.nodes[i].name
            ));
        }
        (at.1.clone(), text)
    }

    /// The interface to replace by a type parameter, when that ends the loop:
    /// every step of the path goes through an interface to a named type, as
    /// for a stream that wraps any stream and is one. With a step that names
    /// the next type itself the loop would only move into the type argument.
    fn wrapped(&self, path: &[usize]) -> Option<usize> {
        let through: Vec<usize> = path
            .iter()
            .map(|&l| &self.links[l])
            .filter(|l| {
                self.nodes[l.from].kind == Kind::Interface && self.nodes[l.to].kind == Kind::User
            })
            .map(|l| l.from)
            .collect();
        (through.len() == self.steps(path).len()).then(|| through[0])
    }

    /// The `-loops` report; with `links`, also every link inside each group.
    pub fn report(&self, show: Show, links: bool) -> String {
        let groups = self.groups();
        let out = self.out();
        let comp = self.components(&out);
        let mut text = String::new();
        let (mut types, mut lambdas, mut places) = (0, 0, 0);
        for g in &groups {
            let (named, lams): (Vec<usize>, Vec<usize>) = g
                .members
                .iter()
                .partition(|&&m| self.nodes[m].kind == Kind::User);
            types += named.len();
            lambdas += lams.len();
            places += g.built.len();
            let names: Vec<&str> = named.iter().map(|&m| self.nodes[m].name.as_str()).collect();
            text.push_str(&format!(
                "{} ({})\n",
                names.join(", "),
                counts(named.len(), lams.len())
            ));
            // A shortest loop through each named type, unless one already
            // shown passes through it.
            let mut shown: Vec<usize> = Vec::new();
            for path in std::iter::once(g.path.clone())
                .chain(named.iter().filter_map(|&m| self.shortest(&out, &comp, m)))
            {
                if shown.contains(&self.links[path[0]].from) {
                    continue;
                }
                shown.extend(path.iter().map(|&l| self.links[l].from));
                text.push_str("  loop:");
                text.push_str(&self.write_path(&path, "    ", show));
                text.push('\n');
            }
            if links {
                text.push_str("  links:\n");
                for l in &self.links {
                    if comp[l.from] == comp[g.members[0]] && comp[l.to] == comp[l.from] {
                        let dot = if l.label.is_empty() { "" } else { "." };
                        let (from, to) = (&self.nodes[l.from].name, &self.nodes[l.to].name);
                        let arrow = match self.nodes[l.from].kind {
                            Kind::Interface => "=",
                            _ => "->",
                        };
                        let at = l.at.as_ref().map(|p| format!("  ({})", show(p)));
                        text.push_str(&format!(
                            "    {from}{dot}{} {arrow} {to}{}\n",
                            l.label,
                            at.unwrap_or_default()
                        ));
                    }
                }
            }
            text.push_str("  built on the heap:\n");
            for &m in &g.members {
                let at: Vec<String> = g
                    .built
                    .iter()
                    .map(|&b| &self.built[b])
                    .filter(|(n, _)| *n == m)
                    .map(|(_, p)| show(p))
                    .collect();
                if !at.is_empty() {
                    text.push_str(&format!("    {}  {}\n", self.nodes[m].name, at.join(", ")));
                }
            }
            text.push('\n');
        }
        text.push_str(&format!(
            "{} loop group{}: {}, built in {places} place{}\n",
            groups.len(),
            if groups.len() == 1 { "" } else { "s" },
            counts(types, lambdas),
            if places == 1 { "" } else { "s" },
        ));
        text
    }
}

fn counts(types: usize, lambdas: usize) -> String {
    let n = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
    match lambdas {
        0 => n(types, "type"),
        _ => format!("{}, {}", n(types, "type"), n(lambdas, "lambda")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graph(n: usize, links: &[(usize, usize)]) -> Graph {
        Graph {
            nodes: (0..n)
                .map(|i| Node {
                    name: format!("T{i}"),
                    kind: Kind::User,
                })
                .collect(),
            links: links
                .iter()
                .map(|&(from, to)| Link {
                    from,
                    to,
                    label: format!("f{to}"),
                    at: None,
                })
                .collect(),
            built: (0..n)
                .map(|i| (i, (String::new(), Span::new(i as u32, 1))))
                .collect(),
        }
    }

    #[test]
    fn groups_and_the_shortest_path() {
        // 0 -> 1 -> 2 -> 0, 0 -> 3 -> 0; 4 -> 4; 5 -> 0
        let g = graph(6, &[(0, 1), (1, 2), (2, 0), (0, 3), (3, 0), (4, 4), (5, 0)]);
        let found = g.groups();
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].members, [0, 1, 2, 3]);
        assert_eq!(found[0].path, [3, 4]);
        assert_eq!(found[1].members, [4]);
        assert_eq!(found[1].path, [5]);
    }

    #[test]
    fn a_group_nobody_builds_is_not_reported() {
        let mut g = graph(3, &[(0, 1), (1, 0), (2, 2)]);
        g.built.retain(|(n, _)| *n == 1);
        let found = g.groups();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].path, [1, 0], "the path starts at the built type");
    }

    #[test]
    fn a_long_chain_does_not_overflow() {
        let n = 200_000;
        let links: Vec<(usize, usize)> = (0..n - 1).map(|i| (i, i + 1)).collect();
        assert!(graph(n, &links).groups().is_empty());
    }
}
