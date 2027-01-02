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

For FLAC backend A/B (default `flac-codec` vs feature-gated `rusty_flac` decoder path), build and profile both variants with identical runtime args:

```bash
# baseline: default FLAC decoder backend
RUSTFLAGS="-C debuginfo=1" cargo build -j 1 -p snapclient-rs --release --features alsa-backend

# alternative: rusty_flac decoder backend
RUSTFLAGS="-C debuginfo=1" cargo build -j 1 -p snapclient-rs --release --features "alsa-backend,snapcast-client/flac-rusty-decode"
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

![ALSA plughw flamegraph](https://raw.githubusercontent.com/ibiscum/snapcast-rs/main/docs/flamegraph-plughw.svg)

![ALSA hw flamegraph](https://raw.githubusercontent.com/ibiscum/snapcast-rs/main/docs/flamegraph-hw.svg)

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

### Dedicated flamegraph with new profiling data
```bash
cargo build -j 1 -p snapclient-rs --release --features "alsa-backend,adaptive-resampling"

sudo taskset -c 2 timeout 60s perf record --call-graph dwarf,16384 -F 997 -g \
  -o perf-hw-new.data -- \
  target/release/snapclient-rs --player alsa --mixer hardware:Master --soundcard hw:CARD=PCH,DEV=0 tcp://192.168.8.100:1704

sudo -A chown "$USER:$USER" perf-hw-new.data

flamegraph --perfdata perf-hw-new.data -o docs/flamegraph-hw-new.svg \
  --title "snapclient-rs ALSA hw (new)" --subtitle "prebuilt binary + perf.data"
```

![ALSA hw flamegraph (new run)](https://raw.githubusercontent.com/ibiscum/snapcast-rs/main/docs/flamegraph-hw-new.svg)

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

Validation plan for recommendation #1 (ALSA I/O handle reuse):

1. Refactor `run_alsa` to acquire one typed ALSA I/O handle before the playback loop, based on negotiated output format:
   - `Float32` -> `pcm.io_f32()?`
   - `S32_LE` -> `pcm.io_i32()?`
   - `S16_LE` -> `pcm.io_i16()?`
2. Keep existing `output`/`output_i32`/`output_i16` buffer reuse unchanged; only move I/O handle acquisition out of the per-period loop.
3. Use the cached I/O handle inside the loop for `writei` calls.
4. Preserve current XRUN handling (`prepare` on `EPIPE`/`ESTRPIPE`) and verify no behavior regressions during recoveries.

Suggested validation commands:

```bash
# 1) Build profile-ready binary
RUSTFLAGS="-C debuginfo=1" cargo build -j 1 -p snapclient-rs --release --features "alsa-backend,adaptive-resampling"

# 2) Baseline capture (before refactor)
sudo taskset -c 2 timeout 60s perf record --call-graph dwarf,16384 -F 997 -g -o perf-before-alsa-io-reuse.data -- \
  target/release/snapclient-rs --player alsa --mixer hardware:Master --soundcard hw:CARD=PCH,DEV=0 tcp://192.168.8.100:1704

# 3) Targeted regressions
cargo test -j 1 -p snapclient-rs
cargo test -j 1 -p snapcast-client stream::tests:: -- --nocapture

# 4) Comparison capture (after refactor)
sudo taskset -c 2 timeout 60s perf record --call-graph dwarf,16384 -F 997 -g -o perf-after-alsa-io-reuse.data -- \
  target/release/snapclient-rs --player alsa --mixer hardware:Master --soundcard hw:CARD=PCH,DEV=0 tcp://192.168.8.100:1704

