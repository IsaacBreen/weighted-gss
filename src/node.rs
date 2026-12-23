//! The immutable graph behind a GSS.
//!
//! There are two layers. A [`StackNode`] is a set of stacks. A [`WeightedNode`]
//! maps stacks to weights, and its leaves are [`Region`]s: one weight over one
//! set of stacks. Both layers read stacks from the top down.
//!
//! Every fork has exactly one child per top value, so each stack is spelt by
//! exactly one path. That makes `stacks` an exact count and gives every stack
//! exactly one stored weight. The constructors below also keep these forms:
//!
//! - a graph with no stacks is a fork with no children and no empty stack;
//! - a fork with one child and no empty stack is stored as a segment;
//! - a weighted segment never sits directly above a region.

use crate::segment::Segment;
use crate::small_map::SmallMap;
use std::convert::Infallible;
use std::hash::Hash;
use std::mem;
use std::sync::Arc;

pub(crate) struct Node<S, E, L> {
    pub(crate) kind: Kind<S, E, L>,
    /// The number of distinct stacks, saturating.
    pub(crate) stacks: usize,
    pub(crate) max_depth: usize,
}

pub(crate) enum Kind<S, E, L> {
    Fork {
        /// Present when the empty stack is represented here.
        empty: Option<E>,
        children: SmallMap<S, Arc<Node<S, E, L>>>,
    },
    Segment {
        values: Segment<S>,
        next: Arc<Node<S, E, L>>,
    },
    Leaf(L),
}

pub(crate) type StackNode<S> = Node<S, (), Infallible>;
pub(crate) type StackRef<S> = Arc<StackNode<S>>;
pub(crate) type WeightedNode<S, W> = Node<S, Arc<W>, Region<S, W>>;
pub(crate) type WeightedRef<S, W> = Arc<WeightedNode<S, W>>;

/// One weight carried by a whole set of stacks.
pub(crate) struct Region<S, W> {
    pub(crate) weight: Arc<W>,
    pub(crate) stacks: StackRef<S>,
}

/// What a layer needs from its leaves to keep the canonical forms.
pub(crate) trait Leaf<S, E>: Sized {
    fn size(&self) -> (usize, usize);
    fn push(&self, values: Segment<S>) -> Self;
    /// Represent the empty stack alone, or give `empty` back.
    fn from_empty(empty: E) -> Result<Self, E>;
}

impl<S> Leaf<S, ()> for Infallible {
    fn size(&self) -> (usize, usize) {
        match *self {}
    }

    fn push(&self, _: Segment<S>) -> Self {
        match *self {}
    }

    fn from_empty((): ()) -> Result<Self, ()> {
        Err(())
    }
}

impl<S, W> Leaf<S, Arc<W>> for Region<S, W> {
    fn size(&self) -> (usize, usize) {
        (self.stacks.stacks, self.stacks.max_depth)
    }

    fn push(&self, values: Segment<S>) -> Self {
        Self {
            weight: self.weight.clone(),
            stacks: Node::segment(values, self.stacks.clone()),
        }
    }

    fn from_empty(weight: Arc<W>) -> Result<Self, Arc<W>> {
        Ok(Self {
            weight,
            stacks: Node::only_empty(()),
        })
    }
}

impl<S, E, L> Node<S, E, L> {
    const NOTHING: Kind<S, E, L> = Kind::Fork {
        empty: None,
        children: SmallMap::new(),
    };

    pub(crate) fn is_empty(&self) -> bool {
        self.stacks == 0
    }

    /// The graph with no stacks.
    pub(crate) fn nothing() -> Arc<Self> {
        Arc::new(Self {
            kind: Self::NOTHING,
            stacks: 0,
            max_depth: 0,
        })
    }
}

impl<S, E, L: Leaf<S, E>> Node<S, E, L> {
    /// The graph holding only the empty stack.
    pub(crate) fn only_empty(empty: E) -> Arc<Self> {
        match L::from_empty(empty) {
            Ok(leaf) => Self::leaf(leaf),
            Err(empty) => Arc::new(Self {
                kind: Kind::Fork {
                    empty: Some(empty),
                    children: SmallMap::new(),
                },
                stacks: 1,
                max_depth: 0,
            }),
        }
    }

    pub(crate) fn leaf(leaf: L) -> Arc<Self> {
        let (stacks, max_depth) = leaf.size();
        if stacks == 0 {
            return Self::nothing();
        }
        Arc::new(Self {
            kind: Kind::Leaf(leaf),
            stacks,
            max_depth,
        })
    }

    /// Put `values` on top of every stack in `next`.
    pub(crate) fn segment(values: Segment<S>, next: Arc<Self>) -> Arc<Self> {
        if next.is_empty() {
            return next;
        }
        if let Kind::Leaf(leaf) = &next.kind {
            return Self::leaf(leaf.push(values));
        }
        Arc::new(Self {
            stacks: next.stacks,
            max_depth: next.max_depth + values.as_slice().len(),
            kind: Kind::Segment { values, next },
        })
    }

    /// Combine an optional empty stack with non-empty graphs keyed by top value.
    pub(crate) fn fork(empty: Option<E>, children: SmallMap<S, Arc<Self>>) -> Arc<Self>
    where
        S: Clone + Eq + Hash,
    {
        debug_assert!(children.values().all(|child| !child.is_empty()));
        match (empty, children.len()) {
            (None, 0) => Self::nothing(),
            (Some(empty), 0) => Self::only_empty(empty),
            (None, 1) => {
                let mut entries = children.into_entries();
                let (top, child) = entries.pop().expect("one child");
                Self::segment(Segment::One(top), child)
            }
            (empty, _) => Arc::new(Self {
                stacks: children
                    .values()
                    .fold(usize::from(empty.is_some()), |sum, child| {
                        sum.saturating_add(child.stacks)
                    }),
                max_depth: 1 + children.values().map(|c| c.max_depth).max().unwrap_or(0),
                kind: Kind::Fork { empty, children },
            }),
        }
    }
}

impl<S, E, L> Node<S, E, L> {
    /// Whether dropping this node would drop another node.
    fn owns_a_child(&self) -> bool {
        let last_owner = |child: &Arc<Self>| Arc::strong_count(child) == 1;
        match &self.kind {
            Kind::Fork { children, .. } => children.values().any(last_owner),
            Kind::Segment { next, .. } => last_owner(next),
            Kind::Leaf(_) => false,
        }
    }

    fn release_children(&mut self, released: &mut Vec<Arc<Self>>) {
        match mem::replace(&mut self.kind, Self::NOTHING) {
            Kind::Fork { children, .. } => {
                released.extend(children.into_entries().into_iter().map(|(_, child)| child));
            }
            Kind::Segment { next, .. } => released.push(next),
            Kind::Leaf(_) => {}
        }
    }
}

/// Graphs can be as deep as the input, so they are freed with a loop.
impl<S, E, L> Drop for Node<S, E, L> {
    #[inline]
    fn drop(&mut self) {
        if !self.owns_a_child() {
            return;
        }
        let mut released = Vec::new();
        self.release_children(&mut released);
        while let Some(node) = released.pop() {
            if let Some(mut node) = Arc::into_inner(node) {
                if node.owns_a_child() {
                    node.release_children(&mut released);
                }
            }
        }
    }
}
