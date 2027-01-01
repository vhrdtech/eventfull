//! The signals of a bank by the scopes their names stand in, and which of them are laid out as rows: [ScopeTree].

use std::collections::{BTreeSet, VecDeque};
use std::ops::Range;

/// Most children of a scope laid out side by side: those of a larger one stand in groups of as many.
pub const SCOPE_CHILDREN_MAX: usize = 256;

/// A signal to put in a [ScopeTree].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopedSignal {
    /// Its number in the bank.
    pub signal: u32,
    /// The scope it stands in; None for the top.
    pub scope: Option<usize>,
    /// Its name.
    pub name: String,
}

/// A child of a scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeChild {
    /// The scope at this place of the tree.
    Scope(usize),
    /// The signal at this place of [ScopeTree::signals].
    Signal(usize),
}

/// A scope: a group of rows that folds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    /// Its name and those of the scopes around it, the outermost first; no two scopes of a tree have the same.
    pub path: Vec<String>,
    /// The scope around it.
    pub parent: Option<usize>,
    /// What stands in it, in order.
    pub children: Vec<ScopeChild>,
    /// Every signal in it at any depth, as places of [ScopeTree::signals].
    pub signals: Range<usize>,
}

/// The signals of a bank in their scopes.
///
/// A scope without a signal is left out. Scope 0 is the bank itself.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScopeTree {
    scopes: Vec<Scope>,
    signals: Vec<ScopedSignal>,
}

/// What a scope holds while the tree is built.
#[derive(Debug, Clone, Copy)]
enum Member {
    Scope(usize),
    Signal(usize),
}

impl ScopeTree {
    /// The tree of `signals` in their order, called `name`. `scopes` gives each scope's name and the one around it, which
    /// comes before it.
    pub fn new(name: &str, scopes: &[(Option<usize>, &str)], mut signals: Vec<ScopedSignal>) -> Self {
        // the scopes' members in order of their first signal; a scope joins the one around it once it has a signal
        let mut members: Vec<Vec<Member>> = vec![Vec::new(); scopes.len() + 1];
        let mut is_placed = vec![false; scopes.len()];
        for (i, s) in signals.iter().enumerate() {
            let mut at = s.scope.filter(|k| *k < scopes.len());
            if let Some(m) = members.get_mut(at.map_or(0, |k| k + 1)) {
                m.push(Member::Signal(i));
            }
            while let Some(k) = at {
                match is_placed.get_mut(k) {
                    Some(placed) if !*placed => *placed = true,
                    _ => break,
                }
                let parent = scopes.get(k).and_then(|(p, _)| *p).filter(|p| *p < k);
                if let Some(m) = members.get_mut(parent.map_or(0, |p| p + 1)) {
                    m.push(Member::Scope(k));
                }
                at = parent;
            }
        }
        let mut out = Self::default();
        let mut order = Vec::with_capacity(signals.len());
        out.scopes.push(Scope {
            path: vec![name.to_owned()],
            parent: None,
            children: Vec::new(),
            signals: 0..0,
        });
        out.fill(&members, scopes, &mut order);
        let mut taken: Vec<Option<ScopedSignal>> = signals.drain(..).map(Some).collect();
        out.signals = order.iter().filter_map(|i| taken.get_mut(*i).and_then(Option::take)).collect();
        out
    }

