//! "May the callee keep this parameter?" (src/middle/keeps.rs). The loop
//! check, `stack(..)` and `FlatList` all rely on these answers.

use crate::front::{lexer::Lexer, parser::Parser};
use crate::middle::keeps::{Fate, Keeps};
use crate::middle::{
    ir::{Inst, Module},
    lower::Lowerer,
    mono::Mono,
};

const TYPES: &str = "
type Item { int n; }
type Box { Item item; }
type Shelf { List<Item> items; Option<Item> first; Map<str, Item> named; }
interface Use { void run(Item i); }
interface Make { Item make(); }
";

fn module(src: &str) -> Module {
    let toks = Lexer::new(&format!("{TYPES}{src}")).tokenize().unwrap();
    let prog = Parser::new(toks).parse_program("").unwrap();
    let prog = Mono::run(prog).unwrap_or_else(|d| panic!("{d}"));
    Lowerer::new()
        .lower_program(&prog)
        .unwrap_or_else(|d| panic!("{d}"))
}

/// The fate of parameter `i` of `f`.
fn fate(src: &str, f: &str, i: usize) -> Fate {
    Keeps::of(&module(src)).param(f, i)
}

/// The fate without what `const` asks about, which src/tests/views.rs tests.
fn kept(f: Fate) -> String {
    let all = format!("{f:?}");
    let parts = all.trim_matches(['[', ']']).split(", ");
    let keep: Vec<&str> = parts.filter(|p| !p.starts_with("changed")).collect();
    format!("[{}]", keep.join(", "))
}

fn is(src: &str, want: &str) {
    assert_eq!(kept(fate(src, "f", 0)), want, "{src}");
}

/// The fate of the first object `f` makes, and `stored_anywhere`.
fn first_made(m: &Module, f: &str) -> (Fate, bool) {
    let fi = m.funcs.iter().position(|x| x.name == f).unwrap();
    let mut insts = m.funcs[fi].blocks.iter().flat_map(|b| &b.insts);
    let made = insts.find_map(|i| match i {
        Inst::Alloc { dst, .. } => Some(*dst),
        _ => None,
    });
    let k = Keeps::of(m);
    (
        k.at(fi, made.unwrap()),
        k.stored_anywhere(fi, made.unwrap()),
    )
}

const KEPT: &str = "[kept, kept inside, stored, stored inside]";

#[test]
fn reading_and_changing_keeps_nothing() {
    is("int f(Item i) { return i.n; }", "[]");
    is("void f(Item i) { i.n = 3; }", "[]");
    is("void f(Item i) { Item j = i; j.n = 3; }", "[]");
    is("void f(Item i) { const Item j = i; print(j.n); }", "[]");
    is(
        "int f(List<Item> xs) { int s = 0; for (Item x in xs) { s = s + x.n; } return s; }",
        "[]",
    );
    is(
        "int f(List<Item> xs) { xs.reverse(); return xs.size(); }",
        "[]",
    );
    is(
        "bool f(Map<str, Item> m) { m.remove(\"a\"); return m.contains(\"b\"); }",
        "[]",
    );
}

#[test]
fn an_ordered_map_answers_like_a_map() {
    for body in [
        "bool f(MAP m) { m.remove(\"a\"); return m.contains(\"b\"); }",
        "void f(MAP m, Shelf s) { s.items.push(m.get(\"a\").or(Item(1))); }",
        "void f(MAP m, Shelf s) { s.items = m.values(); }",
        "void f(Item i, MAP m) { m.set(\"a\", i); }",
        "MAP f(Item i) { return {\"a\": i}; }",
        "MAP f(MAP m) { return clone(m); }",
    ] {
        let of = |map: &str| format!("{:?}", fate(&body.replace("MAP", map), "f", 0));
        assert_eq!(of("OrderedMap<str, Item>"), of("Map<str, Item>"), "{body}");
    }
}

#[test]
fn stored_in_something_older() {
    is("void f(Item i, Shelf s) { s.items.push(i); }", KEPT);
    is("void f(Item i, Shelf s) { s.items = [i]; }", KEPT);
    is("void f(Item i, Shelf s) { s.items[0] = i; }", KEPT);
    is("void f(Item i, Shelf s) { s.items.insert(0, i); }", KEPT);
    is("void f(Item i, Shelf s) { s.named.set(\"a\", i); }", KEPT);
    is("void f(Item i, Box b) { b.item = i; }", KEPT);
    is(
        "void f(Item i, Shelf s) { s.first = Option<Item>.Some(i); }",
        KEPT,
    );
    is("void f(Item i, List<Box> bs) { bs.push(Box(i)); }", KEPT);
    is(
        "void f(Item i, List<List<Item>> xs) { xs.push([i; 3]); }",
        KEPT,
    );
}

