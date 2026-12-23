use crate::node::{Kind, Node, Region, WeightedNode, WeightedRef};
use crate::small_map::SmallMap;
use rustc_hash::{FxHashMap, FxHashSet};
use smallvec::{SmallVec, smallvec};
use std::hash::Hash;
use std::sync::Arc;

/// Iterates over stored weights, visiting each shared node once.
pub(crate) struct Weights<'a, S, W> {
    work: SmallVec<[&'a WeightedRef<S, W>; 8]>,
    seen: FxHashSet<*const WeightedNode<S, W>>,
}

impl<'a, S, W> Weights<'a, S, W> {
    pub(crate) fn new(root: &'a WeightedRef<S, W>) -> Self {
        Self {
            work: smallvec![root],
            seen: FxHashSet::default(),
        }
    }
}

impl<'a, S, W> Iterator for Weights<'a, S, W> {
    type Item = &'a W;

    fn next(&mut self) -> Option<&'a W> {
        while let Some(node) = self.work.pop() {
            // A node with one owner can only be reached once.
            if Arc::strong_count(node) > 1 && !self.seen.insert(Arc::as_ptr(node)) {
                continue;
            }
            match &node.kind {
                Kind::Leaf(region) => return Some(&region.weight),
                Kind::Segment { next, .. } => self.work.push(next),
                Kind::Fork { empty, children } => {
                    self.work.extend(children.values());
                    if let Some(weight) = empty {
                        return Some(weight);
                    }
                }
            }
        }
        None
    }
}

/// Rebuild the weighted layer, applying `transform` once to each stored weight.
pub(crate) fn filter_map<S, W, V>(
    root: &WeightedRef<S, W>,
    mut transform: impl FnMut(&W) -> Option<V>,
) -> WeightedRef<S, V>
where
    S: Clone + Eq + Hash,
{
    let mut weights = FxHashMap::<*const W, Option<Arc<V>>>::default();
    let mut map_weight = |weight: &Arc<W>| {
        weights
            .entry(Arc::as_ptr(weight))
            .or_insert_with(|| transform(weight).map(Arc::new))
            .clone()
    };
    let mut done = FxHashMap::<*const WeightedNode<S, W>, WeightedRef<S, V>>::default();
    // Nodes come back a second time once everything below them is done.
    let mut work = vec![(root, false)];
    while let Some((node, ready)) = work.pop() {
        if done.contains_key(&Arc::as_ptr(node)) {
            continue;
        }
        let mapped = match &node.kind {
            Kind::Leaf(region) => match map_weight(&region.weight) {
                Some(weight) => Node::leaf(Region {
                    weight,
                    stacks: region.stacks.clone(),
                }),
                None => Node::nothing(),
            },
            Kind::Segment { next, .. } if !ready => {
                work.extend([(node, true), (next, false)]);
                continue;
            }
            Kind::Fork { children, .. } if !ready => {
                work.push((node, true));
                work.extend(children.values().map(|child| (child, false)));
                continue;
            }
            Kind::Segment { values, next } => {
                Node::segment(values.clone(), done[&Arc::as_ptr(next)].clone())
            }
            Kind::Fork { empty, children } => {
                let mut kept = SmallMap::with_capacity(children.len());
                for (top, child) in children.iter() {
                    let child = &done[&Arc::as_ptr(child)];
                    if !child.is_empty() {
                        kept.push(top.clone(), child.clone());
                    }
                }
                Node::fork(empty.as_ref().and_then(&mut map_weight), kept)
            }
        };
        done.insert(Arc::as_ptr(node), mapped);
    }
    done[&Arc::as_ptr(root)].clone()
}
