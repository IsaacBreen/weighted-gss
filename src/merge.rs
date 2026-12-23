//! Merging and popping, written once for both layers.
//!
//! Merging is the subset construction: a set of positions becomes one node by
//! merging, for each top value, the children found under that value. Each set is
//! merged once, so shared graphs cost their size and not their number of stacks.
//! The walk uses its own stack because graphs can be as deep as the input.

use crate::node::Node;
use crate::position::{Fork, Key, NodeOf, Position};
use crate::segment::Segment;
use crate::small_map::SmallMap;
use rustc_hash::{FxHashMap, FxHashSet};
use smallvec::{SmallVec, smallvec};
use std::hash::Hash;
use std::sync::Arc;

type Set<P> = SmallVec<[P; 2]>;
type SetKey = SmallVec<[Key; 2]>;

/// Finished merges, by the positions that went in.
pub(crate) type Memo<N> = FxHashMap<SetKey, Arc<N>>;

/// Sets up to this size are searched for duplicates by scanning.
const SCAN_LIMIT: usize = 8;

fn remove_duplicates<S, P: Position<S>>(set: &mut Set<P>) {
    if set.len() <= SCAN_LIMIT {
        let mut kept = 0;
        for index in 0..set.len() {
            let position = set[index];
            if set[..kept]
                .iter()
                .all(|other| other.key() != position.key())
            {
                set[kept] = position;
                kept += 1;
            }
        }
        set.truncate(kept);
    } else {
        let mut seen = FxHashSet::default();
        set.retain(|position| seen.insert(position.key()));
    }
}

fn set_key<S, P: Position<S>>(set: &[P]) -> SetKey {
    let mut key: SetKey = set.iter().map(Position::key).collect();
    key.sort_unstable();
    key
}

/// Merge a set at the cost of a lookup, if possible. Leaves no duplicates in it.
fn resolve<S, P: Position<S>>(set: &mut Set<P>, cache: &mut P::Cache) -> Option<Arc<NodeOf<S, P>>> {
    remove_duplicates(set);
    match set.as_slice() {
        [] => Some(Node::nothing()),
        [position] => Some(position.to_node()),
        _ => P::merge_aligned(set).or_else(|| {
            let memo = P::memo(cache);
            if memo.is_empty() {
                return None;
            }
            memo.get(&set_key(set)).cloned()
        }),
    }
}

fn common_prefix<S: Eq>(left: &[S], right: &[S]) -> usize {
    let common = left.len().min(right.len());
    // Comparing whole slices is much faster for simple symbols.
    if left[..common] == right[..common] {
        return common;
    }
    let pairs = left.iter().zip(right);
    pairs.take_while(|(left, right)| left == right).count()
}

/// The length of the run shared by every position.
fn common_run<S: Eq, P: Position<S>>(set: &[P]) -> usize {
    let (first, others) = set.split_first().expect("sets are non-empty");
    let run = first.run();
    others.iter().fold(run.len(), |common, other| {
        common_prefix(&run[..common], other.run())
    })
}

/// A set whose merge is under way.
struct Frame<'a, S, P: Position<S>> {
    set: Set<P>,
    work: Work<'a, S, P>,
}

enum Work<'a, S, P: Position<S>> {
    /// Every stack starts with `values`. Waits for the merge of what follows.
    Run {
        values: Vec<S>,
        rest: Set<P>,
        floor: Option<Arc<NodeOf<S, P>>>,
    },
    Fork {
        empty: Option<P::Empty>,
        pending: std::vec::IntoIter<(&'a S, Set<P>)>,
        /// The top value whose children are being merged.
        current: Option<&'a S>,
        children: SmallMap<S, Arc<NodeOf<S, P>>>,
    },
}

