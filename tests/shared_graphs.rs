//! Graphs whose number or depth of stacks rules out touching each one.
//!
//! These tests finish quickly only if the work follows the size of the graph.

mod support;

use support::Bits;
use weighted_gss::{Gss, WeightedGss, for_each_stack_top_first, linear_prefix};

const DEEP: u32 = 200_000;

/// `2^levels` stacks above `bottom`, all sharing one node per level.
fn binary(bottom: u32, weight: Bits, levels: usize) -> WeightedGss<u32, Bits> {
    (0..levels).fold(WeightedGss::from_stack([bottom], weight), |gss, _| {
        gss.push(1).merge(&gss.push(2))
    })
}

fn sorted(gss: &WeightedGss<u32, Bits>) -> Vec<(Vec<u32>, Bits)> {
    let mut stacks = gss.to_stacks(100).unwrap();
    stacks.sort();
    stacks
}

#[test]
fn popn_follows_shared_nodes_once() {
    let one_weight = binary(7, Bits(1), 300);
    assert_eq!(sorted(&one_weight.popn(300)), [(vec![7], Bits(1))]);
    assert!(one_weight.popn(302).is_empty());

    let two_weights = binary(7, Bits(1), 300).merge(&binary(8, Bits(2), 300));
    assert_eq!(
        sorted(&two_weights.popn(300)),
        [(vec![7], Bits(1)), (vec![8], Bits(2))]
    );
    assert_eq!(two_weights.max_depth(), 301);
}

#[test]
fn merging_shared_graphs_joins_every_stack() {
    let merged = binary(7, Bits(1), 300).merge(&binary(7, Bits(2), 300));
    assert_eq!(merged.joined_weight(), Some(Bits(3)));
    assert!(merged.weights().all(|weight| *weight == Bits(3)));
    assert_eq!(sorted(&merged.popn(300)), [(vec![7], Bits(3))]);
}

#[test]
fn limits_reject_shared_graphs_without_walking_them() {
    let gss = binary(7, Bits(1), 300).merge(&binary(8, Bits(2), 300));
    assert!(gss.to_stacks(1_000_000).is_err());
    let visited = for_each_stack_top_first(&gss, 1_000_000, |_, _| panic!("over the limit"));
    assert!(visited.is_err());
}

#[test]
fn weight_transforms_follow_shared_nodes_once() {
    let gss = binary(7, Bits(1), 300).merge(&binary(8, Bits(2), 300));
    let mut calls = 0;
    let kept = gss.filter_map_weights(|weight| {
        calls += 1;
        (*weight == Bits(2)).then_some(Bits(4))
    });
    assert!(calls <= 1_000);
    assert_eq!(sorted(&kept.popn(300)), [(vec![8], Bits(4))]);
}

#[test]
fn deep_linear_stacks_are_handled_iteratively() {
    let build = |bottom: u32, weight: Bits| {
        (0..DEEP).fold(WeightedGss::from_stack([bottom], weight), |gss, value| {
            gss.push(value)
        })
    };
    let merged = build(1, Bits(1)).merge(&build(2, Bits(2)));
    assert_eq!(merged.max_depth(), DEEP as usize + 1);
    assert_eq!(
        sorted(&merged.popn(DEEP as usize)),
        [(vec![1], Bits(1)), (vec![2], Bits(2))]
    );
    let mut depths = Vec::new();
    for_each_stack_top_first(&merged, 2, |stack, _| depths.push(stack.len())).unwrap();
    assert_eq!(depths, [DEEP as usize + 1; 2]);

    let prefix = linear_prefix(&build(1, Bits(1))).unwrap();
    assert_eq!(prefix.len(), DEEP as usize + 1);
    assert!(prefix.floor_is_empty());
}

#[test]
fn deep_forked_stacks_are_handled_iteratively() {
    // Every level adds a stack with another weight, so every level is a fork.
    let build = |value: u32| {
        (0..DEEP).fold(WeightedGss::new(), |gss, level| {
            let weight = Bits(1 << (level % 7));
            gss.push(value).merge(&WeightedGss::from_stack([9], weight))
        })
    };
    let left = build(1);
    let merged = left.merge(&build(1)).merge(&build(2));
    assert_eq!(merged.max_depth(), DEEP as usize);
    assert_eq!(merged.joined_weight(), Some(Bits(127)));
    assert_eq!(merged.weights().count(), 2 * DEEP as usize - 1);

    let mapped = left.map_weights(|weight| Bits(weight.0 << 7));
    assert_eq!(mapped.joined_weight(), Some(Bits(127 << 7)));
    assert_eq!(
        sorted(&left.popn(DEEP as usize - 1)),
        [(vec![], Bits(2)), (vec![9], Bits(1))]
    );
}

#[test]
fn deep_unweighted_forks_are_handled_iteratively() {
    let build = |value: u32| {
        (0..DEEP).fold(Gss::new(), |gss, _| {
            gss.push(value).merge(&Gss::from_stack([9], ()))
        })
    };
    let merged = build(1).merge(&build(1)).merge(&build(2));
    assert_eq!(merged.max_depth(), DEEP as usize);
    assert!(merged.to_stacks(DEEP as usize).is_err());
}
