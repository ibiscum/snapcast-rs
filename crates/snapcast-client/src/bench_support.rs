use std::time::Instant;

pub(crate) fn measure(name: &str, iterations: usize, mut operation: impl FnMut()) {
    for _ in 0..100 {
        operation();
    }
    let mut times = Vec::new();
    for _ in 0..5 {
        let start = Instant::now();
        for _ in 0..iterations {
            operation();
        }
        times.push(start.elapsed().as_secs_f64() * 1e9 / iterations as f64);
    }
    times.sort_by(f64::total_cmp);
    println!(
        "{name}: median {:.2} ns/op (min {:.2}, max {:.2})",
        times[2], times[0], times[4]
    );
}