#[test]
fn stored_through_another_name() {
    is(
        "void f(Item i, Shelf s, bool b) { Item j = Item(1); if (b) { j = i; } s.items.push(j); }",
        KEPT,
    );
    is("void f(Item i, Shelf s) { Item j = Item(1); for (int k in 0..3) { s.items.push(j); j = i; } }", KEPT);
    // Put into a local object first, and taken out again under another name.
    is(
        "void f(Item i, Shelf s) { Box b = Box(i); Box c = b; s.items.push(c.item); }",
        KEPT,
    );
    is(
        "void f(Item i, Shelf s) { List<Item> l = []; l.push(i); s.items.push(l.pop()); }",
        KEPT,
    );
}

#[test]
fn what_is_inside_is_told_apart() {
    is(
        "void f(Box b, Shelf s) { s.items.push(b.item); }",
        "[kept inside, stored inside]",
    );
    is(
        "void f(Shelf a, Shelf s) { s.items.push(a.items[0]); }",
        "[kept inside, stored inside]",
    );
    is(
        "void f(List<Item> xs, Shelf s) { s.items = clone(xs); }",
        "[kept inside, stored inside]",
    );
    is("Item f(Box b) { return b.item; }", "[returned inside]");
    is(
        "Box f(Box b) { return clone(b); }",
        "[returned inside, stored inside]",
    );
}

#[test]
fn returned() {
    is(
        "Item f(Item i) { return i; }",
        "[returned, returned inside]",
    );
    is(
        "Option<Item> f(Item i) { return Option<Item>.Some(i); }",
        "[returned, returned inside]",
    );
    is(
        "Box f(Item i) { return Box(i); }",
        "[returned, returned inside, stored, stored inside]",
    );
    is(
        "Item g(Item i) { return i; } int f(Item i) { return g(i).n; }",
        "[]",
    );
    is(
        "Item g(Item i) { return i; } void f(Item i, Shelf s) { s.items.push(g(i)); }",
        KEPT,
    );
    is(
        "Box g(Item i) { return Box(i); } void f(Item i, Shelf s) { s.items.push(g(i).item); }",
        KEPT,
    );
}

#[test]
fn a_local_object_is_stored_but_not_kept() {
    is(
        "int f(Item i) { Box b = Box(i); return b.item.n; }",
        "[stored, stored inside]",
    );
    is(
        "int f(Item i) { List<Item> l = [i, i]; return l.size(); }",
        "[stored, stored inside]",
    );
}

#[test]
fn through_calls() {
    is("void g(Item i, Shelf s) { s.items.push(i); } void h(Item i, Shelf s) { g(i, s); } void f(Item i, Shelf s) { h(i, s); }", KEPT);
    is(
        "void Shelf.add(Item i) { items.push(i); } void f(Item i, Shelf s) { s.add(i); }",
        KEPT,
    );
    // Recursion, kept only at its end; and two functions that call each other.
    is("void f(Item i, Shelf s, int n) { if (n == 0) { s.items.push(i); return; } f(i, s, n - 1); }", KEPT);
    is("int g(Item i, int n) { if (n == 0) { return i.n; } return f(i, n - 1); } int f(Item i, int n) { return g(i, n); }", "[]");
    // Only the second parameter of `g` is kept.
    is("void g(Item a, Item b, Shelf s) { s.items.push(b); } void f(Item i, Shelf s) { g(i, Item(1), s); }", "[]");
}

#[test]
fn every_implementation_counts() {
    let reads = "type Reader { int n; } void Reader.run(Item i) { n = i.n; }";
    let keeps = "type Keeper { List<Item> all; } void Keeper.run(Item i) { all.push(i); }";
    let f = "void f(Item i, Use u) { u.run(i); }";
    is(&format!("{reads}{f}"), "[]");
    is(&format!("{reads}{keeps}{f}"), KEPT);
    // A lambda is an implementation too.
    is(
        &format!("{f} void g(Shelf s) {{ f(Item(1), (Item i) => s.items.push(i)); }}"),
        KEPT,
    );
}

#[test]
fn captured() {
    // Called and gone: neither kept nor stored.
    is(
        "int g(Make m) { return m.make().n; } int f(Item i) { return g(() => i); }",
        "[]",
    );
    // The lambda is stored, and the item with it.
    is(
        "type Later { List<Make> all; } void f(Item i, Later l) { l.all.push(() => i); }",
        KEPT,
    );
    // The lambda's own result is what is stored.
    is("void g(Make m, Shelf s) { s.items.push(m.make()); } void f(Item i, Shelf s) { g(() => i, s); }", KEPT);
}

