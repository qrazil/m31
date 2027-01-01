//! What the lowering knows that the loop check needs (src/middle/type_loops.rs):
//! the links between the types, and every place that builds an object of one.
//!
//! Recorded only when asked for (`m31c -loops`, or the switch that turns the
//! error on): a default compile does nothing here.
//!
//! The links, and no others:
//!   - a field, a collection's element, key or value, an enum's payload, what
//!     a channel carries, the base of a distinct type;
//!   - an interface, to every type the program converts to it somewhere. A
//!     type that only has the right methods is not linked;
//!   - an interface, to every lambda written for it that some object may hold
//!     afterwards (src/middle/keeps.rs), and from the lambda to the variables
//!     it captured. A callback that is only called is no link.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use super::Lowerer;
use crate::front::ast::{Program, Ty};
use crate::front::diag::Span;
use crate::middle::ir::{self, Inst, Module};
use crate::middle::keeps::{is_lambda, Keeps};
use crate::middle::type_loops::{Graph, Kind, Link, Node, Place};

/// Shared with the driver, because `lower_program` consumes the lowerer.
pub(super) type LoopLog = Rc<Recorded>;

#[derive(Default)]
pub(super) struct Recorded {
    /// (interface, type) and the first place that converts one to the other.
    converted: RefCell<BTreeMap<(u32, u32), Place>>,
    /// Every object built on the heap, by its type.
    built: RefCell<Vec<(u32, Place)>>,
    graph: RefCell<Graph>,
}

impl Lowerer {
    /// `from` is used where the interface `to` is expected.
    pub(super) fn loop_converted(&self, from: u32, to: u32) {
        if let Some(log) = &self.type_loops {
            log.converted
                .borrow_mut()
                .entry((to, from))
                .or_insert_with(|| (self.cur_module.clone(), Span::new(self.cur_line, 1)));
        }
    }

    /// An object of type `tid` is built here, on the heap.
    ///
    /// In the brackets of `a.make(..)` nothing is recorded: a group whose
    /// types are only built that way is in order, and is not reported. Nor in
    /// those of `stack(..)`: such an object lets go of what it holds when its
    /// block ends, whoever refers to it, so no loop through it is left.
    pub(super) fn loop_built(&self, tid: u32, span: Span) {
        if self.place != ir::Place::Heap {
            return;
        }
        let Some(log) = &self.type_loops else { return };
        if !self.typedefs[tid as usize].is_value {
            log.built
                .borrow_mut()
                .push((tid, (self.cur_module.clone(), span)));
        }
    }

    /// The graph of the finished type table.
    pub(super) fn loop_graph(&mut self, p: &Program) {
        let Some(log) = self.type_loops.clone() else {
            return;
        };
        let saved = std::mem::replace(&mut self.cur_module, p.module.clone());
        let mut g = log.graph.borrow_mut();
        for (tid, t) in self.typedefs.iter().enumerate() {
            let kind = if t.is_interface {
                Kind::Interface
            } else if is_lambda(t) {
                Kind::Lambda
            } else if t.is_chan || t.is_distinct || self.is_builtin_enum(tid) {
                Kind::Through
            } else {
                Kind::User
            };
            let name = match kind {
                Kind::Lambda => "lambda".to_string(),
                _ => self.show_name(&t.name),
            };
            g.nodes.push(Node { name, kind });
        }
        self.cur_module = saved;

        for from in 0..self.typedefs.len() {
            // Only a declaration has names and places to show.
            let through = g.nodes[from].kind == Kind::Through;
            let mut link = |to: Ty, label: &str, at: Option<Span>| {
                let (label, at) = if through { ("", None) } else { (label, at) };
                if let (Ty::User(_), Some(to)) = (to, self.tdef_of(to)) {
                    g.links.push(Link {
                        from,
                        to: to as usize,
                        label: label.to_string(),
                        at: at.map(|s| (self.type_module[from].clone(), s)),
                    });
                }
            };
            if let Some(base) = self.distinct_base[from] {
                link(base, "", None);
            }
            // An embedded field is named after its type, module and all.
            for f in &self.field_params[from] {
                let name = match f.name.as_str() {
                    Self::SELF => "this",
                    n => crate::front::ast::bare(n),
                };
                link(f.ty, name, Some(f.span));
            }
            for (i, payload) in self.variant_surface[from].iter().enumerate() {
                let v = &p.types[from].variants[i];
                for t in payload {
                    link(*t, &v.name, Some(v.span));
                }
            }
        }
        // An arena holds whatever is built in it.
        if let Some(arena) = self.typedefs.iter().position(|t| t.is_arena()) {
            let made = self.arena_types.iter().filter_map(|t| t.type_id());
            g.links.extend(made.map(|to| Link {
                from: arena,
                to: to as usize,
                label: String::new(),
                at: None,
            }));
        }
        let built = log.built.borrow();
        for (&(iface, tid), at) in log.converted.borrow().iter() {
            // A lambda is converted where it is written.
            let own = is_lambda(&self.typedefs[tid as usize])
                .then(|| built.iter().find(|(t, _)| *t == tid))
                .flatten();
            let at = own.map_or(at, |(_, at)| at);
            g.links.push(Link {
                from: iface as usize,
                to: tid as usize,
                label: String::new(),
                at: Some(at.clone()),
            });
        }
        g.built = built
            .iter()
            .map(|(t, at)| (*t as usize, at.clone()))
            .filter(|(t, _)| g.nodes[*t].kind != Kind::Through)
            .collect();
    }

    /// `Option` and `Result`: wrappers around the types a reader declared.
    fn is_builtin_enum(&self, tid: usize) -> bool {
        let t = &self.typedefs[tid];
        t.is_enum && (t.name.starts_with("Option$") || t.name.starts_with("Result$"))
    }
}

/// The graph of a lowered program, without the links to the lambdas that no
/// object ever holds. `m` is the module before the loop passes.
pub(super) fn finish(log: &LoopLog, m: &Module) -> Graph {
    let mut g = log.graph.take();
    let keeps = Keeps::of(m);
    let mut held = vec![false; g.nodes.len()];
    for (fi, f) in m.funcs.iter().enumerate() {
        for inst in f.blocks.iter().flat_map(|b| &b.insts) {
            if let Inst::Alloc { dst, tid, .. } = inst {
                let tid = *tid as usize;
                if g.nodes[tid].kind == Kind::Lambda {
                    held[tid] |= keeps.stored_anywhere(fi, *dst);
                }
            }
        }
    }
    let nodes = &g.nodes;
    g.links
        .retain(|l| nodes[l.to].kind != Kind::Lambda || held[l.to]);
    g
}