# 5) Compare
perf diff perf-before-alsa-io-reuse.data perf-after-alsa-io-reuse.data | cat
perf report -i perf-after-alsa-io-reuse.data --stdio --no-children --sort comm,dso,symbol | cat
```

Observed result (current run):

- `perf diff` shows reduced ALSA-path samples on key write/delay symbols:
  - `libasound.so.2.0.0::snd_pcm_delay`: baseline `0.25%`, delta `-0.19%`
  - `libasound.so.2.0.0::snd_pcm_writei`: baseline `0.11%`, delta `-0.02%`
  - `[snd_pcm]::__snd_pcm_lib_xfer`: baseline `0.38%`, delta `-0.01%`
- `perf diff` also shows mixed movement in other areas (for example `libc::memcpy` `+0.22%`, kernel/network driver symbols up in this run), indicating non-audio noise is still present.
- `perf report` on `perf-after-alsa-io-reuse.data` still has many unresolved `snapclient-rs` addresses (`0x...`) among top rows, so function-level attribution in app code remains limited.

Recommendation:

1. Keep ALSA I/O handle reuse: the compare output is directionally consistent with lower ALSA call-path overhead.
2. Improve symbolization for the next measurement pass (for example use release+debuginfo consistently and verify symbols resolve) before ranking additional Rust-level micro-optimizations.
3. Reduce run-to-run noise for follow-up captures:
   - prefer wired networking (or otherwise minimize Wi-Fi traffic/driver activity),
   - keep fixed core pinning and identical runtime args,
   - repeat at least 3 captures and compare median deltas.

Detailed next-pass recommendation (symbol quality + low-noise deltas):

1. Build a profiling binary that keeps symbols (do not rely on stripped `release` defaults):

   ```toml
   [profile.profiling]
   inherits = "release"
   debug = 2
   strip = false
   ```

2. Record with consistent unwinding and frame pointers:

   ```bash
   RUSTFLAGS="-C force-frame-pointers=yes" cargo build -j 1 -p snapclient-rs --profile profiling --features "alsa-backend,adaptive-resampling"
   
   sudo taskset -c 2 timeout 60s perf record --no-buildid-mmap -e cpu-clock:u --call-graph dwarf,16384 -F 997 -g -o perf-profiling-1.data -- \
    target/profiling/snapclient-rs --player alsa --mixer hardware:Master --soundcard hw:CARD=PCH,DEV=0 tcp://192.168.8.100:1704
   
   perf report -i perf-profiling-1.data --stdio --sort comm,dso,symbol | cat
   ```

3. Run at least 3 captures per variant and compare medians (not single-run deltas):

   ```bash
   taskset -c 2 timeout 60s perf record --no-buildid-mmap -e cpu-clock:u --call-graph dwarf,16384 -F 997 -g -o perf-profiling-2.data -- target/profiling/snapclient-rs [same-args...]
   
   taskset -c 2 timeout 60s perf record --no-buildid-mmap -e cpu-clock:u --call-graph dwarf,16384 -F 997 -g -o perf-profiling-3.data -- target/profiling/snapclient-rs [same-args...]
   
   perf diff perf-profiling-1.data perf-profiling-2.data | cat; perf diff perf-profiling-2.data perf-profiling-3.data | cat
   ```

   Observed comparison result (current run):

   - Both diffs show large movement in FLAC decode symbols between adjacent runs (for example `read_subframe`/`read_residuals` shifts around ±1.5% to ±2.3%).
   - Runtime/scheduler paths also move notably (`run_output` about `+1.96%` in one diff), while libc helper symbols (for example `ioctl`, `memcpy`) fluctuate in opposite directions between runs.
   - This indicates capture-to-capture variance is still high; a single pairwise diff is not yet a stable basis for ranking micro-optimizations.

   Recommendation from these two diffs:

   - Treat this pass as directional only.
   - Increase sample size to at least 5 captures per variant and compare median (or trimmed-mean) deltas.
   - Keep workload/input strictly fixed across runs (same stream content, start timing, runtime duration, CPU pinning, and networking conditions).
   - Keep ALSA I/O handle reuse in place, but postpone fine-grained copy/allocation tuning decisions until repeated diffs converge.

   For quick multi-run aggregation, use the helper script:

   ```bash
   perl scripts/perf-symbol-stats.pl \
     --symbol 'memcpy' \
     --symbol 'ioctl' \
     --symbol 'snapclient_rs::player::run_output' \
     --symbol 'FlacDecoder.*::decode' \
     perf-profiling-{1..5}.data
   ```

   For FLAC-internal tracking on the next run, use this expanded symbol set:

   ```bash
   perl scripts/perf-symbol-stats.pl \
     --symbol 'flac_codec::decode::read_subframe' \
     --symbol 'flac_codec::decode::read_residuals' \
     --symbol 'FlacByteReader.*::read' \
     --symbol 'FlacDecoder.*::decode' \
     --symbol 'snapclient_rs::player::write_samples_to_output' \
     --symbol 'snapcast_client::stream::Stream::get_player_chunk_or_silence' \
     --symbol 'memcpy' \
     --symbol 'malloc|calloc|cfree' \
     perf-profiling-{6..10}.data
   ```

   Example analysis from `perf-symbol-stats-3.txt` (runs `perf-profiling-6..10.data`):

   - FLAC internal decode dominates sampled CPU in this set:
     - `flac_codec::decode::read_residuals`: mean `8.966%`, median `9.060%`
     - `FlacByteReader.*::read`: mean `7.874%`, median `8.310%`
     - `flac_codec::decode::read_subframe`: mean `5.524%`, median `5.450%`
   - Wrapper-level `FlacDecoder.*::decode` is small (mean `0.656%`), so effort should target internals/callers rather than wrapper plumbing.
   - `write_samples_to_output` is near-zero in most runs (median `0.000%`, max `0.220%`), so it is currently a low-priority optimization target.
   - Copy/allocation pressure is still visible (`memcpy` median `1.220%`, `malloc|calloc|cfree` median `0.580%`), but below FLAC decode hotspots.

   Recommendation based on this result:

   1. Prioritize FLAC decode throughput work first (frame parsing/residual path), then re-measure before touching secondary paths.
   2. Keep copy/allocation work as second priority: continue buffer-reuse/preallocation changes where they do not increase complexity.
   3. De-prioritize `write_samples_to_output` micro-optimizations for now, unless future captures raise its median above noise.
   4. Track progress with the same symbol set and compare medians across two 5-run batches.

   Canonical command set for future 5+5 comparisons (stable regex + absolute counters):

   ```bash
   perl scripts/perf-symbol-stats.pl \
     --symbol 'flac_codec::decode::read_subframe' \
     --symbol 'flac_codec::decode::read_residuals' \
     --symbol 'FlacByteReader.*::read|FlacByteReader.*Read>::read' \
     --symbol 'FlacDecoder.*::decode|FlacDecoder.*Decoder>::decode' \
     --symbol 'snapclient_rs::player::write_samples_to_output' \
     --symbol 'get_player_chunk_or_silence|snapcast_client::stream::Stream::get_player_chunk_or_silence' \
     --symbol 'memcpy' \
     --symbol 'malloc|calloc|cfree' \
     perf-profiling-{N..N+4}.data | tee perf-symbol-stats-batch.log
   ```

   ```bash
   sudo taskset -c 2 perf stat -r 5 \
    -e task-clock,cycles,instructions,branches,branch-misses,cache-misses \
    -- timeout 30s target/profiling/snapclient-rs \
    --player alsa --mixer hardware:Master --soundcard hw:CARD=PCH,DEV=0 \
    tcp://192.168.8.100:1704 \
    2>&1 | tee perf-stat-batch.txt
   ```

4. Only after stable captures, prioritize copy/allocation work (`memcpy`, `malloc`, `calloc`, `cfree`) using callchains and, if needed, `heaptrack`.

5. Kernel/libc debug symbol packages are optional for this stage. Install them only if you need deep kernel/libc internals; for Rust optimization, `snapclient-rs` symbols (`debug=2`, `strip=false`) and low-noise captures are the primary requirement.

#### Conclusion:

- Recent 5-run symbolized batches show copy/allocation paths trending better (`memcpy`, `malloc|calloc|cfree`) while FLAC internal decode symbols (`read_subframe`, `read_residuals`, `FlacByteReader::read`) remain the dominant hotspot class.
- Relative symbol percentages alone can shift as other paths improve, so optimization decisions should be made from both the canonical symbol-set medians and companion absolute counters (`perf stat -r 5`).
- Next work should continue to prioritize FLAC decode throughput first, then revisit secondary copy/allocation paths only after the same canonical 5+5 comparison method confirms stable gains.

### Additional recommendations from `perf-symbol-stats-batch-1.log` + `perf-stat-batch.txt`

- The first canonical batch confirms FLAC internals as top hotspots (`read_residuals`, `FlacByteReader::read`, `read_subframe`), while `write_samples_to_output` stays near noise floor.
- `perf stat -r 5` variance is low, so this batch is suitable as a stable baseline for before/after optimization checks.
- Prioritized next steps:
  1. Keep FLAC decode throughput as the primary optimization target (subframe/residual/read paths).
  2. Keep copy/allocation tuning as secondary (`memcpy`, allocator symbols), only after measurable FLAC improvements.
  3. Do not spend additional effort on `write_samples_to_output` unless its median rises in future batches.
  4. For each change, accept it only when both improve (or at least do not regress):  
     - symbol medians from the canonical regex set, and  
     - absolute counters from `perf stat -r 5` (especially cycles/task-clock).

#### Consolidated successful improvements

The threshold-gated FLAC buffering proposal did not produce stable wins and is not the recommended path.

Keep the following improvements as the current known-good baseline:

1. Reuse typed ALSA I/O handles in the playback hot loop (`io_f32`/`io_i32`/`io_i16` acquired once per stream start).
2. Avoid per-chunk FLAC header+frame concatenation by decoding with chained readers.
3. Cache FLAC PCM→f32 conversion parameters (bytes/sample + scale) and reuse decode/output buffers with reserve hints.
4. Keep tiny non-prefixed FLAC chunk coalescing before retry decode (without introducing minimum-size gating semantics).
5. Continue using absolute counters (`perf stat -r 5`) as the acceptance gate, with symbol medians as supporting evidence.

### Alternative FLAC decoder

```bash
# ---------- batch 6 OFF (default flac-codec backend) ----------
RUSTFLAGS="-C force-frame-pointers=yes" cargo build -j 1 -p snapclient-rs --profile profiling --features "alsa-backend,adaptive-resampling"

