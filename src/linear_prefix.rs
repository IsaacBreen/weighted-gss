use crate::Weight;
use crate::gss::WeightedGss;
use crate::node::{Kind, Node, Region, StackRef};
use crate::segment::Segment;
use smallvec::SmallVec;
use std::hash::Hash;
use std::sync::Arc;

/// Try to expose a mutable linear top prefix over an unchanged hidden floor.
///
/// Returns `None` when the current representation does not have one homogeneous
/// weight and a directly accessible linear prefix.
#[must_use]
pub fn linear_prefix<S, W>(gss: &WeightedGss<S, W>) -> Option<LinearPrefix<S, W>>
where
    S: Clone + Eq + Hash,
    W: Weight,
{
    LinearPrefix::from_gss(gss)
}

/// Mutable view of a linear top prefix over an unchanged hidden floor.
///
/// The hidden floor may still be branched. Use [`Self::floor_is_empty`] to test
/// whether the prefix represents one complete concrete stack.
#[derive(Clone)]
pub struct LinearPrefix<S, W> {
    values: Option<Segment<S>>,
    next: StackRef<S>,
    weight: Arc<W>,
    pending: SmallVec<[S; 2]>,
}

impl<S, W> LinearPrefix<S, W>
where
    S: Clone + Eq + Hash,
    W: Weight,
{
    pub(crate) fn from_gss(gss: &WeightedGss<S, W>) -> Option<Self> {
        let Kind::Leaf(Region { weight, stacks }) = &gss.root.kind else {
            return None;
        };
        let Kind::Segment { values, next } = &stacks.kind else {
            return None;
        };
        Some(Self {
            values: Some(values.clone()),
            next: next.clone(),
            weight: weight.clone(),
            pending: SmallVec::new(),
        })
    }

    /// Return the number of values in the accessible linear prefix.
    #[must_use]
    pub fn len(&self) -> usize {
        let current = self
            .values
            .as_ref()
            .map_or(0, |values| values.as_slice().len());
        self.pending
            .len()
            .saturating_add(current)
            .saturating_add(segment_chain_len(&self.next))
    }

    /// Return whether the accessible prefix is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Return a visible value by depth from the top.
    #[must_use]
    pub fn get(&self, mut depth_from_top: usize) -> Option<&S> {
        if depth_from_top < self.pending.len() {
            return self.pending.iter().rev().nth(depth_from_top);
        }
        depth_from_top -= self.pending.len();

        if let Some(values) = &self.values {
            if depth_from_top < values.as_slice().len() {
                return values.as_slice().get(depth_from_top);
            }
            depth_from_top -= values.as_slice().len();
        }

        let mut next = &self.next;
        loop {
            match &next.kind {
                Kind::Segment {
                    values,
                    next: following,
                } => {
                    if depth_from_top < values.as_slice().len() {
                        return values.as_slice().get(depth_from_top);
                    }
                    depth_from_top -= values.as_slice().len();
                    next = following;
                }
                _ => return None,
            }
        }
    }

    /// Return whether the hidden floor is exactly the empty stack.
    #[must_use]
    pub fn floor_is_empty(&self) -> bool {
        let floor = segment_chain_floor(&self.next);
        matches!(&floor.kind, Kind::Fork { empty: Some(()), children } if children.len() == 0)
    }

    /// Push one value onto the prefix.
    pub fn push(&mut self, value: S) {
        self.pending.push(value);
    }

    /// Pop values from the prefix and return the number that reached its floor.
    pub fn popn(&mut self, mut count: usize) -> usize {
        while count > 0 && !self.pending.is_empty() {
            self.pending.pop();
            count -= 1;
        }

        while count > 0 {
            let Some(values) = self.values.take() else {
                break;
            };
            if count < values.as_slice().len() {
                self.values = values.drop_front(count);
                return 0;
            }
            count -= values.as_slice().len();
            match &self.next.kind {
                Kind::Segment { values, next } => {
                    self.values = Some(values.clone());
                    self.next = next.clone();
                }
                _ => {
                    self.values = None;
                    break;
                }
            }
        }
        count
    }

    /// Convert the view back into a weighted GSS.
    #[must_use]
    pub fn into_gss(self) -> WeightedGss<S, W> {
        let mut pending = self.pending.into_vec();
        pending.reverse();
        let mut stacks = self.next;
        for values in [self.values, Segment::from_top_first(pending)]
            .into_iter()
            .flatten()
        {
            stacks = Node::segment(values, stacks);
        }
        WeightedGss {
            root: Node::leaf(Region {
                weight: self.weight,
                stacks,
            }),
        }
    }
}

fn segment_chain_len<S>(mut node: &StackRef<S>) -> usize {
    let mut len = 0usize;
    while let Kind::Segment { values, next } = &node.kind {
        len = len.saturating_add(values.as_slice().len());
        node = next;
    }
    len
}

fn segment_chain_floor<S>(mut node: &StackRef<S>) -> &StackRef<S> {
    while let Kind::Segment { next, .. } = &node.kind {
        node = next;
    }
    node
}
