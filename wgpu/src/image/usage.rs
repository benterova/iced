//! Decide how long pictures stay in memory.

/// The number of drawn frames after which an unused picture is dropped.
pub const MAX_AGE: u64 = 600;

/// How often the caches look for old pictures when nothing new was added.
pub const TRIM_INTERVAL: u64 = 60;

/// Something that takes up memory in a cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Item<K> {
    pub key: K,
    /// The frame that used it last.
    pub last_used: u64,
    pub size: usize,
}

/// Returns what to drop at the end of a frame: everything that is too old, and then
/// the oldest until the rest fits in the budget.
///
/// What the current frame used always stays.
pub fn expired<K>(
    items: impl Iterator<Item = Item<K>>,
    frame: u64,
    budget: usize,
) -> Vec<K> {
    let mut total = 0;

    let mut unused: Vec<_> = items
        .inspect(|item| total += item.size)
        .filter(|item| item.last_used < frame)
        .collect();

    unused.sort_unstable_by_key(|item| item.last_used);

    unused
        .into_iter()
        .take_while(|item| {
            let is_expired = frame - item.last_used > MAX_AGE || total > budget;

            if is_expired {
                total -= item.size;
            }

            is_expired
        })
        .map(|item| item.key)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drop_at(frame: u64, items: &[(char, u64, usize)]) -> Vec<char> {
        expired(
            items.iter().map(|&(key, last_used, size)| Item {
                key,
                last_used,
                size,
            }),
            frame,
            100,
        )
    }

    #[test]
    fn what_fits_stays_until_it_is_old() {
        let items = [('a', 1, 40), ('b', 5, 40)];

        assert_eq!(drop_at(1 + MAX_AGE, &items), Vec::<char>::new());
        assert_eq!(drop_at(2 + MAX_AGE, &items), ['a']);
        assert_eq!(drop_at(6 + MAX_AGE, &items), ['a', 'b']);
    }

    #[test]
    fn the_oldest_goes_first_when_it_does_not_fit() {
        let items = [('a', 8, 60), ('b', 3, 30), ('c', 9, 60)];

        assert_eq!(drop_at(10, &items), ['b', 'a']);
    }

    #[test]
    fn what_the_frame_used_stays() {
        let items = [('a', 10, 90), ('b', 10, 90), ('c', 9, 1)];

        assert_eq!(drop_at(10, &items), ['c']);
    }
}