for i in 1 2 3 4 5; do
  sudo -A taskset -c 2 perf record --no-buildid-mmap -e cpu-clock:u --call-graph dwarf,16384 -F 997 -g \
    -o perf-profiling-batch6-off-$i.data -- \
    timeout 30s target/profiling/snapclient-rs \
      --player alsa --mixer hardware:Master --soundcard hw:CARD=PCH,DEV=0 \
      tcp://192.168.8.100:1704
done

perl scripts/perf-symbol-stats.pl \
  --symbol 'flac_codec::decode::read_subframe' \
  --symbol 'flac_codec::decode::read_residuals' \
  --symbol 'FlacByteReader.*::read|FlacByteReader.*Read>::read' \
  --symbol 'FlacDecoder.*::decode|FlacDecoder.*Decoder>::decode' \
  --symbol 'snapclient_rs::player::write_samples_to_output' \
  --symbol 'get_player_chunk_or_silence|snapcast_client::stream::Stream::get_player_chunk_or_silence' \
  --symbol 'memcpy' \
  --symbol 'malloc|calloc|cfree' \
  perf-profiling-batch6-off-{1..5}.data | tee docs/perf-symbol-stats-batch-6-off.txt

sudo -A taskset -c 2 perf stat -r 5 \
  -e task-clock,cycles,instructions,branches,branch-misses,cache-misses \
  -- timeout 30s target/profiling/snapclient-rs \
  --player alsa --mixer hardware:Master --soundcard hw:CARD=PCH,DEV=0 \
  tcp://192.168.8.100:1704 \
  2>&1 | tee docs/perf-stat-batch-6-off.txt
