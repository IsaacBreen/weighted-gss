use crate::Weight;
use crate::gss::WeightedGss;
use crate::position::{Fork, Position, WeightedPosition};
use smallvec::{SmallVec, smallvec};
use std::fmt;
use std::hash::Hash;

/// Error returned when a bounded operation would materialise too many stacks.
///
/// The error is intentionally opaque: the caller already supplied the limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StackLimitExceeded(());

impl fmt::Display for StackLimitExceeded {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("the weighted GSS exceeds the configured distinct-stack limit")
    }
}

impl std::error::Error for StackLimitExceeded {}

/// Visit each distinct stack once, top first, with its joined weight.
///
/// Returns [`StackLimitExceeded`] without calling `visit` when there are more
/// than `max_stacks` stacks. That check takes constant time.
pub fn for_each_stack_top_first<S, W>(
    gss: &WeightedGss<S, W>,
    max_stacks: usize,
    visit: impl FnMut(&[S], &W),
) -> Result<(), StackLimitExceeded>
where
    S: Clone + Eq + Hash,
    W: Weight,
{
    check_limit(gss, max_stacks)?;
    self::visit(gss.position(), visit);
    Ok(())
}

pub(crate) fn check_limit<S, W>(
    gss: &WeightedGss<S, W>,
    max_stacks: usize,
) -> Result<(), StackLimitExceeded> {
    if gss.root.stacks > max_stacks {
        return Err(StackLimitExceeded(()));
    }
    Ok(())
}

pub(crate) fn visit<S, W>(start: WeightedPosition<'_, S, W>, mut visit: impl FnMut(&[S], &W))
where
    S: Clone + Eq + Hash,
    W: Weight,
{
    let mut stack = SmallVec::<[S; 16]>::new();
    // Where to continue: the values to keep, the next value, and what follows.
    let mut work: SmallVec<[_; 4]> = smallvec![(0, None::<&S>, start)];
    while let Some((kept, top, mut position)) = work.pop() {
        stack.truncate(kept);
        stack.extend(top.cloned());
        while !position.values().is_empty() {
            let run = position.values();
            stack.extend(run.iter().cloned());
            position = position.skip(run.len());
        }
        if let Some(weight) = position.empty_weight() {
            visit(&stack, weight);
        }
        position.each_child(|top, child| work.push((stack.len(), Some(top), child)));
    }
}
