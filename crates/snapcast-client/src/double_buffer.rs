//! Size-limited circular buffer with median/mean filtering.
//!
//! Port of the C++ `DoubleBuffer` template. Used by TimeProvider and Stream
//! for drift detection via median filtering.

use std::collections::VecDeque;

/// A fixed-capacity circular buffer that computes a median or centered mean.
#[derive(Debug, Clone)]
pub struct DoubleBuffer {
    buf: VecDeque<i64>,
    scratch: Vec<i64>,
    capacity: usize,
}

impl DoubleBuffer {
    /// Create a buffer with the given capacity.
    pub fn new(capacity: usize) -> Self {
        Self {
            buf: VecDeque::with_capacity(capacity),
            scratch: Vec::with_capacity(capacity),
            capacity,
        }
    }

    /// Add a value. Drops the oldest if full.
    pub fn add(&mut self, value: i64) {
        if self.capacity == 0 {
            return;
        }
        if self.buf.len() == self.capacity {
            self.buf.pop_front();
        }
        self.buf.push_back(value);
    }

    /// Returns 0 for an empty buffer. If `mean_count` is 0, 1, or greater than the
    /// number of stored values, returns the middle sorted value (the upper one
    /// when there are two).
    ///
    /// Otherwise, averages the centered window of `mean_count` sorted values,
    /// choosing the higher window if two are equally centered. The mean is
    /// truncated toward zero.
    pub fn median(&mut self, mean_count: usize) -> i64 {
        if self.buf.is_empty() {
            return 0;
        }
        if self.buf.len() == 1 {
            return self.buf[0];
        }
        if self.buf.len() == 2 && (mean_count <= 1 || self.buf.len() < mean_count) {
            return self.buf[0].max(self.buf[1]);
        }
        if self.buf.len() == 2 && mean_count == 2 {
            let sum = i128::from(self.buf[0]) + i128::from(self.buf[1]);
            let avg = sum / 2;
            return i64::try_from(avg).expect("average of i64 values must fit in i64");
        }

        self.scratch.clear();
        self.scratch.extend(self.buf.iter().copied());
        let values = &mut self.scratch;

        if mean_count <= 1 || values.len() < mean_count {
            let middle = values.len() / 2;
            let (_, median, _) = values.select_nth_unstable(middle);
            *median
        } else {
            let low = (values.len() - mean_count).div_ceil(2);
            let high = low + mean_count;
            values.select_nth_unstable(high - 1);
            if low > 0 {
                values[..high].select_nth_unstable(low);
            }
            let sum: i128 = values[low..high].iter().map(|&v| v as i128).sum();
            let avg = sum / mean_count as i128;
            i64::try_from(avg).expect("average of i64 values must fit in i64")
        }
    }

    /// Simple median (mean_count=1).
    pub fn median_simple(&mut self) -> i64 {
        self.median(1)
    }

    /// Remove all values.
    pub fn clear(&mut self) {
        self.buf.clear();
    }

    /// Returns true if the buffer contains no values.
    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    /// Number of values currently stored.
    pub fn len(&self) -> usize {
        self.buf.len()
    }