```

```bash
# ---------- batch 6 ON (rusty_flac backend) ----------
RUSTFLAGS="-C force-frame-pointers=yes" cargo build -j 1 -p snapclient-rs --profile profiling --features "alsa-backend,adaptive-resampling,snapcast-client/flac-rusty-decode"

for i in 1 2 3 4 5; do
  sudo -A taskset -c 2 perf record --no-buildid-mmap -e cpu-clock:u --call-graph dwarf,16384 -F 997 -g \
    -o perf-profiling-batch6-on-$i.data -- \
    timeout 30s target/profiling/snapclient-rs \
      --player alsa --mixer hardware:Master --soundcard hw:CARD=PCH,DEV=0 \
      tcp://192.168.8.100:1704
done

perl scripts/perf-symbol-stats.pl \
  --symbol 'flac_codec::decode::read_subframe' \
  --symbol 'flac_codec::decode::read_residuals' \
  --symbol 'FlacByteReader.*::read|FlacByteReader.*Read>::read' \
  --symbol 'FlacDecoder.*::decode|FlacDecoder.*Decoder>::decode' \
  --symbol 'snapclient_rs::player::write_samples_to_output' \
  --symbol 'get_player_chunk_or_silence|snapcast_client::stream::Stream::get_player_chunk_or_silence' \
  --symbol 'memcpy' \
  --symbol 'malloc|calloc|cfree' \
  perf-profiling-batch6-on-{1..5}.data | tee docs/perf-symbol-stats-batch-6-on.txt

