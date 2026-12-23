//! Borrowed positions inside a graph.
//!
//! Every read and every merge walks positions, never temporary nodes. A position
//! only points at nodes owned by the graph being read, so its [`Key`] stays
//! unique for as long as the walk lasts.

use crate::Weight;
use crate::merge::{Memo, merge};
use crate::node::{Kind, Leaf, Node, Region, StackRef, WeightedRef};
use smallvec::SmallVec;
use std::convert::Infallible;
use std::hash::Hash;
use std::sync::Arc;

/// The identity of a position: weight address, node address, values skipped.
pub(crate) type Key = [usize; 3];

/// The node type a position points into.
pub(crate) type NodeOf<S, P> = Node<S, <P as Position<S>>::Empty, <P as Position<S>>::Leaf>;

/// A place in a graph where a set of stacks starts.
///
/// A position is either at a run of values that all its stacks share, or at a
/// fork, which may hold the empty stack and has one child per top value.
pub(crate) trait Position<S>: Copy {
    type Empty: Clone;
    type Leaf: Leaf<S, Self::Empty>;
    /// Results kept for the length of one merge.
    type Cache: Default;

    fn key(&self) -> Key;
    /// The run starting here, top first. Empty at a fork.
    fn run(&self) -> &[S];
    /// Move down past `count` values of the current run.
    fn skip(self, count: usize) -> Self;
    fn empty(&self) -> Option<&Self::Empty>;
    /// The number of children here. Zero at a run.
    fn fork_len(&self) -> usize;
    fn to_node(self) -> Arc<NodeOf<S, Self>>;
    /// Whether `node` is exactly the graph starting here.
    fn is(&self, node: &Arc<NodeOf<S, Self>>) -> bool;

    fn same_empty(left: &Self::Empty, right: &Self::Empty) -> bool;
    fn join_empty(left: Self::Empty, right: &Self::Empty) -> Self::Empty;
    /// Merge positions that differ only in weight. Constant work per position.
    fn merge_aligned(set: &[Self]) -> Option<Arc<NodeOf<S, Self>>>;
    /// Merge whole graphs at once, where the layer has a way to. A merge tries
    /// this once per set, and not again while following a run, because its
    /// answer can't change there.
    fn merge_whole(set: &[Self], cache: &mut Self::Cache) -> Option<Arc<NodeOf<S, Self>>>;
    fn memo(cache: &mut Self::Cache) -> &mut Memo<NodeOf<S, Self>>;
}

/// Access to the values of a graph borrowed for `'a`.
pub(crate) trait Fork<'a, S: 'a>: Position<S> {
    /// Visit the children of a fork. Does nothing at a run.
    fn each_child(self, visit: impl FnMut(&'a S, Self));
    /// The first value of the run starting here.
    fn first(self) -> Option<&'a S>;

    /// Visit every top value, at a run or a fork, with the position below it.
    fn each_top(self, mut visit: impl FnMut(&'a S, Self)) {
        match self.first() {
            Some(top) => visit(top, self.skip(1)),
            None => self.each_child(visit),
        }
    }
}

/// A position in the unweighted layer.
pub(crate) struct StackPosition<'a, S> {
    node: &'a StackRef<S>,
    skipped: usize,
}

impl<S> Clone for StackPosition<'_, S> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<S> Copy for StackPosition<'_, S> {}

impl<'a, S> StackPosition<'a, S> {
    pub(crate) fn new(node: &'a StackRef<S>) -> Self {
        Self { node, skipped: 0 }
    }

    fn values(self) -> &'a [S] {
        match &self.node.kind {
            Kind::Segment { values, .. } => &values.as_slice()[self.skipped..],
            _ => &[],
        }
    }

    /// Whether both positions hold one stack, and it is the same one.
    fn is_same_single_stack(mut self, mut other: Self) -> bool
    where
        S: Clone + Eq + Hash,
    {
        let depth = |position: Self| position.node.max_depth - position.skipped;
        if self.node.stacks != 1 || other.node.stacks != 1 || depth(self) != depth(other) {
            return false;
        }
        while self.key() != other.key() && !self.values().is_empty() {
            let common = self.values().len().min(other.values().len());
            if self.values()[..common] != other.values()[..common] {
                return false;
            }
            self = self.skip(common);
            other = other.skip(common);
        }
        true
    }
}

impl<S: Clone + Eq + Hash> Position<S> for StackPosition<'_, S> {
    type Empty = ();
    type Leaf = Infallible;
    type Cache = Memo<NodeOf<S, Self>>;

