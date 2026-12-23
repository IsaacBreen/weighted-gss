use crate::Weight;
use crate::merge::{merge, popn};
use crate::node::{Node, Region, StackRef, WeightedRef};
use crate::position::{Fork, Position, WeightedCache, WeightedPosition};
use crate::segment::Segment;
use crate::stack_visit::{self, StackLimitExceeded};
use crate::weight_regions;
use rustc_hash::FxHashMap;
use smallvec::SmallVec;
use std::fmt;
use std::hash::Hash;
use std::sync::Arc;

/// A value in the trie of input stacks. Children sit above their parent.
struct TrieNode<S> {
    symbol: S,
    parent: usize,
    children: usize,
    ends_stack: bool,
}

/// Build one graph per bottom-to-top stack, sharing common bottoms.
fn share_stacks<S>(stacks: Vec<Vec<S>>) -> Vec<StackRef<S>>
where
    S: Clone + Eq + Hash,
{
    // Trie nodes are numbered from 1. Number 0 is the empty stack.
    let mut trie = Vec::<TrieNode<S>>::new();
    let mut edges = FxHashMap::<(usize, S), usize>::default();
    edges.reserve(stacks.iter().map(Vec::len).max().unwrap_or(0));
    let mut ends = Vec::with_capacity(stacks.len());
    for stack in stacks {
        let mut current = 0;
        for symbol in stack {
            let next = trie.len() + 1;
            let parent = current;
            current = *edges.entry((parent, symbol)).or_insert_with_key(|key| {
                trie.push(TrieNode {
                    symbol: key.1.clone(),
                    parent,
                    children: 0,
                    ends_stack: false,
                });
                next
            });
            if current == next && parent > 0 {
                trie[parent - 1].children += 1;
            }
        }
        if current > 0 {
            trie[current - 1].ends_stack = true;
        }
        ends.push(current);
    }

    // Give a graph node only to stack ends and to values with several children.
    let mut built: Vec<Option<StackRef<S>>> = vec![None; trie.len() + 1];
    built[0] = Some(Node::only_empty(()));
    for index in 1..built.len() {
        let node = &trie[index - 1];
        if !node.ends_stack && node.children == 1 {
            continue;
        }
        let mut values = vec![node.symbol.clone()];
        let mut below = node.parent;
        while built[below].is_none() {
            values.push(trie[below - 1].symbol.clone());
            below = trie[below - 1].parent;
        }
        let floor = built[below]
            .clone()
            .expect("the loop stops at a built node");
        let values = Segment::from_top_first(values).expect("one value at least");
        built[index] = Some(Node::segment(values, floor));
    }
    ends.into_iter()
        .map(|end| built[end].clone().expect("stack ends are built"))
        .collect()
}

/// An unweighted graph-structured stack.
pub type Gss<S> = WeightedGss<S, ()>;

/// A persistent collection of weighted stack alternatives.
///
/// Stacks are supplied and returned bottom-to-top. If several represented
/// alternatives denote the same concrete stack, their weights are joined.
pub struct WeightedGss<S, W> {
    pub(crate) root: WeightedRef<S, W>,
}

impl<S, W> Clone for WeightedGss<S, W> {
    fn clone(&self) -> Self {
        Self {
            root: self.root.clone(),
        }
    }
}

impl<S, W> Default for WeightedGss<S, W> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S, W> WeightedGss<S, W> {
    /// Construct a GSS containing no stack alternatives.
    #[must_use]
    pub fn new() -> Self {
        Self {
            root: Node::nothing(),
        }
    }

    /// Return whether this GSS contains no alternatives.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.root.is_empty()
    }

    /// Return the maximum represented stack depth.
    #[must_use]
    pub fn max_depth(&self) -> usize {
        self.root.max_depth
    }
}

