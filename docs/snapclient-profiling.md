# Snapclient profiling runbook

This runbook shows how to profile snapclient-related crates in this repository, with repeatable commands and a minimal workflow.

## 1) Scope: what to profile

Primary targets:

- `crates/snapcast-client` library hot paths (decode, stream sync, resampler, controller)
- `snapclient-rs` binary end-to-end playback path
- optional protocol overhead in `crates/snapcast-proto`

Good first profiling candidates:

- `decoder/*` (FLAC/Vorbis/Opus/F32LZ4 decode loops)
- `stream.rs` (hard/soft sync, correction reads)
- `resampler.rs` (conversion loops and bridge)
- `controller.rs` (chunk handling and conversion handoff)
- `time_provider.rs` and `double_buffer.rs` (drift-stat updates)

## 2) Build profile-ready binaries

Use optimized builds with debuginfo:

```bash
RUSTFLAGS="-C debuginfo=1" cargo build -j 1 -p snapclient-rs --features alsa-backend --release
```

For feature-gated paths, include needed features:

```bash
RUSTFLAGS="-C debuginfo=1" cargo build -j 1 -p snapclient-rs --release --features "resampler,adaptive-resampling,f32lz4,encryption"
```

## 3) Prepare deterministic runtime input

Keep profiling runs comparable:

- same audio source
- same output backend/device
- fixed sample format and buffer settings
- same CPU governor / machine load

If possible, pin to one core:

```bash
taskset -c 2 target/release/snapclient-rs [your-args...]
```

## 4) Fast CPU hotspot pass (Linux `perf`)

Record:

```bash
perf record -F 999 -g -- target/release/snapclient-rs [your-args...]
```

Inspect:

```bash
perf report
```

Look for:

- high self-time in decode/resample loops
- repeated allocations/copies in controller/stream path
- lock contention around shared state

### Tip: combine `taskset` and `perf`

Pin profiled runs to a specific core to reduce scheduler noise:

```bash
taskset -c 2 perf record -F 999 -g -- target/release/snapclient-rs [your-args...]

# hardware cycles
taskset -c 2 timeout 60s perf record -F 999 -g -- target/release/snapclient-rs --player alsa --mixer hardware:Master --soundcard plughw:CARD=PCH,DEV=0 tcp://192.168.8.100:1704

# safe default
taskset -c 2 timeout 60s perf record --no-buildid-mmap -e cpu-clock:u --call-graph dwarf,16384 -- target/release/snapclient-rs --player alsa --mixer hardware:Master --soundcard plughw:CARD=PCH,DEV=0 tcp://192.168.8.100:1704
```

For summary counters:

```bash
taskset -c 2 perf stat -- target/release/snapclient-rs [your-args...]
```

For an already-running process:

```bash
taskset -cp 2 <PID>
perf record -g -p <PID> -- sleep 30
```

### Troubleshooting: `perf_event_paranoid=3` blocks recording

If you see errors like:

- `Failure to open any events for recording`
- `perf_event_paranoid setting is 3`

your host policy is denying perf events for unprivileged users (including software events like `cpu-clock:u`).

Use one of these approaches:

1) Run perf with elevated privileges:

```bash
sudo -A taskset -c 2 timeout 60s perf record --no-buildid-mmap -e cpu-clock:u --call-graph dwarf,16384 -- target/release/snapclient-rs [your-args...]
```

2) Temporarily relax host policy, then run as normal user:

```bash
cat /proc/sys/kernel/perf_event_paranoid
sudo -A sysctl -w kernel.perf_event_paranoid=0
```

After profiling, optionally restore:

```bash
sudo -A sysctl -w kernel.perf_event_paranoid=3
```

3) Persistently allow user-space profiling:

```bash
echo "kernel.perf_event_paranoid=0" | sudo -A tee /etc/sysctl.d/99-perf.conf
sudo -A sysctl --system
```

### Example baseline (initial state before optimization)

Use this sequence to capture a baseline and convert it into actionable Rust-level hotspots:

```bash
# 1) Build with release optimizations + debuginfo for better symbolization
RUSTFLAGS="-C debuginfo=1" cargo build -j 1 -p snapclient-rs --release --features alsa-backend

# 2) Record a fixed-duration baseline on one core
taskset -c 2 timeout 60s perf record --no-buildid-mmap -e cpu-clock:u --call-graph dwarf,16384 -- target/release/snapclient-rs --player alsa --mixer hardware:Master --soundcard plughw:CARD=PCH,DEV=0 tcp://192.168.8.100:1704

# 3) Inspect hotspots
perf report --stdio | cat
```

#### What capture shows
From perf report (cpu/cycles):