sudo -A taskset -c 2 perf stat -r 5 \
  -e task-clock,cycles,instructions,branches,branch-misses,cache-misses \
  -- timeout 30s target/profiling/snapclient-rs \
  --player alsa --mixer hardware:Master --soundcard hw:CARD=PCH,DEV=0 \
  tcp://192.168.8.100:1704 \
  2>&1 | tee docs/perf-stat-batch-6-on.txt
```

#### Batch 6 findings and recommendation (`OFF` vs `ON`)

From `docs/perf-stat-batch-6-off.txt` vs `docs/perf-stat-batch-6-on.txt`:

- `task-clock`: `734.55 ms` -> `456.33 ms` (`-37.9%`)
- `cycles`: `1,223,640,061` -> `722,309,705` (`-41.0%`)
- `instructions`: `1,327,528,555` -> `467,222,931` (`-64.8%`)
- `branches`: `203,955,575` -> `72,209,404` (`-64.6%`)

Interpretation:

- On this workload, `snapcast-client/flac-rusty-decode` (`ON`) is a clear absolute-counter win over the default `flac-codec` path (`OFF`).
- Prior canonical symbol regexes were biased to `flac_codec::*`; with backend `ON`, those symbols naturally drop to zero and should not be interpreted as regressions.

Recommendation:

1. Prefer `ON` as the working FLAC backend for follow-up optimization on this setup.
2. Keep absolute counters (`task-clock`, `cycles`) as the merge gate.
3. Use a backend-neutral symbol regex set (covering both `flac_codec` and `rusty_flac`) for batch 7 hotspot attribution.

#### Batch 7 paired OFF/ON commands (backend-neutral symbols)

```bash
# ---------- batch 7 OFF (default flac-codec backend) ----------
RUSTFLAGS="-C force-frame-pointers=yes" cargo build -j 1 -p snapclient-rs --profile profiling --features "alsa-backend,adaptive-resampling"

for i in 1 2 3 4 5; do
  sudo taskset -c 2 perf record --no-buildid-mmap -e cpu-clock:u --call-graph dwarf,16384 -F 997 -g \
    -o perf-profiling-batch7-off-$i.data -- \
    timeout 30s target/profiling/snapclient-rs \
      --player alsa --mixer hardware:Master --soundcard hw:CARD=PCH,DEV=0 \
      tcp://192.168.8.100:1704
done

perl scripts/perf-symbol-stats.pl \
  --symbol 'flac_codec::decode::read_subframe|rusty_flac::decode::read_subframe' \
  --symbol 'flac_codec::decode::read_residuals|rusty_flac::decode::read_residuals' \
  --symbol 'FlacByteReader.*::read|FlacByteReader.*Read>::read|rusty_flac::bitio::BitReader.*::read' \
  --symbol 'FlacDecoder.*::decode|FlacDecoder.*Decoder>::decode|rusty_flac::decode::FrameDecoder::decode_frame_interleaved|rusty_flac::decode::FrameDecoder::decode_coded' \
  --symbol 'rusty_flac::decode::decorrelate|flac_codec::decode::read_subframe' \
  --symbol 'snapclient_rs::player::write_samples_to_output' \
  --symbol 'get_player_chunk_or_silence|snapcast_client::stream::Stream::get_player_chunk_or_silence' \
  --symbol 'memcpy' \
  --symbol 'malloc|calloc|cfree' \
  perf-profiling-batch7-off-{1..5}.data | tee docs/perf-symbol-stats-batch-7-off.txt

sudo taskset -c 2 perf stat -r 5 \
  -e task-clock,cycles,instructions,branches,branch-misses,cache-misses \
  -- timeout 30s target/profiling/snapclient-rs \
  --player alsa --mixer hardware:Master --soundcard hw:CARD=PCH,DEV=0 \
  tcp://192.168.8.100:1704 \
  2>&1 | tee docs/perf-stat-batch-7-off.txt