impl<S, W> WeightedGss<S, W>
where
    S: Clone + Eq + Hash,
    W: Weight,
{
    fn from_region(weight: Arc<W>, stacks: StackRef<S>) -> Self {
        Self {
            root: Node::leaf(Region { weight, stacks }),
        }
    }

    fn from_positions<'a>(positions: impl IntoIterator<Item = WeightedPosition<'a, S, W>>) -> Self
    where
        S: 'a,
        W: 'a,
    {
        Self {
            root: merge(positions, &mut WeightedCache::default()),
        }
    }

    pub(crate) fn position(&self) -> WeightedPosition<'_, S, W> {
        WeightedPosition::new(&self.root)
    }

    /// Construct a GSS containing one bottom-to-top stack.
    #[must_use]
    pub fn from_stack(stack: impl IntoIterator<Item = S>, weight: W) -> Self {
        let mut values: Vec<S> = stack.into_iter().collect();
        values.reverse();
        let mut stacks = Node::only_empty(());
        if let Some(values) = Segment::from_top_first(values) {
            stacks = Node::segment(values, stacks);
        }
        Self::from_region(Arc::new(weight), stacks)
    }

    /// Construct several bottom-to-top stacks carrying one shared weight.
    #[must_use]
    pub fn from_stacks_with_weight<I, T>(stacks: I, weight: W) -> Self
    where
        I: IntoIterator<Item = T>,
        T: IntoIterator<Item = S>,
    {
        let stacks = stacks
            .into_iter()
            .map(|stack| stack.into_iter().collect())
            .collect();
        let weight = Arc::new(weight);
        let stacks = share_stacks(stacks);
        Self::from_positions(
            stacks
                .iter()
                .map(|stacks| WeightedPosition::region(&weight, stacks)),
        )
    }

    /// Construct from bottom-to-top stack and weight pairs.
    #[must_use]
    pub fn from_stacks<I, T>(entries: I) -> Self
    where
        I: IntoIterator<Item = (T, W)>,
        T: IntoIterator<Item = S>,
    {
        let (stacks, weights): (Vec<_>, Vec<_>) = entries
            .into_iter()
            .map(|(stack, weight)| (stack.into_iter().collect(), Arc::new(weight)))
            .unzip();
        let stacks = share_stacks(stacks);
        Self::from_positions(
            weights
                .iter()
                .zip(&stacks)
                .map(|(weight, stacks)| WeightedPosition::region(weight, stacks)),
        )
    }

    #[cfg(feature = "python")]
    pub(crate) fn with_stack(&self, stack: impl IntoIterator<Item = S>, weight: W) -> Self {
        self.merge(&Self::from_stack(stack, weight))
    }

    /// Return the union of the alternatives in `self` and `other`.
    ///
    /// Alternatives found on both sides have their weights joined. The cost
    /// follows the part of the two graphs that overlaps from the top.
    #[must_use]
    pub fn merge(&self, other: &Self) -> Self {
        Self::from_positions([self.position(), other.position()])
    }

    #[cfg(feature = "python")]
    pub(crate) fn merge_all(values: impl IntoIterator<Item = Self>) -> Self {
        let values: Vec<Self> = values.into_iter().collect();
        Self::from_positions(values.iter().map(Self::position))
    }

    /// Push `symbol` onto every represented stack.
    #[must_use]
    pub fn push(&self, symbol: S) -> Self {
        Self {
            root: Node::segment(Segment::One(symbol), self.root.clone()),
        }
    }

    /// Pop one value from every non-empty stack.
    ///
    /// Empty alternatives underflow and disappear.
    #[must_use]
    pub fn pop(&self) -> Self {
        self.popn(1)
    }

    /// Pop `count` values, discarding alternatives that underflow.
    #[must_use]
    pub fn popn(&self, count: usize) -> Self {
        Self {
            root: popn(self.position(), count),
        }
    }

    /// Return the unique non-empty top value.
    ///
    /// Returns `None` if there is no such value, if several top values are
    /// possible, or if an empty-stack alternative is also present.
    #[must_use]
    pub fn top(&self) -> Option<S> {
        // A fork always has another top value or the empty stack.
        self.position().first().cloned()
    }

    /// Iterate over the distinct non-empty top values in unspecified order.
    pub fn tops(&self) -> impl Iterator<Item = S> {
        let mut tops = SmallVec::<[S; 8]>::new();
        self.position().each_top(|top, _| tops.push(top.clone()));
        tops.into_iter()
    }

    /// Return whether the empty stack is represented.
    #[must_use]
    pub fn has_empty_stack(&self) -> bool {
        self.position().empty_weight().is_some()
    }

    /// Retain alternatives whose top equals `top`, without popping it.
    #[must_use]
    pub fn retain_top(&self, top: &S) -> Self {
        match self.position().below(top) {
            None => Self::new(),
            Some(_) if self.position().first().is_some() => self.clone(),
            Some(below) => Self {
                root: Node::segment(Segment::One(top.clone()), below.to_node()),
            },
        }
    }

    /// Retain only the empty-stack alternative.
    #[must_use]
    pub fn retain_empty(&self) -> Self {
        match self.position().empty_weight() {
            None => Self::new(),
            Some(weight) => Self {
                root: Node::only_empty(weight.clone()),
            },
        }
    }

    /// Retain alternatives whose top equals `top`, then pop it.
    #[must_use]
    pub fn pop_top(&self, top: &S) -> Self {
        match self.position().below(top) {
            None => Self::new(),
            Some(below) => Self {
                root: below.to_node(),
            },
        }
    }

    #[cfg(feature = "python")]
    pub(crate) fn pop_branches(&self) -> Vec<(S, Self)> {
        self.tops()
            .map(|top| {
                let remainder = self.pop_top(&top);
                (top, remainder)
            })
            .collect()
    }

    /// Iterate over the weights stored in the factored representation.
    ///
    /// Every stack has exactly one stored weight, its joined weight. One stored
    /// weight may cover many stacks, and equal weights may be yielded more than
    /// once. The order and the number of items are unspecified.
    pub fn weights(&self) -> impl Iterator<Item = &W> {
        weight_regions::Weights::new(&self.root)
    }

    /// Replace the weight of every stack, preserving stack sharing.
    ///
    /// Each stack's new weight is `transform` of its joined weight. `transform`
    /// runs once per stored weight, which may cover many stacks.
    #[must_use]
    pub fn map_weights<V>(&self, mut transform: impl FnMut(&W) -> V) -> WeightedGss<S, V>
    where
        V: Weight,
    {
        self.filter_map_weights(|weight| Some(transform(weight)))
    }

    /// Replace the weight of every stack, or remove the stack.
    ///
    /// Like [`Self::map_weights`], but stacks whose weight maps to `None` are
    /// removed.
    #[must_use]
    pub fn filter_map_weights<V>(&self, transform: impl FnMut(&W) -> Option<V>) -> WeightedGss<S, V>
    where
        V: Weight,
    {
        WeightedGss {
            root: weight_regions::filter_map(&self.root, transform),
        }
    }

    /// Join the weights of all represented alternatives.
    ///
    /// Returns `None` only when this GSS contains no alternatives.
    #[must_use]
    pub fn joined_weight(&self) -> Option<W> {
        self.weights().fold(None, |joined, weight| match joined {
            None => Some(weight.clone()),
            Some(joined) => Some(joined.join(weight)),
        })
    }

    #[cfg(feature = "python")]
    pub(crate) fn empty_weight(&self) -> Option<W> {
        self.position()
            .empty_weight()
            .map(|weight| weight.as_ref().clone())
    }

    /// Materialise each distinct bottom-to-top stack with its joined weight.
    ///
    /// Returns [`StackLimitExceeded`] when there are more than `max_stacks`
    /// stacks. That check takes constant time.
    pub fn to_stacks(&self, max_stacks: usize) -> Result<Vec<(Vec<S>, W)>, StackLimitExceeded> {
        stack_visit::check_limit(self, max_stacks)?;
        let mut stacks = Vec::with_capacity(self.root.stacks);
        stack_visit::visit(self.position(), |stack, weight| {
            stacks.push((stack.iter().rev().cloned().collect(), weight.clone()));
        });
        Ok(stacks)
    }
}