- snapclient-rs: ~59.65%
- kernel ([kernel.kallsyms]): ~20.79%
- libc: ~8.97% (notably memcpy ~1.09%, calloc ~0.54%)
- libasound: ~4.94%
    - top symbol: snd_pcm_lfloat_convert_float_integer ~3.30%
    - snd_hda_codec: ~1.59% (azx_get_pos_lpib/delay pointer path)

#### Interpretation
1. **ALSA conversion overhead is real** - `snd_pcm_lfloat_convert_float_integer` indicates format conversion in ALSA path (likely due `plughw` or device format mismatch).

2. **Some copy/allocation cost remains** - memcpy + calloc are visible, but not dominant.

3. **Kernel/audio-driver time is significant** - ~20% kernel + codec pointer path is typical for low-latency audio polling/IOCTL-heavy loops.

4. **Main blocker for deeper app analysis** - Most snapclient-rs entries are raw addresses (0x...) because symbols/callchain resolution for Rust frames is insufficient in this capture.

If baseline output shows ALSA conversion cost (for example `snd_pcm_lfloat_convert_float_integer`), run an A/B profile using identical settings except the device:

- baseline device: `plughw:CARD=PCH,DEV=0`
- comparison device: `hw:CARD=PCH,DEV=0` (if supported)

This isolates conversion overhead and quickly indicates whether device-format conversion is a dominant cost before changing Rust code.

#### A/B comparison result (`plughw` vs `hw`)

Using `perf.data.1` (`plughw`) as baseline and `perf.data.2` (`hw`) as comparison:

- libasound total: ~4.94% (`plughw`) -> ~0.66% (`hw`)
- ALSA conversion symbol `snd_pcm_lfloat_convert_float_integer`: ~3.30% (`plughw`) -> no longer a top hotspot (`hw`)
- libc total: ~8.97% (`plughw`) -> ~7.39% (`hw`)
- kernel total: ~20.79% (`plughw`) vs ~20.91% (`hw`) (effectively unchanged)
- snapclient-rs share: ~59.65% (`plughw`) -> ~65.36% (`hw`)

#### Conclusions

1. **`hw` capture is better** for this setup: ALSA user-space conversion overhead drops significantly.
2. The increase in `snapclient-rs` share on `hw` is expected: less time is spent in ALSA conversion glue, so relatively more cycles are attributed to application work.
3. Kernel/driver overhead remains roughly constant and is normal for low-latency audio pointer/timing paths.
4. For direct ALSA, prefer `hw:*` when format/rate negotiation succeeds; use `plughw:*` when compatibility is required.

## 5) Flamegraph pass (recommended)

Install once:

```bash
cargo install flamegraph
```

Run:

```bash
cargo flamegraph -j 1 -p snapclient-rs --release -- [your-args...]
```

If features are needed:

```bash
cargo flamegraph -j 1 -p snapclient-rs --release --features "resampler,adaptive-resampling,f32lz4,encryption" -- [your-args...]
```

Open `flamegraph.svg` and compare before/after optimization patches.

### Concrete flamegraph pass (from recorded perf data)

Generated SVGs from the existing captures:

```bash
flamegraph --perfdata perf.data.1 -o docs/flamegraph-plughw.svg --title "snapclient-rs ALSA plughw" --subtitle "from perf.data.1"
flamegraph --perfdata perf.data.2 -o docs/flamegraph-hw.svg --title "snapclient-rs ALSA hw" --subtitle "from perf.data.2"
```

![ALSA plughw flamegraph](./flamegraph-plughw.svg)

![ALSA hw flamegraph](./flamegraph-hw.svg)

Observed outcome aligns with `perf report`: `plughw` spends visible time in ALSA float-to-integer conversion while `hw` removes that hotspot. Remaining heavy cost is split between app code (`snapclient-rs`) and kernel/audio-driver paths.

### Ranked optimization recommendations (post-`hw` baseline)

1. **High payoff**: Improve symbolization quality first (rebuild with debuginfo and keep identical runtime args) so `snapclient-rs` address-heavy stacks resolve to Rust functions.  
   Why: current flamegraph still contains many raw addresses, blocking precise function-level optimization.

2. **Medium payoff**: Reduce copy/allocation pressure in hot playback loops (`memcpy`, allocator frames still visible).  
   Likely targets: buffer reuse and avoiding extra format-conversion/copy steps per period.

3. **Medium payoff**: Tune period/buffer parameters and callback batch size to reduce syscall/pointer churn in kernel/ALSA paths.  
   Why: kernel/audio-driver share remains significant and mostly unchanged between `plughw` and `hw`.

4. **Low payoff**: Micro-optimize tiny math/helper paths before symbolized app hotspots are known.  
   Why: gains are likely small compared with unresolved top-level application frames.