    /// Returns true if the buffer has reached capacity.
    ///
    /// A zero-capacity buffer is considered full.
    pub fn full(&self) -> bool {
        self.buf.len() >= self.capacity
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn centered_mean_matches_sorted_reference_for_all_windows() {
        for size in [3, 4, 5, 16, 199, 200, 201] {
            let mut buffer = DoubleBuffer::new(size);
            let mut values: Vec<i64> = (0..size)
                .map(|i| match i % 7 {
                    0 => i64::MIN,
                    1 => i64::MAX,
                    _ => (i as i64 * 7919 % 101) - 50,
                })
                .collect();
            for &value in &values {
                buffer.add(value);
            }
            values.sort_unstable();
            for count in 0..=size + 1 {
                let expected = if count <= 1 || count > size {
                    values[size / 2]
                } else {
                    let low = (size - count).div_ceil(2);
                    let sum: i128 = values[low..low + count]
                        .iter()
                        .map(|&v| i128::from(v))
                        .sum();
                    (sum / count as i128) as i64
                };
                assert_eq!(buffer.median(count), expected, "size={size}, count={count}");
            }
        }
    }

    #[test]
    #[ignore = "manual release-mode benchmark"]
    fn benchmark_median() {
        use std::hint::black_box;
        for count in [1, 5, 100] {
            let mut buffer = DoubleBuffer::new(200);
            for i in 0..200 {
                buffer.add((i * 7919 % 1009) - 500);
            }
            crate::bench_support::measure(&format!("median/200/window-{count}"), 20_000, || {
                black_box(buffer.median(black_box(count)));
            });
        }
    }

    #[test]
    fn empty_median_is_zero() {
        let mut db = DoubleBuffer::new(10);
        assert_eq!(db.median_simple(), 0);
    }

    #[test]
    fn single_element() {
        let mut db = DoubleBuffer::new(10);
        db.add(42);
        assert_eq!(db.median_simple(), 42);
    }

    #[test]
    fn odd_count_median() {
        let mut db = DoubleBuffer::new(10);
        for v in [3, 1, 4, 1, 5] {
            db.add(v);
        }
        // sorted: [1, 1, 3, 4, 5], median index 2 → 3
        assert_eq!(db.median_simple(), 3);
    }

    #[test]
    fn even_count_median() {
        let mut db = DoubleBuffer::new(10);
        for v in [10, 20, 30, 40] {
            db.add(v);
        }
        // sorted: [10, 20, 30, 40], index 2 → 30
        assert_eq!(db.median_simple(), 30);
    }

    #[test]
    fn capacity_evicts_oldest() {
        let mut db = DoubleBuffer::new(3);
        db.add(200);
        db.add(100);
        db.add(300);
        assert!(db.full());
        db.add(400);
        assert_eq!(db.buf, VecDeque::from([100, 300, 400]));
    }

    #[test]
    fn median_with_mean() {
        let mut db = DoubleBuffer::new(10);
        for v in [20, 100, 0, 2, 8] {
            db.add(v);
        }
        // The mean of [2, 8, 20] differs from the simple median (8).
        assert_eq!(db.median(3), 10);
    }

    #[test]
    fn median_with_even_sample_count_centers_even_window() {
        let mut db = DoubleBuffer::new(10);
        for v in [10, 20, 30, 40] {
            db.add(v);
        }
        assert_eq!(db.median(2), 25);
        assert_eq!(db.median(4), 25);
    }

    #[test]
    fn median_mean_count_larger_than_len_falls_back_to_simple_median() {
        let mut db = DoubleBuffer::new(10);
        for v in [1, 2, 100] {
            db.add(v);
        }
        assert_eq!(db.median(4), 2);
    }

    #[test]
    fn median_with_zero_mean_count_falls_back_to_simple_median() {
        let mut db = DoubleBuffer::new(10);
        for v in [5, 1, 9] {
            db.add(v);
        }
        assert_eq!(db.median(0), 5);
    }

    #[test]
    fn median_fallback_on_even_count_uses_upper_middle_value() {
        let mut db = DoubleBuffer::new(10);
        for v in [40, 10, 30, 20] {
            db.add(v);
        }
        // sorted: [10, 20, 30, 40] -> upper middle is 30
        assert_eq!(db.median(0), 30);
        assert_eq!(db.median(1), 30);
        assert_eq!(db.median(5), 30);
    }

    #[test]
    fn zero_capacity_stores_no_items() {
        let mut db = DoubleBuffer::new(0);
        assert!(db.full());
        db.add(7);
        assert_eq!(db.len(), 0);
        assert_eq!(db.median_simple(), 0);
        db.add(9);
        assert_eq!(db.len(), 0);
        assert_eq!(db.median_simple(), 0);
    }

    #[test]
    fn median_with_even_mean_count_biases_upper_middle() {
        let mut db = DoubleBuffer::new(10);
        for v in [20, 100, 0, 2, 8] {
            db.add(v);
        }
        // The upper pair [8, 20] wins the tie over [2, 8].
        assert_eq!(db.median(2), 14);
    }

    #[test]
    fn median_mean_uses_wide_sum_to_avoid_overflow() {
        let mut db = DoubleBuffer::new(2);
        db.add(i64::MAX);
        db.add(i64::MAX);
        assert_eq!(db.median(2), i64::MAX);
    }

    #[test]
    fn median_mean_truncates_toward_zero() {
        let mut db = DoubleBuffer::new(2);
        db.add(-1);
        db.add(0);
        assert_eq!(db.median(2), 0);
    }

    #[test]
    fn clear_resets() {
        let mut db = DoubleBuffer::new(10);
        db.add(1);
        db.add(2);
        db.clear();
        assert!(db.is_empty());
        assert_eq!(db.median_simple(), 0);
    }

    #[test]
    fn negative_values() {
        let mut db = DoubleBuffer::new(5);
        for v in [-100, -50, 0, 50, 100] {
            db.add(v);
        }
        assert_eq!(db.median_simple(), 0);
    }
}