impl<S, W> fmt::Debug for WeightedGss<S, W> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WeightedGss")
            .field("is_empty", &self.is_empty())
            .field("max_depth", &self.root.max_depth)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node::Kind;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct Bits(u8);

    impl Weight for Bits {
        fn join(&self, other: &Self) -> Self {
            Self(self.0 | other.0)
        }
    }

    #[test]
    fn batched_construction_shares_common_stack_floors() {
        let refs = share_stacks(vec![vec![0_u8, 1, 2], vec![0, 1, 3]]);
        let first_floor = match &refs[0].kind {
            Kind::Segment { next, .. } => next,
            _ => panic!("non-empty stack should start with a segment"),
        };
        let second_floor = match &refs[1].kind {
            Kind::Segment { next, .. } => next,
            _ => panic!("non-empty stack should start with a segment"),
        };
        assert!(Arc::ptr_eq(first_floor, second_floor));
    }

    #[test]
    fn shared_floors_make_join_heavy_pop_collapse_immediate() {
        let gss = WeightedGss::from_stacks([
            (vec![0_u8, 1, 2], Bits(1)),
            (vec![0_u8, 1, 3], Bits(2)),
            (vec![0_u8, 1, 4], Bits(4)),
        ]);
        let popped = gss.pop();
        assert_eq!(popped.to_stacks(1).unwrap(), vec![(vec![0, 1], Bits(7))]);
        assert_eq!(popped.root.stacks, 1);
    }

    #[test]
    fn deep_weighted_common_top_prefix_is_compact_and_iterative() {
        let depth = 20_000usize;
        let mut left = Vec::with_capacity(depth);
        let mut right = Vec::with_capacity(depth);
        left.push(0_u32);
        right.push(1_u32);
        for value in 1..depth as u32 {
            left.push(value);
            right.push(value);
        }

        let gss = WeightedGss::from_stacks([(left, Bits(1)), (right, Bits(2))]);
        assert_eq!(gss.max_depth(), depth);
        assert_eq!(gss.top(), Some((depth - 1) as u32));
        assert!(matches!(gss.root.kind, Kind::Segment { .. }));

        let popped = gss.popn(depth - 1);
        let mut stacks = popped.to_stacks(2).unwrap();
        stacks.sort_by(|left, right| left.0.cmp(&right.0));
        assert_eq!(stacks, vec![(vec![0], Bits(1)), (vec![1], Bits(2))]);
    }

    #[test]
    fn separately_built_deep_weighted_prefixes_merge_iteratively() {
        let depth = 20_000usize;
        let make = |bottom: u32, weight: Bits| {
            let mut stack = Vec::with_capacity(depth);
            stack.push(bottom);
            stack.extend(1..depth as u32);
            WeightedGss::from_stacks([
                (stack.clone(), weight),
                (
                    {
                        stack[0] = bottom + 10;
                        stack
                    },
                    Bits(weight.0 << 1),
                ),
            ])
        };

        let merged = make(0, Bits(1)).merge(&make(100, Bits(4)));
        assert_eq!(merged.max_depth(), depth);
        assert_eq!(merged.top(), Some((depth - 1) as u32));
        assert_eq!(merged.popn(depth - 1).to_stacks(4).unwrap().len(), 4);
    }

    #[test]
    fn share_stacks_handle_empty_duplicate_and_prefix_stacks() {
        let gss = WeightedGss::from_stacks([
            (Vec::<u8>::new(), Bits(1)),
            (vec![0], Bits(2)),
            (vec![0, 1], Bits(4)),
            (vec![0, 1], Bits(8)),
        ]);
        let mut stacks = gss.to_stacks(3).unwrap();
        stacks.sort_by(|left, right| left.0.cmp(&right.0));
        assert_eq!(
            stacks,
            vec![
                (Vec::new(), Bits(1)),
                (vec![0], Bits(2)),
                (vec![0, 1], Bits(12)),
            ]
        );
    }

    #[test]
    fn merging_what_is_already_there_changes_nothing() {
        let deep = WeightedGss::from_stacks((0_u32..20).map(|value| {
            let stack: Vec<u32> = (0..value).chain([value % 3, value]).collect();
            (stack, Bits(1 << (value % 4)))
        }));
        let same_weight = deep.map_weights(|_| Bits(1));
        for gss in [deep, same_weight] {
            let part = WeightedGss::from_stacks(gss.to_stacks(20).unwrap().split_off(7));
            assert!(Arc::ptr_eq(&gss.merge(&part).root, &gss.root));
        }
    }

    #[test]
    fn a_retained_stack_exposes_its_linear_prefix() {
        let gss = WeightedGss::from_stacks([(vec![0_u8, 1], Bits(1)), (vec![0, 2], Bits(2))]);
        assert!(crate::linear_prefix(&gss).is_none());
        assert!(crate::linear_prefix(&gss.retain_top(&2)).is_some());
    }
}
