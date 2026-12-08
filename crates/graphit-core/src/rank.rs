//! Rank fusion shared by every search that merges ranked lists.

/// Reciprocal rank fusion (Cormack, Clarke and Büttcher, 2009): an item scores
/// `1 / (K + rank)` in each list that holds it, with one-based ranks, and the sum orders the
/// union. Only an item's first occurrence in a list counts.
pub mod rrf {
    use std::{cmp::Ordering, collections::HashMap, hash::Hash};

    /// The standard damping constant.
    pub const K: f64 = 60.0;

    /// What the item at zero-based `index` of one ranked list contributes.
    pub fn contribution(index: usize) -> f64 {
        1.0 / (K + index as f64 + 1.0)
    }

    /// One item of the fused union: its summed score and, per input list, what that list
    /// held for it (its first occurrence), or `None` when the list did not hold it.
    #[derive(Clone, Debug, PartialEq)]
    pub struct Fused<Id, T> {
        pub id: Id,
        pub score: f64,
        pub lists: Vec<Option<T>>,
    }
    impl<Id, T> Fused<Id, T> {
        /// What list `index` held for this item.
        pub fn take(&mut self, index: usize) -> Option<T> {
            self.lists.get_mut(index).and_then(Option::take)
        }
    }

    /// Fuse ranked lists, best first: higher score, then `tie` (which must be a total order).
    pub fn fuse_by<Id, T>(
        lists: impl IntoIterator<Item = impl IntoIterator<Item = (Id, T)>>,
        mut tie: impl FnMut(&Fused<Id, T>, &Fused<Id, T>) -> Ordering,
    ) -> Vec<Fused<Id, T>>
    where
        Id: Eq + Hash + Clone,
    {
        let lists: Vec<Vec<(Id, T)>> = lists
            .into_iter()
            .map(|list| list.into_iter().collect())
            .collect();
        let width = lists.len();
        let mut order: Vec<Fused<Id, T>> = Vec::new();
        let mut position: HashMap<Id, usize> = HashMap::new();
        for (list, items) in lists.into_iter().enumerate() {
            for (index, (id, item)) in items.into_iter().enumerate() {
                let slot = *position.entry(id.clone()).or_insert_with(|| {
                    order.push(Fused {
                        id,
                        score: 0.0,
                        lists: std::iter::repeat_with(|| None).take(width).collect(),
                    });
                    order.len() - 1
                });
                let fused = &mut order[slot];
                if fused.lists[list].is_none() {
                    fused.lists[list] = Some(item);
                    fused.score += contribution(index);
                }
            }
        }
        order.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| tie(a, b)));
        order
    }

    /// [`fuse_by`] with ties broken by ascending id.
    pub fn fuse<Id, T>(
        lists: impl IntoIterator<Item = impl IntoIterator<Item = (Id, T)>>,
    ) -> Vec<Fused<Id, T>>
    where
        Id: Eq + Hash + Clone + Ord,
    {
        fuse_by(lists, |a, b| a.id.cmp(&b.id))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn one_based_k60_first_occurrence_and_stable_ties() {
            assert_eq!(contribution(0), 1.0 / 61.0);
            assert!(contribution(usize::MAX).is_finite());
            let fused = fuse([
                vec![(1, "a1"), (2, "a2"), (1, "a1 again")],
                vec![(2, "b2"), (3, "b3")],
            ]);
            let ids: Vec<_> = fused.iter().map(|f| f.id).collect();
            assert_eq!(ids, [2, 1, 3]);
            assert_eq!(fused[0].score, 1.0 / 62.0 + 1.0 / 61.0);
            assert_eq!(fused[0].lists, [Some("a2"), Some("b2")]);
            // The repeated id keeps its first rank and value.
            assert_eq!(fused[1].score, 1.0 / 61.0);
            assert_eq!(fused[1].lists, [Some("a1"), None]);
            // Equal scores: ascending id, or the caller's order.
            let ties = fuse([vec![(3, ())], vec![(1, ())]]);
            assert_eq!(ties.iter().map(|f| f.id).collect::<Vec<_>>(), [1, 3]);
            let reversed = fuse_by([vec![(3, ())], vec![(1, ())]], |a, b| b.id.cmp(&a.id));
            assert_eq!(reversed.iter().map(|f| f.id).collect::<Vec<_>>(), [3, 1]);
            let mut first = fuse([vec![(7, 'x')]]).remove(0);
            assert_eq!(first.take(0), Some('x'));
            assert_eq!(first.take(0), None);
            assert!(fuse::<u8, ()>(Vec::<Vec<(u8, ())>>::new()).is_empty());
        }
    }
}