    fn key(&self) -> Key {
        [0, Arc::as_ptr(self.node) as usize, self.skipped]
    }

    fn run(&self) -> &[S] {
        self.values()
    }

    fn skip(self, count: usize) -> Self {
        match &self.node.kind {
            Kind::Segment { next, .. } if count == self.values().len() => Self::new(next),
            _ => Self {
                node: self.node,
                skipped: self.skipped + count,
            },
        }
    }

    fn empty(&self) -> Option<&()> {
        match &self.node.kind {
            Kind::Fork { empty, .. } => empty.as_ref(),
            _ => None,
        }
    }

    fn fork_len(&self) -> usize {
        match &self.node.kind {
            Kind::Fork { children, .. } => children.len(),
            _ => 0,
        }
    }

    fn to_node(self) -> StackRef<S> {
        match &self.node.kind {
            Kind::Segment { values, next } if self.skipped > 0 => {
                let rest = values.drop_front(self.skipped);
                Node::segment(rest.expect("positions stay inside runs"), next.clone())
            }
            _ => self.node.clone(),
        }
    }

    fn is(&self, node: &StackRef<S>) -> bool {
        self.skipped == 0 && Arc::ptr_eq(self.node, node)
    }

    fn same_empty((): &(), (): &()) -> bool {
        true
    }

    fn join_empty((): (), (): &()) {}

    fn merge_aligned(_: &[Self]) -> Option<StackRef<S>> {
        None
    }

    fn merge_whole(_: &[Self], _: &mut Self::Cache) -> Option<StackRef<S>> {
        None
    }

    fn memo(cache: &mut Self::Cache) -> &mut Memo<NodeOf<S, Self>> {
        cache
    }
}

impl<'a, S: Clone + Eq + Hash> Fork<'a, S> for StackPosition<'a, S> {
    fn first(self) -> Option<&'a S> {
        self.values().first()
    }

    fn each_child(self, mut visit: impl FnMut(&'a S, Self)) {
        if let Kind::Fork { children, .. } = &self.node.kind {
            for (top, child) in children.iter() {
                visit(top, Self::new(child));
            }
        }
    }
}

/// A position in the weighted layer.
pub(crate) enum WeightedPosition<'a, S, W> {
    Node {
        node: &'a WeightedRef<S, W>,
        skipped: usize,
    },
    /// Inside a region, where one weight covers everything below.
    Region {
        /// The region's own node, while still at its start.
        node: Option<&'a WeightedRef<S, W>>,
        weight: &'a Arc<W>,
        stacks: StackPosition<'a, S>,
    },
}

impl<S, W> Clone for WeightedPosition<'_, S, W> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<S, W> Copy for WeightedPosition<'_, S, W> {}

impl<'a, S, W> WeightedPosition<'a, S, W> {
    pub(crate) fn new(node: &'a WeightedRef<S, W>) -> Self {
        match &node.kind {
            Kind::Leaf(Region { weight, stacks }) => Self::Region {
                node: Some(node),
                weight,
                stacks: StackPosition::new(stacks),
            },
            _ => Self::Node { node, skipped: 0 },
        }
    }

    pub(crate) fn region(weight: &'a Arc<W>, stacks: &'a StackRef<S>) -> Self {
        Self::within(weight, StackPosition::new(stacks))
    }

    fn within(weight: &'a Arc<W>, stacks: StackPosition<'a, S>) -> Self {
        Self::Region {
            node: None,
            weight,
            stacks,
        }
    }