```

```bash
# ---------- batch 7 ON (rusty_flac backend) ----------
RUSTFLAGS="-C force-frame-pointers=yes" cargo build -j 1 -p snapclient-rs --profile profiling --features "alsa-backend,adaptive-resampling,snapcast-client/flac-rusty-decode"

for i in 1 2 3 4 5; do
  sudo taskset -c 2 perf record --no-buildid-mmap -e cpu-clock:u --call-graph dwarf,16384 -F 997 -g \
    -o perf-profiling-batch7-on-$i.data -- \
    timeout 30s target/profiling/snapclient-rs \
      --player alsa --mixer hardware:Master --soundcard hw:CARD=PCH,DEV=0 \
      tcp://192.168.8.100:1704
done

perl scripts/perf-symbol-stats.pl \
  --symbol 'flac_codec::decode::read_subframe|rusty_flac::decode::read_subframe' \
  --symbol 'flac_codec::decode::read_residuals|rusty_flac::decode::read_residuals' \
  --symbol 'FlacByteReader.*::read|FlacByteReader.*Read>::read|rusty_flac::bitio::BitReader.*::read' \
  --symbol 'FlacDecoder.*::decode|FlacDecoder.*Decoder>::decode|rusty_flac::decode::FrameDecoder::decode_frame_interleaved|rusty_flac::decode::FrameDecoder::decode_coded' \
  --symbol 'rusty_flac::decode::decorrelate|flac_codec::decode::read_subframe' \
  --symbol 'snapclient_rs::player::write_samples_to_output' \
  --symbol 'get_player_chunk_or_silence|snapcast_client::stream::Stream::get_player_chunk_or_silence' \
  --symbol 'memcpy' \
  --symbol 'malloc|calloc|cfree' \
  perf-profiling-batch7-on-{1..5}.data | tee docs/perf-symbol-stats-batch-7-on.txt

sudo taskset -c 2 perf stat -r 5 \
  -e task-clock,cycles,instructions,branches,branch-misses,cache-misses \
  -- timeout 30s target/profiling/snapclient-rs \
  --player alsa --mixer hardware:Master --soundcard hw:CARD=PCH,DEV=0 \
  tcp://192.168.8.100:1704 \
  2>&1 | tee docs/perf-stat-batch-7-on.txt
```

#### Batch 7 results and recommendation (`OFF` vs `ON`)

From `docs/perf-stat-batch-7-off.txt` vs `docs/perf-stat-batch-7-on.txt`:

- `task-clock`: `613.40 ms` -> `395.39 ms` (`-35.5%`)
- `cycles`: `1,005,593,852` -> `620,316,289` (`-38.3%`)
- `instructions`: `1,344,322,191` -> `486,168,843` (`-63.8%`)
- `branches`: `208,614,474` -> `77,087,176` (`-63.1%`)

Symbol-set interpretation (`docs/perf-symbol-stats-batch-7-{off,on}.txt`):

- `OFF` remains dominated by FLAC parser internals (`read_residuals`, `read_subframe`, byte-reader path).
- `ON` shifts hotspot share into the backend decode wrapper bucket while reducing copy/allocation medians (`memcpy`, `malloc|calloc|cfree`) on this workload.

Recommendation:

1. Keep `ON` (`snapcast-client/flac-rusty-decode`) as the preferred backend for this setup.
2. Continue gating changes primarily on absolute counters (`task-clock`, `cycles`) with symbol medians as secondary attribution.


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

## 8) FLAC decoder micro-benchmark

The FLAC benchmark generates a deterministic 48 kHz, 16-bit stereo fixture in
memory, checks decoded samples, and reports the median of five rounds for
each enabled decoder. No audio device or fixture file is required.

```bash
cargo bench -j 1 -p snapcast-client --bench flac_decode --features flac-rusty-decode
```

Omit the feature to benchmark only the default `flac-codec` backend. Fixture
generation and validation are outside the timed section; input cloning,
decoding and output allocation are included. Keep the toolchain, build flags,
workload and machine conditions the same when comparing changes. The synthetic
fixture is not a substitute for end-to-end profiling with real audio.

### Conversion, stream, median and clock-update benchmarks

Private helpers are benchmarked by ignored release-mode unit tests, avoiding
benchmark-only public APIs or runtime dependencies:

```bash
cargo test -j 1 -p snapcast-client --release --lib benchmark_ \
  --features flac-rusty-decode -- --ignored --nocapture --test-threads=1