    /// Puts every member in, depth first, without recursion: scopes may nest as deep as a file says.
    fn fill(&mut self, members: &[Vec<Member>], scopes: &[(Option<usize>, &str)], order: &mut Vec<usize>) {
        enum Work<'a> {
            Open {
                scope: usize,
                members: &'a [Member],
            },
            Close {
                scope: usize,
            },
            Put {
                parent: usize,
                member: Member,
            },
            Part {
                parent: usize,
                label: String,
                members: &'a [Member],
            },
        }
        let mut work = vec![Work::Open { scope: 0, members: members.first().map_or(&[], Vec::as_slice) }];
        while let Some(next) = work.pop() {
            match next {
                Work::Open { scope, members } => {
                    if let Some(s) = self.scopes.get_mut(scope) {
                        s.signals = order.len()..order.len();
                    }
                    work.push(Work::Close { scope });
                    if members.len() > SCOPE_CHILDREN_MAX {
                        let size = part_size(members.len());
                        for (i, part) in members.chunks(size).enumerate().collect::<Vec<_>>().into_iter().rev() {
                            let label = format!("{} to {}", i * size, i * size + part.len() - 1);
                            work.push(Work::Part { parent: scope, label, members: part });
                        }
                    } else {
                        work.extend(members.iter().rev().map(|m| Work::Put { parent: scope, member: *m }));
                    }
                }
                Work::Close { scope } => {
                    if let Some(s) = self.scopes.get_mut(scope) {
                        s.signals.end = order.len();
                    }
                }
                Work::Put { parent, member: Member::Signal(i) } => {
                    if let Some(s) = self.scopes.get_mut(parent) {
                        s.children.push(ScopeChild::Signal(order.len()));
                        order.push(i);
                    }
                }
                Work::Put { parent, member: Member::Scope(k) } => {
                    let label = scopes.get(k).map_or("", |(_, name)| *name);
                    let scope = self.add(parent, label);
                    work.push(Work::Open { scope, members: members.get(k + 1).map_or(&[], Vec::as_slice) });
                }
                Work::Part { parent, label, members } => {
                    let scope = self.add(parent, &label);
                    work.push(Work::Open { scope, members });
                }
            }
        }
    }

    /// A scope `label` in `parent`; where that has one of the name, a number tells them apart.
    fn add(&mut self, parent: usize, label: &str) -> usize {
        let at = self.scopes.len();
        let Some(around) = self.scopes.get(parent) else { return at };
        let taken: BTreeSet<&str> = around
            .children
            .iter()
            .filter_map(|c| match c {
                ScopeChild::Scope(k) => self.scopes.get(*k)?.path.last().map(String::as_str),
                ScopeChild::Signal(_) => None,
            })
            .collect();
        let mut name = label.to_owned();
        let mut times = 1;
        while taken.contains(name.as_str()) {
            times += 1;
            name = format!("{label} ({times})");
        }
        let mut path = around.path.clone();
        path.push(name);
        self.scopes.push(Scope { path, parent: Some(parent), children: Vec::new(), signals: 0..0 });
        if let Some(around) = self.scopes.get_mut(parent) {
            around.children.push(ScopeChild::Scope(at));
        }
        at
    }

    /// Its scopes; each comes after the one around it.
    pub fn scopes(&self) -> &[Scope] {
        &self.scopes
    }

    /// Its signals, those of a scope side by side.
    pub fn signals(&self) -> &[ScopedSignal] {
        &self.signals
    }
}

/// How many members a group of a scope with `count` of them takes, so that the groups are few enough too.
fn part_size(count: usize) -> usize {
    let mut size = SCOPE_CHILDREN_MAX;
    while count.div_ceil(size) > SCOPE_CHILDREN_MAX {
        size *= SCOPE_CHILDREN_MAX;
    }
    size
}

/// Which scopes of several trees are open: those asked for, their children at most `rows_max` together.
///
/// Scopes `first` come before others with those around them, the last one first; the others outermost first.
///
/// A scope is given as its tree and its place there.
pub fn open_scopes(
    trees: &[&ScopeTree],
    rows_max: usize,
    first: &[(usize, usize)],
    is_open: impl Fn(&Scope) -> bool,
) -> BTreeSet<(usize, usize)> {
    let mut open = BTreeSet::new();
    let mut left = rows_max;
    let scope_of = |(tree, at): (usize, usize)| trees.get(tree)?.scopes.get(at);
    let mut take = |key: (usize, usize), open: &mut BTreeSet<(usize, usize)>| {
        let Some(scope) = scope_of(key) else { return false };
        if open.contains(&key) {
            return true;
        }
        let fits = is_open(scope) && scope.children.len() <= left;
        if fits {
            left -= scope.children.len();
            open.insert(key);
        }
        fits
    };
    for &(tree, at) in first.iter().rev() {
        let mut around: Vec<usize> = std::iter::successors(Some(at), |k| scope_of((tree, *k))?.parent).collect();
        around.reverse();
        for k in around {
            if !take((tree, k), &mut open) {
                break;
            }
        }
    }
    let mut next: VecDeque<(usize, usize)> = (0..trees.len()).map(|t| (t, 0)).collect();
    while let Some(key) = next.pop_front() {
        if take(key, &mut open)
            && let Some(scope) = scope_of(key)
        {
            next.extend(scope.children.iter().filter_map(|c| match c {
                ScopeChild::Scope(k) => Some((key.0, *k)),
                ScopeChild::Signal(_) => None,
            }));
        }
    }
    open
}