    pub(crate) fn values(self) -> &'a [S] {
        match self {
            Self::Region { stacks, .. } => stacks.values(),
            Self::Node { node, skipped } => match &node.kind {
                Kind::Segment { values, .. } => &values.as_slice()[skipped..],
                _ => &[],
            },
        }
    }

    pub(crate) fn empty_weight(self) -> Option<&'a Arc<W>> {
        match self {
            Self::Region { weight, stacks, .. } => match &stacks.node.kind {
                Kind::Fork {
                    empty: Some(()), ..
                } => Some(weight),
                _ => None,
            },
            Self::Node { node, .. } => match &node.kind {
                Kind::Fork { empty, .. } => empty.as_ref(),
                _ => None,
            },
        }
    }
}

impl<'a, S: Clone + Eq + Hash, W: Weight> WeightedPosition<'a, S, W> {
    /// The stacks topped by `top`, with that value removed.
    pub(crate) fn below(self, top: &S) -> Option<Self> {
        if let Some(first) = self.values().first() {
            return (first == top).then(|| self.skip(1));
        }
        match self {
            Self::Region { weight, stacks, .. } => match &stacks.node.kind {
                Kind::Fork { children, .. } => {
                    children.get(top).map(|child| Self::region(weight, child))
                }
                _ => None,
            },
            Self::Node { node, .. } => match &node.kind {
                Kind::Fork { children, .. } => children.get(top).map(Self::new),
                _ => None,
            },
        }
    }
}

/// Work shared by the merges at both layers.
pub(crate) struct WeightedCache<S, W> {
    weighted: Memo<Node<S, Arc<W>, Region<S, W>>>,
    stacks: Memo<Node<S, (), Infallible>>,
}

impl<S, W> Default for WeightedCache<S, W> {
    fn default() -> Self {
        Self {
            weighted: Memo::default(),
            stacks: Memo::default(),
        }
    }
}

fn same_weight<W: PartialEq>(left: &Arc<W>, right: &Arc<W>) -> bool {
    Arc::ptr_eq(left, right) || left == right
}

fn join_weights<W: Weight>(left: Arc<W>, right: &Arc<W>) -> Arc<W> {
    if same_weight(&left, right) {
        left
    } else {
        Arc::new(left.join(right))
    }
}

type RegionPosition<'a, S, W> = (&'a Arc<W>, StackPosition<'a, S>);

/// The weights and stacks of a set that lies wholly inside regions.
fn regions<'a, S, W>(
    set: &[WeightedPosition<'a, S, W>],
) -> Option<SmallVec<[RegionPosition<'a, S, W>; 2]>> {
    set.iter()
        .map(|position| match *position {
            WeightedPosition::Region { weight, stacks, .. } => Some((weight, stacks)),
            WeightedPosition::Node { .. } => None,
        })
        .collect()
}

