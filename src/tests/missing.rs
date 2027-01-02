//! What could say `const` and does not (src/middle/views.rs, `missing`): found
//! where the word costs nothing, and not where a call would need a lock.

use std::collections::{BTreeSet, HashSet};

use super::ir;
use crate::front::{lexer::Lexer, parser::Parser};
use crate::middle::views::Missing;

const TYPES: &str = "type Page { int number; }\n\
                     type Editor { Page page; int count; }\n\
                     type Log { int count; }\n\
                     type State { int count; }\n\
                     type Action { State state; int by; }\n";

fn all(src: &str) -> Vec<Missing> {
    let toks = Lexer::new(src).tokenize();
    let toks = toks.unwrap_or_else(|d| panic!("{src}\n{d}"));
    let prog = Parser::new(toks).parse_program("");
    let prog = prog.unwrap_or_else(|d| panic!("{src}\n{d}"));
    crate::missing_const(prog, &HashSet::new()).unwrap_or_else(|d| panic!("{src}\n{d}"))
}

fn locks(src: &str) -> usize {
    ir(src).matches("call rt_freeze_enter(").count()
}

/// The names found in `TYPES` and `src`. With all of them written there is no
/// new lock and nothing more to find; with any other there would be a lock.
fn found(src: &str) -> String {
    let src = format!("{TYPES}{src}");
    let (silent, said): (Vec<_>, Vec<_>) = all(&src).into_iter().partition(|m| m.locks);
    let fixed = crate::fix::insert(&src, &said);
    assert!(locks(&fixed) <= locks(&src), "{fixed}");
    let more: Vec<_> = all(&fixed).into_iter().filter(|m| !m.locks).collect();
    assert!(more.is_empty(), "{fixed}\n{more:?}");
    for m in silent {
        let more = crate::fix::insert(&fixed, std::slice::from_ref(&m));
        assert!(locks(&more) > locks(&fixed), "`{}`\n{fixed}", m.name);
    }
    let names: BTreeSet<String> = said.into_iter().map(|m| m.name).collect();
    names.into_iter().collect::<Vec<_>>().join(" ")
}

#[test]
fn a_function_with_one_argument() {
    let src = "int twice(Page page) { return page.number * 2; }\nprint(twice(Page(1)));";
    assert_eq!(found(src), "page");
}

#[test]
fn not_where_the_page_can_be_the_editors() {
    let src = "void draw(Editor editor, Page page) { editor.page.number = page.number + 1; }\n\
               Editor editor = Editor(Page(1), 0);\n\
               draw(editor, editor.page);";
    assert_eq!(found(src), "");
}

#[test]
fn not_where_the_action_holds_the_state() {
    let src = "void click(State state, Action action) { state.count = state.count + action.by; }\n\
               State state = State(1);\n\
               click(state, Action(state, 2));";
    assert_eq!(found(src), "");
}

#[test]
fn where_what_changes_holds_no_part_of_it() {
    let src = "void save(Page page, Log log) { log.count = log.count + page.number; }\n\
               Log log = Log(0);\n\
               Editor editor = Editor(Page(1), 0);\n\
               save(editor.page, log);";
    assert_eq!(found(src), "page");
}

#[test]
fn a_method_called_through_an_interface() {
    let calls = "interface Act { void act(State state); }\n\
                 void run(Act act, State state) { act.act(state); }\n";
    let holds = "void Action.act(State given) { given.count = given.count + by; }\n\
                 State state = State(1);\n\
                 run(Action(state, 2), state);";
    assert_eq!(found(&format!("{calls}{holds}")), "");
    let plain = "type Add { int by; }\n\
                 void Add.act(State given) { given.count = given.count + by; }\n\
                 run(Add(2), State(1));";
    assert_eq!(found(&format!("{calls}{plain}")), "Add.act");
}

/// `inner` needs no lock while `outer` has a view of its own to hand on, and
/// `outer` cannot have one.
#[test]
fn one_that_goes_takes_the_next_along() {
    let inner = "void inner(Editor editor, Page page) { editor.page.number = page.number; }\n\
                 void outer(Editor editor, Page page) { inner(editor, page); }\n";
    let main = "Editor editor = Editor(Page(1), 0);\nouter(editor, editor.page);";
    assert_eq!(found(&format!("{inner}{main}")), "");
    // Nobody passes a second name: both can.
    let main = "outer(Editor(Page(1), 0), Page(2));";
    assert_eq!(found(&format!("{inner}{main}")), "page");
}

#[test]
fn a_written_const_stays_and_is_not_held_against_the_rest() {
    let src = "void draw(Editor editor, const Page page, Log log) {\n\
                   editor.page.number = page.number + log.count;\n\
               }\n\
               Editor editor = Editor(Page(1), 0);\n\
               draw(editor, editor.page, Log(1));";
    assert_eq!(found(src), "log");
}

#[test]
fn a_method_that_a_type_has_through_an_embedded_one() {
    let src = "void Page.copy_to(Editor editor) { editor.page.number = number; }\n\
               type Cover { Page; int color; }\n\
               Page page = Page(1);\n\
               Cover cover = Cover(page, 2);\n";
    let same = "cover.copy_to(Editor(page, 0));";
    assert_eq!(found(&format!("{src}{same}")), "");
    let other = "Cover(Page(2), 2).copy_to(Editor(Page(1), 0));";
    let names = found(&format!("{src}{other}"));
    assert!(names.is_empty() || names == "Page.copy_to", "{names}");
}

#[test]
fn a_change_through_a_loop_variable_is_a_change() {
    for list in ["List", "FlatList", "Array"] {
        let src = format!(
            "void reset({list}<Page> pages) {{ for (Page page in pages) {{ page.number = 0; }} }}\n\
             int sum({list}<Page> shown) {{\n\
                 int all = 0;\n\
                 for (Page page in shown) {{ all = all + page.number; }}\n\
                 return all;\n\
             }}\n\
             {list}<Page> pages = [Page(1)];\nreset(pages);\nprint(sum(pages));"
        );
        assert_eq!(found(&src), "shown", "{list}");
    }
}

#[test]
fn a_comparison_that_changes_its_other_operand() {
    let src = "int Page.cmp(Page other) {\n\
                   other.number = other.number + 0;\n\
                   return number - other.number;\n\
               }\n\
               List<Page> pages = [Page(2), Page(1)];\npages.sort();";
    let said = all(&format!("{TYPES}{src}"));
    assert!(said.iter().all(|m| m.locks), "{said:?}");
}