```

This runs five rounds after warmup, sequentially:

- PCM16, padded PCM24, PCM32 and float32 conversion: 1,920 samples per operation,
  including output allocation; 10,000 operations per round.
- Stream reads: 960 stereo PCM16 frames with corrections -1, 0 and +1;
  preallocated input/output and a reset read cursor, excluding fixture allocation;
  20,000 operations per round.
- Median filtering: 200 deterministic values and centered windows of 1, 5 and
  100; 20,000 operations per round.
- Clock-offset updates: a rolling 200-sample history via `TimeProvider::set_diff_ms`,
  including the monotonic-clock read; 20,000 operations per round.

The standalone FLAC benchmark above covers decoder process loops. Fixtures and
buffers are generated in memory; normal test runs skip the four helper benchmarks.

### Recorded before/after reference (2027-01-02)

Environment: Linux aarch64, rustc 1.100.1, Cargo 1.100.1, release/bench defaults,
`-j 1`, no CPU affinity. Baseline production code: commit `7fbaa37`, with the
new benchmark harness added. Both columns use identical fixtures and commands
above. Values are the median of five rounds, **not performance guarantees**.

| Operation | Before | After |
| --- | ---: | ---: |
| PCM16 conversion (ns/op) | 305.89 | 246.45 |
| Padded PCM24 conversion (ns/op) | 676.85 | 698.83 |
| PCM32 conversion (ns/op) | 221.38 | 215.79 |
| Float32 conversion (ns/op) | 230.29 | 281.00 |
| Median, window 1 (ns/op) | 225.20 | 240.32 |
| Centered mean, window 5 (ns/op) | 632.22 | 353.89 |
| Centered mean, window 100 (ns/op) | 688.09 | 429.65 |
| Stream read, correction -1 (ns/op) | 85.32 | 86.26 |
| Stream read, correction 0 (ns/op) | 37.63 | 38.84 |
| Stream read, correction +1 (ns/op) | 84.58 | 88.83 |
| Clock-offset update (ns/op) | 270.87 | 275.22 |
| FLAC, default backend (us/frame) | 29.49 | 30.98 |
| FLAC, Rusty backend (us/frame) | 11.83 | 11.99 |

Retained optimization: select the boundaries of the centered window instead of
fully sorting all 200 values. This reduced window-5 time by **44.0%** and
window-100 time by **37.6%**. A regression test compares every window size against
a fully sorted reference, including duplicates and i64 extremes.

Conversion, stream reads, clock-update code and decoder code remain unchanged;
their differences illustrate run-to-run noise on this shared host. A trial
simplification of Rusty normalization measured 11.82 us/frame versus the
11.83 baseline and was reverted because it provided no convincing improvement.
The clock provider uses the unchanged simple-median path, not the optimized
centered-mean path. Do not attribute control-row fluctuations to this change.

Repeat paired runs on an otherwise idle machine before drawing broader
conclusions, and retain end-to-end `perf stat` checks for real workloads.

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

## 12) Tight one-run debug capture (journald)

Use this when you want one focused log capture that combines:

- `snapcast_client::connection=debug`
- `snapcast_client::controller=debug`
- `snapcast_client::stream=debug`
- `snapclient_rs::player=debug`

```bash
# 1) Set debug targets for the next service run
sudo -A systemctl set-environment RUST_LOG='info,snapcast_client::connection=debug,snapcast_client::controller=debug,snapcast_client::stream=debug,snapclient_rs::player=debug'

# 2) Restart to apply
sudo -A systemctl restart snapclient-rs.service

# 3) Capture only this invocation for ~90s
INVOCATION_ID="$(systemctl show -p InvocationID --value snapclient-rs.service)"
sudo -A timeout 90s journalctl --no-pager -o short-iso -f _SYSTEMD_INVOCATION_ID="$INVOCATION_ID" \
  | tee /home/ulf/data/snapcast-rs/alsa_buffer_tight.log

# 4) Restore environment
sudo -A systemctl unset-environment RUST_LOG
```

Quick triage filter:

```bash
rg -n 'WARN|ERROR|xrun|EPIPE|ESTRPIPE|disconnect|timed out|Hard sync|Resampling|ALSA buffer timing snapshot' \
  /home/ulf/data/snapcast-rs/alsa_buffer_tight.log
```

