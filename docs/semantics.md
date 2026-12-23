# Semantics and invariants

## Weighted alternatives

A `WeightedGss<S, W>` represents a finite mapping from concrete stacks to weights. Stacks are ordered bottom-to-top.

Building, merging and popping can produce the same stack more than once. Its weight is then the join of all the weights it was given:

```text
meaning(gss, stack) = join(weights given to that stack)
```

This join happens inside the operation that makes the stacks coincide, so every stack has exactly one stored weight at all times.

## Weight laws

Weights implement ordinary equality. Equal weights may be factored over one shared stack language.

`Weight::join` must be:

- associative: `(a ⋁ b) ⋁ c = a ⋁ (b ⋁ c)`;
- commutative: `a ⋁ b = b ⋁ a`;
- idempotent: `a ⋁ a = a`.

Set union, bitwise OR, minimum, and maximum are typical joins. Integer addition is generally not valid because it is not idempotent.

## Stored weights

One stored weight may cover many stacks that share structure. Equal weights may
also be stored more than once. So `weights()` does not yield one item per stack,
and its order and item count are unspecified.

`map_weights(f)` gives each stack the weight `f(w)`, where `w` is its joined
weight. `filter_map_weights(f)` does the same and removes the stacks for which `f`
returns `None`. Both call `f` once per stored weight and keep the graph sharing.
`f` does not need to preserve joins.

There is no mutable weight iterator. A `WeightedGss` is persistent, and one stored
weight may be shared by many stacks and graph parents.

## Empty GSS and empty stack

These are different:

- `WeightedGss::new()` contains no alternatives;
- `WeightedGss::from_stack([], weight)` contains one alternative: the empty stack.

`is_empty()` tests the first condition. `has_empty_stack()` tests the second. `retain_empty()` selects only that empty-stack alternative.

## Stack operations

`push(x)` appends `x` to every represented stack.

`pop()` removes one top value from every non-empty stack. Empty alternatives underflow and disappear.

`popn(n)` removes exactly `n` values. Stacks shorter than `n` disappear, stacks of length `n` become empty, and `popn(0)` is an identity operation.

When operations make two stacks coincide, their weights are joined.

## Top selection

`top()` returns a value only when there is exactly one distinct non-empty top value and no empty-stack alternative.

`tops()` iterates over each distinct non-empty top value once. Its order is unspecified.

`retain_top(x)` keeps stacks topped by `x` without popping. `pop_top(x)` keeps the same alternatives and removes `x`.

## Observations

`joined_weight()` joins the weights of every represented alternative and returns `None` only for an empty GSS.

`to_stacks(max_stacks)` returns canonical bottom-to-top stacks with coincident weights joined. The bound is the number of distinct concrete stacks in the result. Exceeding it returns the opaque `StackLimitExceeded`; materialisation never silently truncates. The check takes constant time.

`for_each_stack_top_first(gss, max_stacks, visit)` uses the same semantic bound while presenting each stack as a borrowed top-first slice.

## Persistence

Operations return new values and retain immutable sharing where possible. Existing values remain usable.

`WeightedGss` deliberately does not implement equality or hashing. Two values with the same stacks and weights can have different graphs.

## Cost of merging

Each fork in the graph has one child per top value. This is what keeps weights exact, limit checks constant-time and `popn` proportional to the graph.

`merge` keeps it true by combining children with the same top value, down to the point where the two graphs stop overlapping. The cost follows the overlapping part of the graphs, and does not depend on the number of stacks.

Some languages have no small graph of this form. An example is every stack of up to `2k` values whose `k`-th value from the bottom is fixed. Building that one by repeated merging takes time and memory exponential in `k`.

## Linear-prefix fast path

`linear_prefix(gss)` exposes a mutable `LinearPrefix` only when the representation has one homogeneous weight and a directly accessible linear top prefix. Its hidden floor may remain branched. Converting the view back into a `WeightedGss` preserves that unchanged floor.

The public API does not expose graph paths, representation IDs, structural profiling, parser stack effects, or canonical stack-language machinery.