#[test]
fn handed_to_another_thread() {
    // Only a value made here may cross, so there is no parameter to ask.
    for how in ["send(c, i);", "spawn g(i);"] {
        let m = module(&format!(
            "void g(Item i) {{ print(i.n); }} void f(Chan<Item> c) {{ Item i = Item(1); {how} }}"
        ));
        assert_eq!(format!("{:?}", first_made(&m, "f").0), KEPT, "{how}");
    }
}

#[test]
fn a_destructor_may_keep_what_it_holds() {
    let t = "type Guard { Item item; Shelf home; } void Guard.drop() { home.items.push(item); }";
    is(
        &format!("{t} void f(Item i, Shelf s) {{ Guard g = Guard(i, s); }}"),
        KEPT,
    );
}

#[test]
fn a_reserved_method_called_by_the_runtime_counts() {
    let t = "type Key { int n; Shelf log; Item item; } int Key.hash() { return n; }";
    let quiet = "bool Key.eq(Key o) { return n == o.n; }";
    let loud = "bool Key.eq(Key o) { log.items.push(o.item); return n == o.n; }";
    let f = "bool f(Key k, Map<Key, int> m) { return m.contains(k); }";
    is(&format!("{t}{quiet}{f}"), "[]");
    is(&format!("{t}{loud}{f}"), "[kept inside, stored inside]");
}

#[test]
fn the_unknown_keeps_everything() {
    let all = "[kept, kept inside, returned, returned inside, stored, stored inside]";
    assert_eq!(kept(fate("", "no_such_function", 0)), all);
    assert_eq!(kept(fate("void f(Item i) {}", "f", 7)), all);
}

#[test]
fn a_result_stored_by_a_caller() {
    let m = module(
        "Item quiet() { return Item(1); } Item pass() { return loud(); } \
         Item loud() { return Item(2); } \
         void f(Shelf s) { print(quiet().n); s.items.push(pass()); }",
    );
    for (name, want) in [("quiet", false), ("loud", true)] {
        let (fate, stored) = first_made(&m, name);
        assert!(!fate.kept());
        assert_eq!(stored, want, "{name}");
    }
}

const IFACE: &str = "
interface Num { int get(); }
int Item.get() { return n; }
type Nums { List<Num> all; Map<str, Num> named; Num one; Option<Num> maybe; }
interface Sink { void take(Num x); }
";

/// Parameter 0 of `f` is an `Item`, used as an interface value; and the same
/// with the parameter an interface value from the start.
fn iface(src: &str, want: &str) {
    for from in ["Item", "Num"] {
        let src = src.replace("PARAM", &format!("{from} i"));
        is(&format!("{IFACE}{src}"), want);
    }
}

#[test]
fn an_interface_value_is_the_same_object() {
    let m = module(&format!(
        "{IFACE} int f(Item i) {{ Num x = i; return x.get(); }}"
    ));
    let converts = |i: &Inst| matches!(i, Inst::ToIface { .. });
    let f = m.funcs.iter().find(|f| f.name == "f").unwrap();
    assert!(f.blocks.iter().flat_map(|b| &b.insts).any(converts));
    iface("int f(PARAM) { Num x = i; return x.get(); }", "[]");
    iface(
        "int g(Num x) { return x.get(); } int f(PARAM) { return g(i); }",
        "[]",
    );
}

#[test]
fn an_interface_value_in_a_list() {
    iface("void f(PARAM, Nums s) { s.all.push(i); }", KEPT);
    iface("void f(PARAM, Nums s) { s.all.insert(0, i); }", KEPT);
    iface("void f(PARAM, Nums s) { s.all[0] = i; }", KEPT);
    iface("void f(PARAM, Nums s) { s.all = [i]; }", KEPT);
    iface("void f(PARAM, Nums s) { s.all = [i; 3]; }", KEPT);
    iface(
        "void f(PARAM, List<Array<Num>> s) { s.push([i, i]); }",
        KEPT,
    );
    iface(
        "void f(PARAM, List<Array<Num>> s) { s.push([i; 3]); }",
        KEPT,
    );
    // Through a local list and out again.
    iface(
        "void f(PARAM, Nums s) { List<Num> l = [i]; s.all.push(l[0]); }",
        KEPT,
    );
    iface(
        "void f(PARAM, Nums s) { List<Num> l = [i]; s.all.push(l.pop()); }",
        KEPT,
    );
    iface(
        "void f(PARAM, Nums s) { List<Num> l = [i]; s.all.push(l.remove_at(0)); }",
        KEPT,
    );
    iface(
        "void f(PARAM, Nums s) { List<Num> l = [i]; s.all = clone(l); }",
        KEPT,
    );
    iface(
        "void f(PARAM, Nums s) { List<Num> l = [i]; for (Num x in l) { s.all.push(x); } }",
        KEPT,
    );
    let local = "[stored, stored inside]";
    iface(
        "int f(PARAM) { List<Num> l = [i]; return l[0].get(); }",
        local,
    );
    iface(
        "int f(PARAM) { Array<Num> l = [i; 3]; return l[0].get(); }",
        local,
    );
    is(
        &format!("{IFACE} int f(List<Num> xs) {{ return xs[0].get(); }}"),
        "[]",
    );
}

