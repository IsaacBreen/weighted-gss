use std::sync::Arc;

/// A non-empty run of stack values, stored top first.
#[derive(Clone)]
pub(crate) enum Segment<S> {
    One(S),
    Many { values: Arc<[S]>, start: usize },
}

impl<S> Segment<S> {
    /// Returns `None` when there are no values.
    pub(crate) fn from_top_first(mut values: Vec<S>) -> Option<Self> {
        match values.len() {
            0 => None,
            1 => values.pop().map(Self::One),
            _ => Some(Self::Many {
                values: values.into(),
                start: 0,
            }),
        }
    }

    pub(crate) fn as_slice(&self) -> &[S] {
        match self {
            Self::One(value) => std::slice::from_ref(value),
            Self::Many { values, start } => &values[*start..],
        }
    }

    /// Drop the first `count` values, sharing the rest. `None` when none remain.
    pub(crate) fn drop_front(&self, count: usize) -> Option<Self>
    where
        S: Clone,
    {
        if count == 0 {
            return Some(self.clone());
        }
        match self {
            Self::Many { values, start } if start + count < values.len() => Some(Self::Many {
                values: values.clone(),
                start: start + count,
            }),
            _ => None,
        }
    }
}