/// Join the weights of regions that hold the same stacks.
fn join_over<S: Clone + Eq + Hash, W: Weight>(
    regions: &[RegionPosition<'_, S, W>],
) -> WeightedRef<S, W> {
    let (first, stacks) = regions[0];
    let weight = regions[1..]
        .iter()
        .fold(first.clone(), |joined, (weight, _)| {
            join_weights(joined, weight)
        });
    Node::leaf(Region {
        weight,
        stacks: stacks.to_node(),
    })
}

impl<S: Clone + Eq + Hash, W: Weight> Position<S> for WeightedPosition<'_, S, W> {
    type Empty = Arc<W>;
    type Leaf = Region<S, W>;
    type Cache = WeightedCache<S, W>;

    fn key(&self) -> Key {
        match self {
            Self::Region { weight, stacks, .. } => {
                let [_, node, skipped] = stacks.key();
                [Arc::as_ptr(weight) as usize, node, skipped]
            }
            Self::Node { node, skipped } => [0, Arc::as_ptr(node) as usize, *skipped],
        }
    }

    fn run(&self) -> &[S] {
        self.values()
    }

    fn skip(self, count: usize) -> Self {
        if count == 0 {
            return self;
        }
        match self {
            Self::Region { weight, stacks, .. } => Self::within(weight, stacks.skip(count)),
            Self::Node { node, skipped } => match &node.kind {
                Kind::Segment { next, .. } if count == self.values().len() => Self::new(next),
                _ => Self::Node {
                    node,
                    skipped: skipped + count,
                },
            },
        }
    }

    fn empty(&self) -> Option<&Arc<W>> {
        self.empty_weight()
    }

    fn fork_len(&self) -> usize {
        match self {
            Self::Region { stacks, .. } => stacks.fork_len(),
            Self::Node { node, .. } => match &node.kind {
                Kind::Fork { children, .. } => children.len(),
                _ => 0,
            },
        }
    }

    fn to_node(self) -> WeightedRef<S, W> {
        match self {
            Self::Region {
                node: Some(node), ..
            } => node.clone(),
            Self::Region { weight, stacks, .. } => Node::leaf(Region {
                weight: weight.clone(),
                stacks: stacks.to_node(),
            }),
            Self::Node { node, skipped } => match &node.kind {
                Kind::Segment { values, next } if skipped > 0 => {
                    let rest = values.drop_front(skipped);
                    Node::segment(rest.expect("positions stay inside runs"), next.clone())
                }
                _ => node.clone(),
            },
        }
    }

    fn is(&self, other: &WeightedRef<S, W>) -> bool {
        match self {
            Self::Region { weight, stacks, .. } => match &other.kind {
                Kind::Leaf(region) => {
                    Arc::ptr_eq(weight, &region.weight) && stacks.is(&region.stacks)
                }
                _ => false,
            },
            Self::Node { node, skipped } => *skipped == 0 && Arc::ptr_eq(node, other),
        }
    }

    fn same_empty(left: &Arc<W>, right: &Arc<W>) -> bool {
        Arc::ptr_eq(left, right)
    }

    fn join_empty(left: Arc<W>, right: &Arc<W>) -> Arc<W> {
        join_weights(left, right)
    }

    fn merge_aligned(set: &[Self]) -> Option<WeightedRef<S, W>> {
        let regions = regions(set)?;
        let (_, first) = regions[0];
        let aligned = regions.iter().all(|(_, other)| other.key() == first.key());
        aligned.then(|| join_over(&regions))
    }

    /// Regions with one stack in common join their weights. Regions with one
    /// weight in common merge their stacks.
    fn merge_whole(set: &[Self], cache: &mut Self::Cache) -> Option<WeightedRef<S, W>> {
        let regions = regions(set)?;
        let (weight, first) = regions[0];
        let others = &regions[1..];
        if others
            .iter()
            .all(|(_, stacks)| first.is_same_single_stack(*stacks))
        {
            return Some(join_over(&regions));
        }
        if !others.iter().all(|(other, _)| same_weight(other, weight)) {
            return None;
        }
        let stacks = merge(regions.iter().map(|(_, stacks)| *stacks), &mut cache.stacks);
        let unchanged = regions.iter().position(|(_, old)| old.is(&stacks));
        Some(match unchanged {
            Some(index) => set[index].to_node(),
            None => Node::leaf(Region {
                weight: weight.clone(),
                stacks,
            }),
        })
    }

    fn memo(cache: &mut Self::Cache) -> &mut Memo<NodeOf<S, Self>> {
        &mut cache.weighted
    }
}

impl<'a, S: Clone + Eq + Hash, W: Weight> Fork<'a, S> for WeightedPosition<'a, S, W> {
    fn first(self) -> Option<&'a S> {
        self.values().first()
    }

    fn each_child(self, mut visit: impl FnMut(&'a S, Self)) {
        match self {
            Self::Region { weight, stacks, .. } => {
                stacks.each_child(|top, child| visit(top, Self::within(weight, child)));
            }
            Self::Node { node, .. } => {
                if let Kind::Fork { children, .. } = &node.kind {
                    for (top, child) in children.iter() {
                        visit(top, Self::new(child));
                    }
                }
            }
        }
    }
}
