//! Test support: whether a piece of work grows in step with its input.
//!
//! A test that a reader takes linear time once held its run under a fixed
//! number of seconds. The bound was set on a fast machine for a debug build,
//! and a slower runner crossed it on work that was linear all along. What
//! tells linear work from quadratic is how the time grows with the input,
//! which no machine's speed changes: four times the input takes about four
//! times as long when the work is linear, and sixteen when it is quadratic.

use std::time::{Duration, Instant};

/// The most the run at four times the input may take, as a multiple of the
/// run at the input: between linear's 4 and quadratic's 16, with room for a
/// run a little over linear (an `n log n` sort is under 5) and for noise.
pub const MAX_GROWTH: f64 = 8.0;

/// The least the run at the smaller input must take for its time to mean
/// something against the timer and the machine's noise. Below it, the input
/// is doubled until it does.
pub const MIN_RUN: Duration = Duration::from_millis(25);

/// Asserts that `run` on `make(4 n)` takes at most [`MAX_GROWTH`] times as
/// long as on `make(n)`: linear in `n`, not quadratic.
///
/// `n` is doubled first while a run on `make(n)` takes under [`MIN_RUN`],
/// up to 64 times; a run still under it counts as taking [`MIN_RUN`].
/// Building the input is not timed. Each size is run three times and its
/// fastest run kept, so a pause of the machine's, or a test running beside
/// this one, does not count as the work's. One that began between the two
/// sizes slows every run of the larger: a growth past the bound is timed
/// again, twice at most, the fastest run of each size kept over all of
/// them. Quadratic work stays at sixteen however often it is timed.
pub fn assert_linear<T>(what: &str, n: usize, make: impl Fn(usize) -> T, run: impl Fn(&T)) {
    assert_linear_weighted(what, n.max(1), |n, weight| make(n * weight), run);
}

/// [`assert_linear`] for an input whose size `n` has a bound of its own,
/// such as how deep elements may nest: `run` on `make(4 n, weight)` takes
/// at most [`MAX_GROWTH`] times as long as on `make(n, weight)`, and it is
/// `weight`, what each of the `n` holds, that is doubled, from 1, while the
/// smaller run takes under [`MIN_RUN`]. An optimized build runs fast
/// enough that doubling `n` itself would pass the bound.
pub fn assert_linear_weighted<T>(
    what: &str,
    n: usize,
    make: impl Fn(usize, usize) -> T,
    run: impl Fn(&T),
) {
    let time = |n: usize, weight: usize| {
        let input = make(n, weight);
        (0..3)
            .map(|_| {
                let start = Instant::now();
                run(&input);
                start.elapsed()
            })
            .min()
            .unwrap_or_default()
    };
    let mut weight = 1;
    let mut small = time(n, weight);
    while small < MIN_RUN && weight < 64 {
        weight *= 2;
        small = time(n, weight);
    }
    // Work that barely grows (an input refused at once) is measured against
    // the least run that means something, not against the timer's noise.
    let mut large = time(4 * n, weight);
    let growth =
        |small: Duration, large: Duration| large.as_secs_f64() / small.max(MIN_RUN).as_secs_f64();
    for _ in 0..2 {
        if growth(small, large) <= MAX_GROWTH {
            break;
        }
        small = small.min(time(n, weight));
        large = large.min(time(4 * n, weight));
    }
    let growth = growth(small, large);
    assert!(
        growth <= MAX_GROWTH,
        "{what}: {small:?} at {n}, {large:?} at {} ({growth:.1} times, weight {weight})",
        4 * n
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linear_work_passes_and_quadratic_work_fails() {
        // The work is a sleep as long as the work would take, so the test
        // checks the helper's arithmetic, not the runner: a sleep is not
        // slowed by the tests running beside this one, as counting is.
        let sleep = |micros: usize| std::thread::sleep(Duration::from_micros(micros as u64));
        assert_linear("linear", 30_000, |n| n, |&n| sleep(n));
        let quadratic = std::panic::catch_unwind(|| {
            assert_linear("quadratic", 6_000, |n| n, |&n| sleep(n * n / 1_000))
        });
        assert!(quadratic.is_err());
        // A load that comes between the two sizes and goes: the larger's
        // first three runs take three times as long.
        let larger = std::cell::Cell::new(0);
        assert_linear(
            "loaded",
            30_000,
            |n| n,
            |&n| {
                let loaded = n > 30_000 && larger.replace(larger.get() + 1) < 3;
                sleep(if loaded { 3 * n } else { n });
            },
        );
    }
}