impl<'a, S, P> Frame<'a, S, P>
where
    S: Clone + Eq + Hash + 'a,
    P: Fork<'a, S>,
{
    fn new(set: Set<P>, cache: &mut P::Cache) -> Self {
        let mut common = common_run(&set);
        if common == 0 {
            return Self::fork(set);
        }
        let mut values = Vec::new();
        let mut rest = set.clone();
        loop {
            values.extend_from_slice(&rest[0].run()[..common]);
            for position in &mut rest {
                *position = position.skip(common);
            }
            let floor = resolve(&mut rest, cache);
            if floor.is_none() {
                common = common_run(&rest);
            }
            if floor.is_some() || common == 0 {
                let work = Work::Run {
                    values,
                    rest,
                    floor,
                };
                return Self { set, work };
            }
        }
    }

    fn fork(set: Set<P>) -> Self {
        let mut empty: Option<P::Empty> = None;
        let most = set.iter().map(Position::fork_len).max().unwrap_or(0);
        let mut groups = SmallMap::<&'a S, Set<P>>::with_capacity(most.max(set.len()));
        for position in &set {
            if let Some(more) = position.empty() {
                empty = Some(match empty {
                    Some(joined) => P::join_empty(joined, more),
                    None => more.clone(),
                });
            }
            position.each_top(|top, below| {
                groups.get_or_insert_with(top, Set::new).push(below);
            });
        }
        let children = SmallMap::with_capacity(groups.len());
        Self {
            set,
            work: Work::Fork {
                empty,
                pending: groups.into_entries().into_iter(),
                current: None,
                children,
            },
        }
    }

    /// Resolve what can be resolved, and return the next set that needs a frame.
    fn next_unresolved(&mut self, cache: &mut P::Cache) -> Option<Set<P>> {
        match &mut self.work {
            Work::Run { rest, floor, .. } => floor.is_none().then(|| rest.clone()),
            Work::Fork {
                pending,
                current,
                children,
                ..
            } => pending.find_map(|(top, mut set)| {
                let child = resolve(&mut set, cache).or_else(|| P::merge_whole(&set, cache));
                if let Some(child) = child {
                    children.push(top.clone(), child);
                    return None;
                }
                *current = Some(top);
                Some(set)
            }),
        }
    }

    fn accept(&mut self, node: Arc<NodeOf<S, P>>) {
        match &mut self.work {
            Work::Run { floor, .. } => *floor = Some(node),
            Work::Fork {
                current, children, ..
            } => {
                let top = current.take().expect("a child was being merged");
                children.push(top.clone(), node);
            }
        }
    }

    /// Build the merged node, or reuse an input that already equals it.
    fn finish(self) -> (Set<P>, Arc<NodeOf<S, P>>) {
        let Self { set, work } = self;
        let node = match work {
            Work::Run { values, floor, .. } => {
                let floor = floor.expect("the floor is merged");
                let unchanged = set
                    .iter()
                    .find(|position| descend(**position, values.len()).0.is(&floor));
                match unchanged {
                    Some(position) => position.to_node(),
                    None => {
                        let values = Segment::from_top_first(values);
                        Node::segment(values.expect("runs are non-empty"), floor)
                    }
                }
            }
            Work::Fork {
                empty, children, ..
            } => {
                let unchanged = set.iter().find(|position| {
                    let same_empty = match (position.empty(), &empty) {
                        (None, None) => true,
                        (Some(left), Some(right)) => P::same_empty(left, right),
                        _ => false,
                    };
                    let mut same = same_empty && position.fork_len() == children.len();
                    if same {
                        position.each_top(|top, below| {
                            same = same && children.get(top).is_some_and(|child| below.is(child));
                        });
                    }
                    same
                });
                match unchanged {
                    Some(position) => position.to_node(),
                    None => Node::fork(empty, children),
                }
            }
        };
        (set, node)
    }
}

/// Merge the graphs at `positions` into one node.
pub(crate) fn merge<'a, S, P>(
    positions: impl IntoIterator<Item = P>,
    cache: &mut P::Cache,
) -> Arc<NodeOf<S, P>>
where
    S: Clone + Eq + Hash + 'a,
    P: Fork<'a, S>,
{
    let mut set: Set<P> = positions
        .into_iter()
        .filter(|position| {
            !position.run().is_empty() || position.empty().is_some() || position.fork_len() > 0
        })
        .collect();
    if let Some(node) = resolve(&mut set, cache).or_else(|| P::merge_whole(&set, cache)) {
        return node;
    }
    let mut frames = vec![Frame::new(set, cache)];
    loop {
        let frame = frames.last_mut().expect("the first frame returns");
        if let Some(set) = frame.next_unresolved(cache) {
            frames.push(Frame::new(set, cache));
            continue;
        }
        let (set, node) = frames.pop().expect("a frame is open").finish();
        let Some(parent) = frames.last_mut() else {
            return node;
        };
        P::memo(cache).insert(set_key(&set), node.clone());
        parent.accept(node);
    }
}

/// Move down a run by up to `count` values. Returns how many are left to skip.
fn descend<S, P: Position<S>>(mut position: P, mut count: usize) -> (P, usize) {
    while count > 0 {
        let step = position.run().len().min(count);
        if step == 0 {
            break;
        }
        position = position.skip(step);
        count -= step;
    }
    (position, count)
}

/// Remove `count` values from every stack that has that many.
pub(crate) fn popn<'a, S, P>(start: P, count: usize) -> Arc<NodeOf<S, P>>
where
    S: Clone + Eq + Hash + 'a,
    P: Fork<'a, S>,
{
    let (start, count) = descend(start, count);
    if count == 0 {
        return start.to_node();
    }
    let mut found = Set::new();
    let mut seen = FxHashSet::<(Key, usize)>::default();
    let mut work: SmallVec<[(P, usize); 4]> = smallvec![(start, count)];
    while let Some((position, left)) = work.pop() {
        let (position, left) = descend(position, left);
        if left == 0 {
            found.push(position);
            continue;
        }
        position.each_child(|_, child| {
            if left == 1 {
                found.push(child);
            } else if seen.insert((child.key(), left - 1)) {
                work.push((child, left - 1));
            }
        });
    }
    merge(found, &mut P::Cache::default())
}
