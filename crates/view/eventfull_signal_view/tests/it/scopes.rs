//! The signals of a bank in their scopes, and which scopes fit as rows.

use std::collections::BTreeSet;

use eventfull_signal_view::{SCOPE_CHILDREN_MAX, ScopeChild, ScopeTree, ScopedSignal, open_scopes};

fn signals(scopes: &[Option<usize>]) -> Vec<ScopedSignal> {
    let numbered = scopes.iter().zip(0..);
    numbered
        .map(|(scope, signal)| ScopedSignal { signal, scope: *scope, name: format!("s{signal}") })
        .collect()
}

/// The tree as lines: a scope's path, or a signal's name, each under the one around it.
fn lines(tree: &ScopeTree) -> Vec<String> {
    let mut out = Vec::new();
    let mut work = vec![ScopeChild::Scope(0)];
    while let Some(next) = work.pop() {
        match next {
            ScopeChild::Scope(k) => {
                let scope = &tree.scopes()[k];
                out.push(scope.path.join("/"));
                work.extend(scope.children.iter().rev());
            }
            ScopeChild::Signal(i) => out.push(tree.signals()[i].name.clone()),
        }
    }
    out
}

#[test]
fn signals_stand_in_their_scopes_in_the_banks_order() {
    let scopes = [(None, "top"), (Some(0), "cpu"), (None, "empty"), (Some(0), "cpu")];
    let tree = ScopeTree::new("bank", &scopes, signals(&[None, Some(1), Some(0), Some(1), Some(3), None]));
    let expected = [
        "bank",
        "s0",
        "bank/top",
        "bank/top/cpu",
        "s1",
        "s3",
        "s2",
        "bank/top/cpu (2)",
        "s4",
        "s5",
    ];
    assert_eq!(lines(&tree), expected, "a scope stands at its first signal, one without a signal nowhere");
    let inside = |k: usize| tree.signals()[tree.scopes()[k].signals.clone()].iter().map(|s| s.signal).collect::<Vec<_>>();
    assert_eq!(inside(0), [0, 1, 3, 2, 4, 5]);
    assert_eq!(inside(1), [1, 3, 2, 4], "a scope's signals at any depth stand side by side");
}

#[test]
fn a_large_scope_is_in_parts() {
    let count = SCOPE_CHILDREN_MAX * 300;
    let tree = ScopeTree::new("bank", &[], signals(&vec![None; count]));
    assert!(tree.scopes().iter().all(|s| s.children.len() <= SCOPE_CHILDREN_MAX), "no scope has too many");
    assert_eq!(tree.scopes()[0].signals, 0..count);
    assert_eq!(tree.scopes()[1].path, ["bank", "0 to 65535"]);
    assert_eq!(tree.scopes()[2].path, ["bank", "0 to 65535", "0 to 255"]);
    assert!(tree.signals().iter().zip(0..).all(|(s, i)| s.signal == i), "in order");
}

#[test]
fn a_wrong_scope_is_the_top() {
    let scopes = [(Some(1), "a"), (Some(1), "b")];
    let tree = ScopeTree::new("bank", &scopes, signals(&[Some(0), Some(1), Some(7)]));
    assert_eq!(lines(&tree), ["bank", "bank/a", "s0", "bank/b", "s1", "s2"]);
}

#[test]
fn scopes_open_outermost_first_while_they_fit() {
    let scopes = [(None, "a"), (None, "b")];
    let of: Vec<Option<usize>> = (0..20).map(|i| Some(i / 10)).collect();
    let tree = ScopeTree::new("bank", &scopes, signals(&of));
    let open = |rows, first: &[(usize, usize)]| open_scopes(&[&tree], rows, first, |_| true);
    assert_eq!(open(22, &[]), BTreeSet::from([(0, 0), (0, 1), (0, 2)]));
    assert_eq!(open(21, &[]), BTreeSet::from([(0, 0), (0, 1)]), "the second scope does not fit");
    assert_eq!(open(21, &[(0, 2)]), BTreeSet::from([(0, 0), (0, 2)]), "the one asked for last does");
    assert_eq!(open(1, &[]), BTreeSet::new());
    let folded = open_scopes(&[&tree, &tree], 100, &[(0, 1)], |s| s.path.len() == 1);
    assert_eq!(folded, BTreeSet::from([(0, 0), (1, 0)]), "a folded scope stays folded");
}