#[test]
fn an_interface_value_in_a_map() {
    iface("void f(PARAM, Nums s) { s.named.set(\"a\", i); }", KEPT);
    iface("void f(PARAM, Nums s) { s.named = {\"a\": i}; }", KEPT);
    iface(
        "void f(PARAM, Nums s) { Map<str, Num> m = {\"a\": i}; s.all.push(m.get(\"a\").or(Item(1))); }",
        KEPT,
    );
    iface(
        "void f(PARAM, Nums s) { Map<str, Num> m = {\"a\": i}; s.all = m.values(); }",
        KEPT,
    );
    iface(
        "int f(PARAM) { Map<str, Num> m = {\"a\": i}; return m.get(\"a\").or(Item(1)).get(); }",
        "[stored, stored inside]",
    );
    is(
        &format!("{IFACE} int f(Map<str, Num> m) {{ return m.get(\"a\").or(Item(1)).get(); }}"),
        "[]",
    );
}

#[test]
fn an_interface_value_in_a_field() {
    iface("void f(PARAM, Nums s) { s.one = i; }", KEPT);
    iface(
        "void f(PARAM, Nums s) { s.maybe = Option<Num>.Some(i); }",
        KEPT,
    );
    iface(
        "void f(PARAM, List<Nums> s) { s.push(Nums([], {}, i, Option<Num>.None)); }",
        KEPT,
    );
    iface(
        "int f(PARAM) { Nums s = Nums([], {}, i, Option<Num>.None); return s.one.get(); }",
        "[stored, stored inside]",
    );
    is(
        &format!("{IFACE} int f(Nums s) {{ return s.one.get(); }}"),
        "[]",
    );
    is(
        &format!("{IFACE} void f(Nums a, Nums s) {{ s.all.push(a.one); }}"),
        "[kept inside, stored inside]",
    );
}

#[test]
fn an_interface_value_returned() {
    let out = "[returned, returned inside]";
    iface("Num f(PARAM) { return i; }", out);
    iface("Option<Num> f(PARAM) { return Option<Num>.Some(i); }", out);
    iface(
        "Num g(PARAM) { return i; } void f(PARAM, Nums s) { s.all.push(g(i)); }",
        KEPT,
    );
    iface(
        "Num g(PARAM) { return i; } int f(PARAM) { return g(i).get(); }",
        "[]",
    );
}

#[test]
fn an_interface_value_given_to_an_interface_method() {
    let reads = "type Reader { int n; } void Reader.take(Num x) { n = x.get(); }";
    let keeps = "type Keeper { List<Num> all; } void Keeper.take(Num x) { all.push(x); }";
    let f = "void f(PARAM, Sink u) { u.take(i); }";
    iface(&format!("{reads}{f}"), "[]");
    iface(&format!("{reads}{keeps}{f}"), KEPT);
    // The receiver, kept by its own method.
    let own = "type Own { int n; List<Own> home; } int Own.get() { home.push(this); return n; }";
    is(
        &format!("{IFACE}{own} int f(Num x) {{ return x.get(); }}"),
        KEPT,
    );
    is(
        &format!("{IFACE}{own} int f(Own o) {{ Num x = o; return x.get(); }}"),
        KEPT,
    );
}

#[test]
fn an_interface_value_sent() {
    for how in ["send(c, i);", "spawn g(i);"] {
        let m = module(&format!(
            "{IFACE} void g(Num x) {{ print(x.get()); }} \
             void f(Chan<Num> c) {{ Item i = Item(1); {how} }}"
        ));
        assert_eq!(format!("{:?}", first_made(&m, "f").0), KEPT, "{how}");
    }
}