### Dedicated flamegrap with new profiling data
```bash
cargo build -j 1 -p snapclient-rs --release --features "alsa-backend,adaptive-resampling"

sudo taskset -c 2 timeout 60s perf record --call-graph dwarf,16384 -F 997 -g \
  -o perf-hw-new.data -- \
  target/release/snapclient-rs --player alsa --mixer hardware:Master --soundcard hw:CARD=PCH,DEV=0 tcp://192.168.8.100:1704

sudo -A chown "$USER:$USER" perf-hw-new.data

flamegraph --perfdata perf-hw-new.data -o docs/flamegraph-hw-new.svg \
  --title "snapclient-rs ALSA hw (new)" --subtitle "prebuilt binary + perf.data"
```

![ALSA hw flamegraph (new run)](./flamegraph-hw-new.svg)

#### Analyze and compare (`perf-hw-new.data` vs `perf.data.2`)

Use these commands:

```bash
# 1) New capture, grouped by shared object (high-level where CPU goes)
perf report -i perf-hw-new.data --stdio --no-children --sort dso | cat

# 2) New capture, grouped by command/object/symbol (hot symbols)
perf report -i perf-hw-new.data --stdio --no-children --sort comm,dso,symbol | cat

# 3) Compare previous hw baseline against new hw capture
perf diff perf.data.2 perf-hw-new.data | cat
```

What each command answers:

- DSO view: confirms whether CPU moved between app/kernel/libc/ALSA.
- Symbol view: identifies concrete hotspots worth optimizing.
- Diff view: quantifies direction and magnitude of change from the previous `hw` run.

Quick readout from the new capture:

- `snapclient-rs`: ~66.60%
- kernel (`[kernel.kallsyms]`): ~19.39%
- `libc.so.6`: ~8.57% (`memcpy` visible)
- `[snd_pcm]`: ~1.45%
- `[snd_hda_codec]`: ~0.89%
- `libasound.so.2.0.0`: ~0.83%

Interpretation:

- `hw` still avoids the large ALSA float-to-int conversion cost seen with `plughw`.
- Remaining cost is mostly application work plus stable kernel/audio-driver overhead.
- `memcpy`/allocator frames are still present and remain useful optimization targets.

Ranked optimization recommendations:

1. **High payoff**: remove per-period ALSA I/O handle acquisition in the hot loop (`io_f32`/`io_i32`/`io_i16`), set once and reuse.
2. **Medium payoff**: reduce copy/allocation pressure in playback loops (target `memcpy` + allocator-visible paths).
3. **Medium payoff**: tune ALSA period/buffer settings to reduce syscall/pointer churn while keeping latency acceptable.
4. **Low payoff**: micro-optimize small helpers only after symbolized top app hotspots are resolved.



## 6) Focused crate-level test profiling

Use targeted tests to isolate subsystems:

```bash
cargo test -j 1 -p snapcast-client stream::tests:: -- --nocapture
cargo test -j 1 -p snapcast-client resampler::tests:: --features "resampler,adaptive-resampling" -- --nocapture
cargo test -j 1 -p snapcast-client decoder::flac::tests:: -- --nocapture
cargo test -j 1 -p snapcast-client decoder::vorbis::tests:: -- --nocapture
cargo test -j 1 -p snapcast-client decoder::opus::tests:: -- --nocapture
cargo test -j 1 -p snapcast-client --features "f32lz4,encryption" decoder::f32lz4::tests:: -- --nocapture
```

Then profile one focused test binary invocation with `perf` if needed.

## 7) Allocation profiling (heap pressure)

For allocation-heavy investigations:

- run `heaptrack` (Linux) on `snapclient-rs` to identify hot allocation sites
- correlate with decode/resample/controller conversions

Example:

```bash
heaptrack target/release/snapclient-rs [your-args...]
```

## 8) Criterion benchmark option (micro-bench)

For stable micro measurements, add/extend `criterion` benches around:

- PCM/float conversion helpers
- decoder process loops
- correction/read paths in `stream`
- median and drift update helpers

Use this when timing tiny loop changes where end-to-end runs are too noisy.

## 9) Comparison checklist (before vs after)

For each candidate optimization:

1. Capture baseline flamegraph/perf report
2. Apply one focused change
3. Re-run identical workload
4. Confirm hotspot reduction
5. Run relevant tests (`-j 1`) to ensure behavior is unchanged

## 10) Common pitfalls

- Profiling debug builds: use `--release` with debuginfo
- Changing multiple variables at once (features + workload + device)
- Comparing runs on a busy machine
- Optimizing low-impact paths before confirming hotspot dominance

## 11) Minimal command set

```bash
# Build
RUSTFLAGS="-C debuginfo=1" cargo build -j 1 -p snapclient-rs --release

# CPU profile
perf record -F 999 -g -- target/release/snapclient-rs [args...]
perf report

# Flamegraph
cargo flamegraph -j 1 -p snapclient-rs --release -- [args...]

# Validate targeted behavior
cargo test -j 1 -p snapcast-client stream::tests::
```

