# Changelog

## [Unreleased]

### Development

* **snapcast-client:** add a deterministic in-memory FLAC decoder benchmark comparing the default and optional Rusty backends
* **snapcast-client:** add manual release-mode benchmarks for PCM/float conversion, corrected stream reads, median filtering and clock-offset updates, and record before/after measurements in the profiling runbook
* **snapclient/snapserver:** add low-noise debug hot-path counters (1s aggregation) for client wire-chunk decode, playback callback fallback/mismatch, server PCM ingest, per-stream encode fanout, and per-session chunk routing

### Bug Fixes

* **logging:** raise release tracing compile-time filter from `release_max_level_info` to `release_max_level_debug` so `--logfilter ...:debug` is effective in release `snapclient-rs`/`snapserver-rs` binaries
* **snapclient-rs/tests:** fix shutdown integration test startup by removing obsolete `--logsink` CLI usage after `--logsink` option removal
* **snapcast-client/tests:** fix timeout-prone run-slot/time-sync tests by removing a cancellation test EOF wait that depended on handshake timeout behavior, and by replying to Hello with correlated `refers_to` in the TCP time-sync test
* **snapclient-rs:** forward `flac-rusty-decode` as a first-class `snapclient-rs` feature (`snapclient-rs/flac-rusty-decode` -> `snapcast-client/flac-rusty-decode`) and include `feature=flac-rusty-decode` in `snapclient-rs -V` compile-time option reporting
* **snapcast-client:** emit per-second stream stats debug logs under target `snapcast_client::stream` (instead of `Stats`) so `--logfilter "*:info,snapcast_client::stream:debug"` works as documented
* **snapcast-client/controller:** send `Hello` via request/response semantics (matching upstream), keep a temporary compatibility fallback for legacy servers that do not correlate `ServerSettings` to Hello via `refers_to` (planned removal after server-side legacy behavior is dropped), increase Hello timeout from 5s to 15s for slower startup conditions, and include explicit handshake-timeout context in disconnect reasons
* **logging:** switch `snapclient-rs` and `snapserver-rs` startup logging initialization to a shared journald-first tracing setup with `RUST_LOG` defaults, `tracing-log` bridge forwarding, and stderr fallback when journald is unavailable
* **snapclient-rs CLI:** remove `--logsink`; sink selection now comes from journald availability with stderr fallback, and runtime filtering remains controlled by `RUST_LOG`/`--logfilter`
* **snapclient-rs/player:** remove tracing calls from real-time audio callback/write paths and replace callback-side diagnostics with atomic counters flushed periodically from a non-callback reporting thread
* **snapcast-client/snapclient-rs:** add targeted debug tracing for stream read disconnects, ALSA delay/buffer timing snapshots, adaptive ALSA ratio updates, and EPIPE/ESTRPIPE recovery details to simplify snapserver→snapclient and ALSA buffer-path troubleshooting

### Performance Improvements

* **snapcast-client:** replace full sorting with boundary selection for centered median-window means, preserving rounding and duplicate handling with sorted-reference regression coverage
* **snapcast-client:** reduce FLAC decoder hot-path overhead by specializing 8-bit PCM normalization, avoiding per-sample output appends in the `rusty_flac` backend via pre-sized chunk writes, and eliminating redundant buffered-input clones on pending-frame retry paths
* **snapcast-client:** reduce connection-path allocation churn by preserving `FrameReader` payload-buffer capacity across disconnect/error resets, pre-sizing the buffered-message queue to backlog limits, and removing one redundant backlog-capacity check in `send_request`'s receive loop
* **snapcast-client:** reduce controller hot-path overhead by reserving audio-channel capacity before sample conversion (`try_reserve`) to avoid wasted conversion on full queues, rewriting `samples_to_f32` conversion loops to pre-sized direct writes (instead of iterator `collect()` chains), and trimming one redundant clone in `Hello` construction
* **snapcast-client:** reduce drift-buffer hot-path overhead in `DoubleBuffer` by reusing an internal scratch vector for median/centered-mean calculations (instead of per-call allocation), adding direct fast paths for 1-/2-element buffers, and tightening full-buffer eviction checks to exact-capacity matches
* **snapcast-client:** reduce `SnapClient` setup/runtime overhead by moving one-shot `ClientConfig`/event/audio senders into `run()` (instead of cloning) and reusing a test payload scratch buffer in TCP frame-header helpers to avoid per-frame temporary allocations
* **snapcast-client/resampler:** reduce hot-path overhead by caching decode metadata (`sample_size`, `frame_size`, decode mode) at construction, tightening interleaved decode loops with fixed-size chunk iterators, removing a redundant bridge scratch-size branch in `process_available`, and pre-reserving pop-buffer growth in `pop_output_f32`
* **snapcast-client/stream:** reduce playback-loop overhead by caching nominal sample rate as `f64` for correction math, pre-sizing the chunk queue for bursty delivery, tightening ±1 frame-correction copy paths with precomputed byte offsets, and short-circuiting silence fill on empty output slices
* **snapcast-client/time-provider:** reduce sync-update overhead by replacing internal atomic diff storage with plain `i64` under `&mut self`, precomputing microsecond float bounds for ms→usec conversion, and simplifying median-update assignments/reset reads
* **snapclient-rs/player:** reduce playback hot-loop overhead by precomputing sample-decode plans per backend run (instead of per-callback format branching), trimming extra stream-lock acquisition before resampler fill paths, and preallocating playback-resampler input blocks from known `input_frames` sizing
* **snapclient-rs/cli:** reduce CLI setup overhead by avoiding lowercase-allocation for mixer-mode parsing (`eq_ignore_ascii_case`), pre-sizing compile-option collection, using direct `into()` for static server defaults, and trimming a few URL/port parse error-path formatting allocations
* **snapclient-rs/logging:** reduce logging setup/filter overhead by building log directives in one string pass (instead of collect+join), simplifying case-insensitive tag normalization via one optional lowercase pass plus table match, and factoring sink initialization through a shared writer helper
* **snapclient-rs/main:** reduce startup/shutdown allocation churn by returning borrowed mixer-spec strings for non-hardware modes, reusing a single status-format buffer for Linux volume notifications, moving encryption PSK out of CLI state without cloning, and waiting for the event-handler task during shutdown
* **snapclient-rs/mixer:** reduce mixer-path overhead by parsing mode names case-insensitively without lowercase allocation, caching ALSA mixer/control metadata in the hardware backend, and skipping redundant hardware writes when volume/mute state is unchanged

### Documentation

* **client parity:** update the device-listing and `--soundcard` comparison to reflect Linux ALSA-default `--list` behavior and CPAL listing via `--player cpal`
* **client parity:** update logging parity notes for journald-first initialization, `RUST_LOG` defaulting, and `--logsink` removal
* **snapclient-rs CLI:** match the reference client's Linux `--list` behavior by listing ALSA PCM hints by default and listing CPAL configurations with `--player cpal --list`
* **systemd docs:** add `Environment="RUST_LOG=info"` and `StandardError=journal` to `snapclient-rs` service examples so journald captures runtime logs and panic output
* **systemd docs:** switch `snapclient-rs` unit `ExecStart` examples to safe environment expansion form (`$SNAPCLIENT_SERVER_URL $SNAPCLIENT_ARGS`) to avoid passing all CLI flags as one argument token
* **snapclient buffers:** add `docs/snapclient-buffers.md` with an implementation-grounded explanation of stream buffers, `--latency` behavior, hard/soft sync thresholds, and Mermaid state/sequence diagrams for interpreting `Hard sync` log entries; plus a Raspberry Pi jitter-minimization section with concrete verification/tuning commands, a 3-command `pmap`/`smaps_rollup`/`ps` memory split mini-check with findings/recommendations guidance, and an English "Post-hw A/B next steps" section for system-level jitter reduction after `plughw` vs `hw` validation
* **wifi tuning:** add `scripts/wifi-band-switch.pl` to switch a Wi-Fi client between 2.4 GHz and 5 GHz APs for one SSID via `nmcli`, and document usage in `docs/snapclient-buffers.md`
* **wifi tuning:** add explicit recommendation/command in `docs/snapclient-buffers.md` to switch back to 2.4 GHz when 5 GHz is unstable at the client location
* **wifi tuning:** document a one-liner in `docs/snapclient-buffers.md` to print the currently connected SSID via `nmcli`
* **wifi tuning:** adapt `scripts/wifi-band-switch.pl` for ifupdown/systemd-style setups by switching AP band selection to `wpa_cli` (instead of NetworkManager `nmcli`), and update `docs/snapclient-buffers.md` with `wpa_cli` SSID lookup plus `--ssid`-optional usage
* **wifi tuning:** add a tiny `--list` fallback in `scripts/wifi-band-switch.pl` for limited scan permissions by using cached `wpa_cli` results and `iw` current-link data when active scan triggering fails
* **wifi tuning:** restore and document WLAN interface-name discovery (`iw dev | awk '$1=="Interface"{print $2}'`) in `docs/snapclient-buffers.md` before SSID lookup
* **wifi tuning:** refine the SSID lookup command in `docs/snapclient-buffers.md` to support a `BAND` option (`5` or `2.4`) and list matching SSIDs from `wpa_cli scan_results`
* **wifi tuning:** make the SSID-by-band command in `docs/snapclient-buffers.md` robust by parsing `wpa_cli scan_results` as tab-separated output and add a direct `iw dev <iface> link` fallback to verify current SSID/frequency
* **snapclient buffers:** add a manual `RUST_LOG` run command in `docs/snapclient-buffers.md` for `hw:CARD=PCH,DEV=0` debugging (`snapcast_client::stream=debug`, `snapclient_rs::player=debug`) after stopping the system service
* **snapclient buffers:** add explicit post-run next steps in `docs/snapclient-buffers.md` for same-device `hw` validation (RT scheduling with `chrt`, `/proc/asound` status watch, and `dmesg`/journal warning capture)
* **snapclient buffers:** add higher RT-priority troubleshooting commands in `docs/snapclient-buffers.md` (example `chrt -f 75` plus `chrt -p` verification)
* **profiling:** add a one-run journald capture recipe in `docs/snapclient-profiling.md` to collect `connection`/`controller`/`stream`/`player` debug logs for a single `snapclient-rs` invocation and a matching quick-triage `rg` filter

## [0.19.0-ibiscum.3]

### Documentation

* **snapcast-client/snapclient-rs/docs:** clarify time-sync completion logs by labeling the value as `monotonic_offset_ms` (instead of ambiguous `diff_ms`) and document that this is a monotonic-clock offset, so large values across hosts can be expected
* **feature-matrix:** refresh `docs/feature-matrix.md` against current crate feature definitions, adding missing rows for `snapcast-client/adaptive-resampling`, `snapcast-client/flac-rusty-decode`, `snapclient-rs/alsa-backend`, and `snapcast-tests/alsa-backend`
* **feature-matrix:** document that entries are Cargo build-time features (not runtime CLI options), and clarify that `flac-rusty-decode` must be enabled from `snapclient-rs` as forwarded dependency feature `snapcast-client/flac-rusty-decode`
* **snapclient-raspberry-pi:** document feature-set build commands for `snapclient-rs` including `mdns`, `f32lz4`, `resampler`, `adaptive-resampling`, `alsa-backend`, and forwarded `snapcast-client/flac-rusty-decode`, with working optimized flags that keep `target-cpu` in `RUSTFLAGS` and set `codegen-units=1` + `lto=thin` via `CARGO_PROFILE_RELEASE_*` env vars (to avoid proc-macro `-C lto` failures), plus an explicit Raspberry Pi 4 Model B (Rev 1.5) variant (`target-cpu=cortex-a72`, `target-feature=+crc,+crypto`)
* **systemd docs:** resolve transport and permission inconsistencies in `docs/snapcast-systemd-user-service.md` by making TCP (`tcp://...:1704`) the default client service target unless websocket is explicitly enabled, and by standardizing FIFO examples on `mkfifo -m 0660`

## [0.19.0-ibiscum.2]

### Performance Improvements

* **snapclient-rs:** reduce ALSA playback hot-loop overhead by acquiring typed ALSA I/O handles once per stream start and reusing them across period writes instead of calling `io_f32`/`io_i32`/`io_i16` every iteration
* **snapcast-client/snapclient-rs:** reduce FLAC/copy-path overhead by removing per-chunk header+frame concatenation in FLAC decode (stream header and chunk are now read without building a temporary merged buffer), and avoid unconditional full-buffer zeroing in sample conversion by zero-filling only unwritten output tail
* **snapcast-client:** improve FLAC decode hot-path throughput by caching per-stream conversion parameters (bytes/sample + scale), pre-reserving decode scratch from STREAMINFO max-block-size hints, and reserving output capacity from decoded PCM length before f32 conversion
* **snapcast-client:** coalesce tiny non-prefixed FLAC chunks after initial decode failures by buffering and retrying decode on accumulated frame bytes, reducing repeated parser-entry overhead on small-chunk cadence while preserving existing decode-failure behavior for input buffers
* **snapcast-client:** add a feature-gated alternative FLAC decode backend (`snapcast-client/flac-rusty-decode`) using a persistent `rusty_flac::FrameDecoder` state for chunked frame decoding, enabling backend A/B profiling without changing default behavior

### Documentation

* **profiling:** add a reusable Perl helper script (`scripts/perf-symbol-stats.pl`) to aggregate mean/median/min/max symbol percentages across multiple `perf record` captures, and document usage in the profiling runbook
* **profiling:** add an expanded FLAC-internal symbol-tracking command (`read_subframe`/`read_residuals`/`FlacByteReader::read` plus copy/allocation symbols) to the profiling runbook for next-pass median comparisons
* **profiling:** document concrete interpretation and priority recommendations from `perf-symbol-stats-3.txt` (runs 6..10), highlighting FLAC internal decode as the dominant hotspot class and `write_samples_to_output` as currently low priority
* **profiling:** document a canonical stable-regex 5+5 comparison command and companion `perf stat -r 5` command (absolute counters) for consistent future before/after profiling batches
* **profiling:** adjust runbook conclusion to reflect recent 5-run results: FLAC internals remain dominant, copy/allocation trends improved, and canonical symbol medians should be paired with `perf stat -r 5` absolute counters
* **profiling:** add recommendations from the first canonical batch (`perf-symbol-stats-batch-1.log` + `perf-stat-batch.txt`): keep FLAC internals as primary target, treat copy/allocation as secondary, and gate changes on both symbol medians and absolute `perf stat -r 5` counters
* **profiling:** add a concrete low-risk FLAC proposal to the runbook (coalesce tiny non-prefixed frame chunks before decode) with validation criteria tied to canonical symbol medians and `perf stat -r 5`
* **profiling:** consolidate the runbook around successful, retained FLAC/ALSA improvements and explicitly de-prioritize the unsuccessful threshold-gated FLAC buffering proposal
* **profiling:** add batch-6 `flac-codec` vs `rusty_flac` A/B findings to the runbook with an explicit recommendation to prefer `rusty_flac` on this workload based on absolute-counter wins
* **profiling:** add paired batch-7 OFF/ON command blocks with backend-neutral (`flac_codec` + `rusty_flac`) symbol regexes for apples-to-apples hotspot attribution
* **profiling:** add batch-7 OFF/ON comparison results and recommendation to keep `snapcast-client/flac-rusty-decode` as preferred backend on this workload

## [0.19.0-ibiscum.1]

### Bug Fixes

* **snapclient-rs:** activate feature-gated adaptive resampling on the CPAL playback path (not only ALSA), keep fixed resampling as the `resampler` fallback when `adaptive-resampling` is disabled, and avoid feature-combination dead-code warnings
* **snapclient-rs:** make ALSA direct-device playback robust by auto-negotiating output format (`FLOAT_LE` -> `S32_LE` -> `S16_LE`), preferring `S32_LE` over `S16_LE` when float is unsupported, and converting f32 mix output to the negotiated integer format before write
* **snapclient-rs:** make `--mixer` mode parsing case-insensitive again (`software|hardware|script|none`) and add regression coverage for mixed-case mode names with parameters
* **snapclient-rs:** harden CLI mixer parsing by tolerating whitespace around `--mixer <mode>:<param>`, include `feature=adaptive-resampling` in `--version` compile-time option reporting, and simplify legacy host/port fallback handling without changing behavior
* **snapclient-rs:** make `--logfilter` parsing more consistent by treating a single level token (for example `info`) as `*:info`, rejecting empty tags (`:info`) with explicit diagnostics, and adding targeted logging regressions
* **snapclient-rs:** preserve explicit/unknown `--logfilter` target casing while keeping alias matching case-insensitive, reduce per-directive lowercase allocations in log-filter normalization, and document the full built-in log-tag alias table
* **snapclient-rs:** normalize `--list --player` backend names case-insensitively (`cpal`/`alsa`/`coreaudio`) so uppercase aliases do not trigger inconsistent "Unknown player" fallback notices
* **snapclient-rs:** optimize startup/listing internals by avoiding temporary startup endpoint string formatting, moving `ClientSettings` fields into `ClientConfig` with fewer clones, deduplicating mDNS browse shutdown cleanup, and avoiding repeated CPAL device-id lookups during Linux device listing
* **snapclient-rs:** align ALSA hardware-mixer fallback selection with documented priority (`Master` → `Speaker` → `PCM` → `Headphone`) and make control-name matching case-insensitive when selecting requested mixer controls
* **snapclient-rs:** keep `Digital` in ALSA hardware-mixer fallback candidates (for cards exposing digital-only controls), update documented fallback order to include it (`Master` → `Speaker` → `Digital` → `PCM` → `Headphone`), and add regression coverage
* **snapcast-proto/tests:** add BaseMessage-header regression coverage that `read_from` preserves declared payload sizes verbatim (including `u32::MAX`), keeping size-limit enforcement responsibility in upper-layer payload decoders
* **snapcast-proto:** add `BaseMessage::from_slice` for efficient header decoding from contiguous frame buffers (without requiring a caller-managed reader), with regression coverage for trailing-byte acceptance and short-header IO errors
* **snapcast-proto/tests:** strengthen `ClientInfo` payload regressions by covering missing-required-field permutations, wrong JSON field types, and strict reader consumption that leaves trailing bytes untouched for subsequent frame parsing
* **snapcast-proto:** improve `ClientInfo` payload ergonomics and hot-path reuse by deriving `Eq`, adding `from_slice` for contiguous length-prefixed payload decoding, and adding `to_wire_bytes` so callers can serialize once and reuse bytes for size/write paths; include focused regressions for byte-equivalence and trailing/short slice behavior
* **snapcast-proto:** align `CodecHeader` payload ergonomics with other message payloads by adding `from_slice` and `to_wire_bytes`, reusing serialized bytes in `write_to`, and adding regressions for byte-equivalence plus trailing/short slice decode behavior
* **snapcast-proto:** keep `CodecHeader::to_wire_bytes` convenience while restoring `CodecHeader::write_to` direct streaming writes to avoid temporary buffer allocation on hot writer paths
* **snapcast-proto:** align `Error` payload ergonomics with other message payloads by adding `from_slice` and `to_wire_bytes`, plus regressions for byte-equivalence, trailing-byte reader boundaries, short-slice decode errors, and writer IO-error propagation
* **snapcast-proto:** micro-optimize `Error` payload encoding by preallocating exact wire-size capacity in `to_wire_bytes` and sharing one internal write path between `write_to` and `to_wire_bytes` to prevent encode-path drift
* **snapcast-proto:** enforce `BaseMessage.size` ↔ provided payload-length consistency in message-factory deserialization (new explicit `PayloadSizeMismatch` error), with regressions for strict and non-strict decode paths
* **snapcast-proto:** optimize and deduplicate message-factory payload handling by centralizing payload wire-size/encode dispatch on `MessagePayload`, preallocating payload buffers in `serialize` from computed wire size, and using `from_slice` fast paths for non-strict decode on payload types that support it
* **snapcast-proto:** align `Hello` payload ergonomics with other message payload types by adding `from_slice` and `to_wire_bytes`, with regressions for byte-equivalence, trailing-byte acceptance, short-slice IO errors, and reader-consumption boundaries
* **snapcast-proto:** micro-optimize `Hello` payload handling by preallocating exact wire-size capacity in `to_wire_bytes` and adding a borrowed `unique_id_cow` path to avoid allocation when `instance == 1`
* **snapcast-proto:** tighten `message::mod` consistency around message-type mapping and custom protocol edges by asserting the 8/9 boundary behavior in tests and adding explicit `CustomMessage::new(9, ..)` regression coverage
* **snapcast-proto:** align `ServerSettings` payload ergonomics with other JSON message payloads by adding `from_slice` and `to_wire_bytes`, with regressions for byte-equivalence, trailing-byte acceptance, short-slice IO errors, and reader-consumption boundaries
* **snapcast-proto:** micro-optimize `ServerSettings::to_wire_bytes` by preallocating exact wire-size capacity before JSON framing to reduce transient reallocations
* **snapcast-proto:** align `Time` payload ergonomics with other message payloads by adding `from_slice` and `to_wire_bytes`, with regressions for byte-equivalence, trailing-byte acceptance, short-slice IO errors, and reader-consumption boundaries
* **snapcast-proto:** simplify `Time` default construction by deriving `Default` and reusing it in `Time::new`, removing redundant manual default implementation without behavior changes
* **snapcast-proto:** align `WireChunk` payload ergonomics with other message payloads by adding `from_slice` and `to_wire_bytes`, with regressions for byte-equivalence, trailing-byte acceptance, short-slice IO errors, and reader-consumption boundaries
* **snapcast-proto:** tighten `message::wire` consistency by clarifying module scope docs (including JSON helpers) and adding regressions that `read_json` preserves trailing bytes and `write_json` correctly propagates writer I/O failures
* **snapcast-proto:** micro-optimize `message::wire::write_json` by serializing via `serde_json::to_vec` and writing bytes directly (same wire format), with a regression to lock byte-for-byte equivalence against `write_string(serde_json::to_string(...))`
* **snapcast-proto:** strengthen `f32lz4` wire/crypto contract regressions by asserting exact magic/marker bytes, PSK sensitivity for HKDF key derivation, and precise nonce/ciphertext section splitting for encrypted chunks
* **snapcast-proto:** tighten top-level crate contract regressions in `lib.rs` by asserting stable protocol/default identity constants (versions, bind/mdns/client/server/default PSK) and ensuring encrypted codec alias stays distinct from plain `f32lz4`
* **snapcast-proto:** optimize `lib.rs` default sample-format contract test by removing `format!` allocation and validating `DEFAULT_SAMPLE_FORMAT_STRING` via parsed components against `DEFAULT_SAMPLE_FORMAT`
* **snapcast-proto:** strengthen `SampleFormat` parsing/math regressions by asserting per-field `0`/`*` equivalence, negative-number parse errors, and explicit `is_initialized` behavior when any single field is non-zero
* **snapcast-proto:** micro-optimize `SampleFormat::from_str` by replacing `split(...).collect::<Vec<_>>()` with iterator-based parsing to avoid temporary allocation while preserving existing parse/error behavior
* **snapcast-proto:** strengthen `status` regressions by covering case-insensitive known `StreamStatus` deserialization, `Snapserver::default` protocol-version contract, and full legacy snake_case alias parsing for `StreamProperties` capability fields
* **snapcast-proto:** micro-optimize `StreamStatus` deserialization by decoding status text as `Cow<'_, str>` instead of owned `String`, avoiding allocation on common serde paths while preserving mapping behavior
* **snapcast-proto:** strengthen monotonic clock regressions in `time.rs` by adding an explicit advancement test (`now_usec` increases over short real-time intervals) in addition to non-decreasing checks
* **snapcast-proto:** strengthen `Timeval` regressions in `types.rs` by asserting reader boundary behavior (trailing bytes remain unread) and valid `from_usec` i32-second boundary round-trips at max/min accepted microsecond values
* **snapcast-proto:** apply `Timeval` micro-optimizations in `types.rs` by inlining tiny hot-path helpers (`from_usec`, `to_usec`, `read_from`, `write_to`) and using `i64::from(...)` conversions for arithmetic consistency
* **snapcast-proto:** strengthen property coverage in `tests/prop_messages.rs` by asserting that `factory::deserialize` always returns explicit `PayloadSizeMismatch` errors when header-declared payload size differs from actual bytes
* **snapcast-proto:** reduce maintenance risk in `tests/prop_messages.rs` by factoring repeated `MessagePayload` variant assertions into one helper macro while keeping property behavior unchanged
* **snapcast-proto:** strengthen property coverage in `tests/prop_sample_format.rs` by asserting per-field `0`/`*` sentinel equivalence for `rate`, `bits`, and `channels` across randomized valid triplets
* **snapcast-proto:** reduce maintenance duplication in `tests/prop_sample_format.rs` by introducing a shared parse-success helper used across wildcard/zero and decimal-triplet property assertions
* **snapcast-proto:** tune `prop_sample_format` generators for faster property runs by reweighting common decimal/wildcard cases and reducing expensive unicode/signed token lengths while preserving malformed-edge coverage branches
* **snapcast-proto:** strengthen `prop_wire` framing invariants by asserting both `deserialize` and `deserialize_strict` return explicit `PayloadSizeMismatch` errors whenever `BaseMessage.size` differs from supplied payload length
* **snapcast-proto:** reduce maintenance duplication in `tests/prop_wire.rs` by introducing a shared payload-variant assertion macro and using it across repeated frame round-trip checks (`Time`, `CodecHeader`, `Error`, `WireChunk`)
* **snapcast-client:** reduce per-frame allocation churn in TCP receive decoding by reusing `FrameReader` payload storage across frames, and avoid temporary address-string allocation on connect by using tuple-based `TcpStream::connect`
* **snapcast-client:** simplify WS binary-frame decoding by delegating full payload-size/consumption validation to `factory::deserialize_strict`, removing duplicated manual payload-length checks in the websocket receive path
* **snapcast-client:** cache built rustls `ClientConfig` in WSS connections so reconnects reuse loaded native/PEM trust material instead of rebuilding TLS config on every `connect`
* **snapcast-client:** optimize F32LZ4 decode hot path by reusing an internal decompression scratch buffer across chunks (instead of allocating a fresh output buffer per decode), with regression coverage for mixed chunk sizes and capacity stability
* **snapcast-client:** optimize FLAC decode hot paths by precomputing PCM→f32 scaling once per decode, writing converted samples into pre-sized output buffers, and simplifying decode-input selection to direct slices (no `Cow`), with targeted regressions for output overwrite/length and trailing-partial-byte handling
* **snapcast-client:** micro-optimize RIFF parsing in the PCM decoder by using fixed-size chunk extraction for per-chunk headers/`fmt` bodies, switching odd-chunk checks to `is_multiple_of`, and aligning `PcmDecoder::new` with `Default` construction
* **snapcast-client:** simplify null decoder internals by aligning constructor/default usage, relying on the decoder trait’s default PCM output encoding, and keeping passthrough-empty regression assertions in `assert_eq!` style
* **snapcast-client:** optimize Opus decode hot path by reusing the caller-provided output buffer instead of allocating a fresh output vector per frame, and cache channel count in decoder state to avoid repeated channel conversions during decode
* **snapcast-client:** optimize Vorbis decode hot path by reusing interleaved f32 scratch/output buffers across packets, and simplify header parsing ownership by returning `SampleFormat` from the parser while attaching header bytes as decoder `extra_data` at construction; include focused capacity-stability regressions for successful decode loops
* **snapcast-client:** simplify configuration model maintenance by deriving structural equality for nested settings types, reducing clone-regression assertions to whole-struct equality, and centralizing repeated default literals for `ClientSettings`/`PcmDevice`
* **snapcast-client:** optimize controller wire-chunk handling by moving decoded payload bytes directly into stream chunks (avoiding per-chunk data cloning) and skipping PCM→f32 conversion when the audio frame channel is already full, with focused regression coverage for full-queue behavior
* **snapcast-client:** optimize encrypted chunk decrypt hot paths by adding `ChunkDecryptor::decrypt_into` for caller-managed output-buffer reuse with early minimum-length rejection, and switch F32LZ4 decryption to reuse decoder-owned decrypt scratch storage; include focused regressions for decrypt-into output/capacity behavior
* **snapcast-client:** optimize `DoubleBuffer` median hot paths by using `select_nth_unstable` for simple/fallback median selection (`mean_count <= 1` or insufficient samples) while retaining full-sort behavior only for centered-window mean calculations
* **snapcast-client:** optimize resampler decode hot paths by dispatching to mode-specific decode loops (avoiding per-sample mode branching), using precomputed normalization scales for integer PCM decode, and micro-cleaning SPSC bridge block resize calls to run only when buffer length actually differs
* **snapcast-client:** optimize stream playback hot paths by caching stream frame-size/sample-rate geometry, caching per-chunk complete-frame counts, and deduplicating chunk-read loops behind one internal helper used by normal and correction scratch reads; include focused regressions for trailing-byte frame accounting and cached geometry invariants
* **snapcast-client:** simplify `TimeProvider` hot-path state updates by introducing a shared sync-history expiry constant, unifying sample insertion/median derivation into one path, and using the atomic diff value as the single source of truth for conditional median-store updates
* **snapcast-client/tests:** improve ignored snapserver integration tests by using unique temp FIFO/config paths per run, replacing fixed startup sleeps with bounded TCP readiness polling, and deduplicating repeated hello/recv setup through shared async helpers
* **snapcast-client/tests:** optimize codec-header property fuzz throughput by replacing uniform 0..4KiB payload sizing with weighted 0..2KiB buckets plus parser-boundary lengths (RIFF/Ogg/STREAMINFO/Opus cut points), while preserving arbitrary-byte coverage and prefix-forced deep parse paths

### Documentation

* **docs:** add setup troubleshooting guidance for ALSA soundcard/mixer selection on Intel PCH analog output, including recommended `plughw:CARD=PCH,DEV=0` + hardware-mixer fallback order (`Master` → `Speaker` → `Digital` → `PCM` → `Headphone`), a dedicated mixer-mode section (`software`/`hardware`/`none`), a Snapweb checklist for group assignment, mute/volume, and active stream/source selection, and a concise note on when to enable `resampler` vs `adaptive-resampling`
* **docs:** extend the snapclient profiling runbook (`docs/snapclient-profiling.md`) with concrete flamegraph generation from recorded perf captures (`perf.data.1`/`perf.data.2`), include resulting SVG artifacts in `docs/` (`docs/flamegraph-plughw.svg`/`docs/flamegraph-hw.svg`) with inline display, add inline display for the new prebuilt-binary run artifact (`docs/flamegraph-hw-new.svg`), and document exact `perf report`/`perf diff` analysis commands plus quick-readout and ranked optimization recommendations for `perf-hw-new.data`

## [0.18.0-ibiscum.2]

### Features

* **snapcast-server/snapserver-rs:** add a feature-gated `rusty_flac` backend exposed as `--codec flac-rusty` (wire codec negotiation remains `flac`), including encoder selection wiring and compile-time feature forwarding

### Bug Fixes

* **snapcast-client:** make FLAC chunk decoding compatible with `rusty_flac` frame streams by decoding chunk payloads through `flac-codec` file-mode decode with the negotiated STREAMINFO header, and add focused regression coverage for streaming `rusty_flac` frame chunks
* **build:** refresh workspace dependency floor constraints and lockfile to current Rust 1.100.1-compatible releases, including breaking dependency-line bumps (`mdns-sd 0.23.1`, `rtrb 0.4.1`, `rusty_flac 0.7.0`, `tower-http 0.7.1`) plus patch/minor updates (`tokio 1.55.0`, `serde 1.0.230`, `socket2 0.6.7`)
* **snapcast-server:** restore encoder trait buffering metadata support (`pending_frames`) and first-sample timestamp backdating helper used by stream chunk emission, with regression tests for offset and saturation behavior
* **tests:** fix duplicate `mod tests` collisions in `snapcast-server`/`snapcast-proto` and remove an obsolete stream-status serde expectation so test modules compile consistently
* **build:** fix workspace internal crate resolution for prerelease versioning by aligning internal dependency versions with `0.18.0-ibiscum.2` and restoring workspace-path wiring for `snapcast-proto` in server/client crates
* **snapcast-client/tests:** add regression coverage that `send_request` fails with an explicit backlog-full error after buffering 64 non-matching replies, while preserving buffered message order for subsequent `recv` calls
* **snapcast-client/tests:** add websocket regression coverage that rejects frames whose header declares payload size above `DEFAULT_MAX_PAYLOAD_SIZE` (even when the websocket message itself fits the transport size limit)
* **snapcast-client/tests:** add WSS TLS-config regressions for empty PEM certificate files, ensuring explicit `no certificates found` failures for both server-CA and client-certificate-chain inputs
* **snapcast-client/tests:** add F32LZ4 decoder regressions for invalid encryption marker rejection and missing decoded-size-prefix chunk rejection, preserving prior decoder state/input on failure
* **snapcast-client/tests:** add FLAC decoder regression coverage that failed `set_header` reconfiguration preserves the previously active decoder state for subsequent chunk decoding
* **snapcast-client:** align FLAC STREAMINFO validation with the codec spec by rejecting invalid `bits_per_sample` values outside `4..=32`, with regression coverage for malformed 1-bit headers
* **snapcast-client/tests:** add PCM RIFF parser regression coverage for odd-sized chunk handling when the required padding byte is missing
* **snapcast-client:** resolve Opus decoder header-format inconsistency by rejecting pseudo-headers that declare non-16-bit samples (decoder output is PCM16), with regression coverage
* **snapcast-client:** tighten Vorbis identification-header validation by rejecting non-zero Vorbis version values and align decoder docs with f32 output behavior
* **snapcast-client:** fix controller 24-bit PCM-to-f32 conversion to honor the protocol’s padded 4-byte sample layout and ignore noisy padded high bytes, with regression coverage
* **snapcast-client/tests:** fix encryption-gated crypto test helper by removing an undeclared/unused `AtomicU64` reference so `--features encryption` test builds compile and execute
* **snapcast-client/tests:** add double-buffer regression coverage that `median` fallback paths (`mean_count` 0/1/>len) keep using the documented upper-middle value for even-length samples
* **snapcast-client/tests:** add run-loop regression coverage that canceling an in-progress `run()` still consumes the one-shot run slot (`run() already called` on next invocation)
* **snapcast-client:** update WSS TLS configuration to non-deprecated rustls provider/config builders (`builder_with_provider` + aws-lc-rs provider) and remove deprecated ring-provider test setup warnings
* **snapcast-client:** align stream hard-sync docs with implemented multi-threshold retrigger logic and add regression coverage that full-silence hard-sync keeps hard-sync mode active without consuming chunk frames
* **snapcast-client:** optimize stream correction/hard-sync hot paths by caching mini-median per call, reducing repeated hard-sync chunk computations, adding ±1 correction fast paths, and avoiding `read_with_correction` scratch-buffer moves; add focused correction micro-regression coverage for progress and scratch-capacity stability
* **snapcast-client:** optimize resampler hot paths by deduplicating PCM decode logic across fixed/adaptive paths, precomputing decode mode once per call, replacing per-sample output-byte extension with pre-sized writes, removing extra SPSC bridge block copy, and adding micro-loop regressions for output/scratch capacity stability
* **snapcast-client/tests:** add `TimeProvider` regressions for reset-state clearing and explicit `set_diff_ms` rejection at the `i64::MAX` boundary (matching documented exclusive upper-bound behavior)
* **snapcast-client:** optimize `TimeProvider` hot path by centralizing sample recording timestamps, fast-pathing first-sample median updates, and skipping redundant atomic writes when the computed median is unchanged
* **snapcast-client:** optimize FLAC decoder hot paths by reusing header-prefix and decoded-PCM scratch buffers, converting PCM→f32 directly into caller-provided output storage, adding 16/24/32-bit fast-path sample conversion, and adding micro-loop regressions for decode scratch/output capacity stability
* **snapcast-tests:** add feature-gated end-to-end audio round-trip coverage for server codec `flac-rusty` to verify server/client interoperability in the integration harness
* **snapserver-rs:** make librespot source validation and metadata parsing consistent by rejecting partial credentials (`username`/`password` must be provided together), restricting track-title extraction to `librespot_playback::player` loaded lines, trimming extracted titles, and adding targeted regression tests
* **snapserver-rs:** make shared stream PCM pumping surface non-EOF read failures with explicit warnings (while keeping EOF restart behavior), and add regression tests for chunk payload forwarding, timestamp-step consistency, and paced first-chunk emission semantics
* **snapserver-rs:** harden pipe-stream chunk sizing by rejecting `usize` overflow instead of saturating to a misleading size, and add regression tests for overflow and zero-frame-size validation
* **snapserver-rs:** harden process-stream chunk sizing by rejecting `usize` overflow instead of saturating to a misleading size, and add regression tests for overflow and zero-frame-size validation
* **snapserver-rs:** harden TCP-stream chunk sizing by rejecting `usize` overflow instead of saturating to a misleading size, and add regression tests for overflow and zero-frame-size validation
* **snapserver-rs:** harden stream URI parsing by rejecting malformed query tokens that are not `key=value`, and fix percent-decoding to validate UTF-8 so non-ASCII path/query values decode correctly
* **snapserver-rs:** harden stream URI query parsing by percent-decoding parameter keys consistently with values and rejecting empty keys, with regression tests for encoded keys and malformed `=value` tokens
* **snapserver-rs:** harden AirPlay chunk-parameter computation by centralizing validation and checked arithmetic, and add regression tests for invalid formats, upper-bound behavior, and expected 20ms chunk sizing
* **snapserver-rs:** harden file-stream chunk parameter math by rejecting chunk-size and pacing-duration overflows (instead of saturating), and add regression tests for zero frame size plus architecture-aware upper-bound behavior
* **snapserver-rs:** make bearer-header parsing standards-aligned by accepting case-insensitive `Bearer` schemes with flexible whitespace while still rejecting missing/extra authorization parts, with focused auth regression tests
* **snapserver-rs:** make stream config source parsing consistent by trimming source values and ignoring blank `source` entries, so empty values do not override defaults, with regression tests for blank/mixed source lists
* **snapserver-rs:** make TCP control JSON-RPC unknown-method handling notification-safe by only replying with `Method not found` when a request id is present, with regression tests for missing and explicit `null` ids
* **snapserver-rs:** align HTTP/WebSocket unknown-method handling with JSON-RPC notification semantics by emitting `Method not found` only when request ids are present, with regression tests for missing and explicit `null` ids
* **snapserver-rs:** make JSON-RPC required-string parameter errors precise by distinguishing missing fields from wrong-typed values (`invalid '<field>': expected string`), with regression tests for non-string `id` and `token` inputs
* **snapserver-rs:** harden startup stream chunk sizing by validating computed non-FLAC 20ms frame counts before reader startup (rejecting too-low sample rates and overflow), with unit tests for FLAC fixed sizing, standard PCM sizing, and low-rate rejection
* **snapserver-rs:** make `Server.OnUpdate` notification params consistently object-shaped by coercing non-object status payloads to `{}`, with regression coverage for null-status fallback
* **snapclient-rs:** harden 24-bit PCM playback conversion by decoding only the packed low 24 bits (ignoring noisy padded high bytes) before normalization, with a regression test proving padded-byte invariance
* **snapclient-rs:** make URL host parsing consistent by rejecting whitespace in host tokens (including scoped IPv6 zone identifiers), with focused regression tests for malformed host inputs
* **snapclient-rs:** align deprecated `--host` validation with URL host parsing by rejecting whitespace-containing host values, with regression coverage for malformed legacy host inputs
* **snapclient-rs:** make `file:<path>` log-sink handling consistent by trimming sink-path whitespace before opening the file, with regression coverage for whitespace-padded sink values
* **snapclient-rs:** make Linux `--list` fallback behavior explicit by reporting that `--player alsa` listing still uses CPAL devices (same as unknown backends), with unit coverage for fallback diagnostics
* **snapclient-rs:** make mixer backend parsing consistent by treating mode names case-insensitively (`software|hardware|script|none`), with regression coverage for mixed-case mode inputs
* **snapclient-rs:** make shutdown signal integration expectations consistent across startup phases by requiring clean exits after handshake begins while accepting signal-terminated exits before first connection, with regression coverage for both `SIGINT` and `SIGTERM`
* **snapclient-rs:** add feature-gated (`adaptive-resampling`) ALSA output-driven adaptive resampling with fixed-period `rubato::FixedAsync::Output`, conservative PI ratio nudging (deadband, integral clamp, ±100 ppm clamp), and regressions for ratio clamp/deadband behavior

### Documentation

* update FLAC encoder evaluation with measured three-candidate (`flacenc`, `oxideav-flac`, `rusty_flac`) results and current repo integration status for `rusty_flac`
* document a dedicated friendly-fork sync flow for merging `upstream/main` into `origin/develop`
* document when to enable `adaptive-resampling` (`--player alsa` drift-control use case) and add the feature to the cargo feature matrix

## [0.19.0](https://github.com/metaneutrons/snapcast-rs/compare/v0.18.0...v0.19.0) (2026-12-06)

### Features

* **snapclient-rs:** add a feature-gated Linux ALSA playback backend (`alsa-backend`) and `--player alsa` selection, while keeping `cpal` as the default backend
* **snapclient:** implement `--soundcard` selection for CPAL playback (`default`, device index, or device name) and add regression coverage for out-of-range index diagnostics
* **snapclient:** align URL resolution with upstream defaults by using `tcp://_snapcast._tcp` when URL is omitted under `mdns`, resolving mDNS service identifiers in URL hosts, and requiring explicit URL when `mdns` is disabled
* **snapclient/snapserver:** include enabled compile-time feature flags in `-V/--version` output for both binaries to improve runtime diagnostics

### Documentation

* update client parity/implementation-status tracking and CLI docs to reflect current `--soundcard` behavior
* align README transport status wording with current `ws://` / `wss://` implementation state
* rewrite systemd deployment guidance with complete server/client unit + configuration recommendations, including dependency wiring and startup sequence
* add systemd guidance for dual FIFO sources (`shairport-sync` + `mpd`) at `48000:32:2`, including startup dependencies and hardware mixer client examples
* add a dedicated MPD source systemd guide with FIFO wiring, startup ordering, and hardware-mixer client recommendations
* move detailed Raspberry Pi build/install guidance from README into dedicated docs and cross-link related documentation sections
* update systemd user-service examples to use WebSocket transport defaults and document troubleshooting for startup ordering, FIFO lifecycle, and mDNS link-local IPv6 scope identifiers
* add a cargo feature matrix document mapping each crate feature to local feature dependencies, optional dependencies, and forwarded crate features

### Bug Fixes

* **proto/server:** make stream-status handling consistent by mapping unknown JSON `status` values to `StreamStatus::Unknown` (instead of deserialization errors), parsing known statuses case-insensitively, documenting `disabled` as a supported status, and adding regression coverage for server-state → status mapping gaps
* **crypto-tests:** replace hard-coded encryption salt literals in `snapcast-client` and `snapcast-proto` HKDF tests with generated per-test salts to satisfy CodeQL hard-coded-salt findings while preserving determinism/salt-sensitivity coverage
* **snapcast-client:** add null-decoder regression coverage for empty-payload passthrough behavior to keep wirechunk handling expectations explicit and stable
* **snapserver-rs:** harden HTTP/TCP/WebSocket JSON-RPC request parsing by enforcing object-shaped payloads and using typed extraction paths for parse-error handling
* **build:** move `snapserver-rs` `tempfile` dependency to dev-dependencies to remove unused dependency manifest warnings while preserving test usage
* **snapcast-client:** harden websocket URL handling for IPv6 by normalizing bracketed hosts and encoding interface scopes (`%` → `%25`) consistently for `ws://` and `wss://`
* **snapcast-client:** tighten decoder validation and lifecycle behavior (f32lz4 requires configured header before decode, FLAC STREAMINFO checks, RIFF/PCM chunk-boundary and format-field validation) with targeted regression tests
* **snapcast-client:** harden Opus header validation by rejecting truncated `OpusHead` and zero-valued pseudo-header fields (`rate`, `bits`, `channels`), and add regressions for invalid-frame input preservation
* **snapcast-client:** harden Vorbis header parsing by validating Ogg page data/lacing boundaries and first-packet completeness, and add regressions for truncated-page and invalid-frame input-preservation behavior
* **crypto-tests:** replace deterministic nonce/salt test literals in encryption-related helpers and decoder tests with generated test bytes while preserving behavior coverage
* **snapcast-client:** align `ServerSettings` scheme semantics/docs with actual transport support (`tcp`, `ws`, `wss`) and add regression coverage that websocket scheme values are preserved at the config layer
* **snapcast-client:** fix 24-bit PCM-to-f32 conversion in controller audio-frame export by decoding packed 3-byte samples with sign extension (instead of incorrect 4-byte chunking), with regression tests for sign handling and trailing-byte behavior
* **snapcast-client:** resolve crypto-test contradiction around minimum encrypted-frame length by asserting valid empty-payload frames (`nonce+tag`) succeed while invalid all-zero frames at the same length are rejected
* **snapcast-client:** align `DoubleBuffer` docs with centered-mean behavior and add regression coverage for `median(0)` fallback plus truncation-toward-zero semantics
* **snapcast-client:** align `ClientConfig.scheme` docs with feature-gated transport behavior and add regressions that `ws`/`wss` are rejected with explicit diagnostics when required features are not compiled
* **snapcast-client:** fix 24-bit PCM resampler input handling to ignore the padded high byte and sign-extend from the low 24 bits, with regression coverage for noisy padding bytes
* **snapcast-client:** refactor resampler processing to use preallocated scratch buffers and `rubato::process_into_buffer` for allocation-free steady-state block processing, with regression coverage for scratch-capacity reuse
* **snapcast-client:** add a lock-free SPSC resampler bridge for variable-sized input/output buffering around fixed-size rubato blocks, with regressions for ordering and capacity validation
* **snapcast-client:** make stream silence helpers consistently zero the entire output buffer on underrun, and add regressions for larger-than-requested output slices
* **snapcast-client:** harden `TimeProvider::set_diff_ms` conversion by centralizing finite/range checks before truncation, and add boundary regression coverage for the inclusive `i64::MIN` microsecond limit
* **snapcast-client:** switch FLAC decoding from `symphonia` to `flac-codec` because the prior backend could panic on 32-bit FLAC streams (`48000:32:2` and higher); decode concatenated frame payloads per chunk and convert interleaved `i32` samples to output `f32` in the existing client audio path
* **snapcast-server:** harden f32lz4 encoder frame alignment by rejecting incomplete channel frames before compression, with regressions for both F32 and PCM input paths
* **snapcast-server:** clarify FLAC frame-alignment contract for malformed/misaligned input and add regression coverage that odd-sample F32 chunks preserve pending interleaving by dropping trailing partial frames
* **snapcast-server:** add FLAC regression coverage that misaligned F32 partial frames are dropped per call (not carried across calls), preserving persistent pending-frame alignment semantics
* **snapcast-server:** fix 24-bit PCM-to-f32 helper conversion to ignore noisy padded high bytes and sign-extend from packed low 24 bits, with regression coverage for noisy-pad equivalence
* **snapcast-server:** extend Opus encoder regressions to verify trailing partial frames are dropped for F32 input and that 24-bit PCM noisy pad bytes do not affect encoded output
* **snapcast-server:** harden PCM encoder header construction by surfacing invalid format errors (zero channels/sample-size and block-align overflow) instead of silently emitting invalid WAV headers, with regression coverage
* **snapcast-server:** fix Vorbis 24-bit PCM scaling path to ignore noisy padded high bytes and sign-extend from packed low 24 bits, with regression coverage for pad-byte invariance
* **snapcast-server:** harden static auth credential validation against username-existence timing differences by always executing a constant-time password compare (using a dummy password for unknown users) while preserving detailed Unauthorized messages; add regressions for length-mismatch comparisons and unknown-user path behavior
* **snapcast-server:** make `SetStreamMeta` eventing consistent with other state-mutating commands by emitting `StateChanged` when stream properties are updated, with regression coverage for state/meta event ordering
* **snapcast-server:** make chunk-encryption nonce counter increment use `wrapping_add` so documented `u64` wrap behavior remains consistent in debug/release builds, with regression coverage for wraparound nonce layout
* **snapcast-server:** align `serve()` no-stream validation text with the current API name (`serve`, not `run`) and add a regression test asserting the returned guidance message
* **snapcast-server:** keep per-session stream routing unchanged when a stream switch has no registered codec header yet (avoid forwarding chunks before header), with regression tests for stream-switch and mute-only routing updates
* **snapcast-server:** make stream-property normalization deterministic when both legacy camelCase and canonical snake_case keys are present by preferring canonical keys, with regression coverage for `to_status` mapping
* **snapcast-server:** harden `ChunkTimestamper` against frame-counter overflow by saturating frame accumulation instead of overflowing in debug builds, and add regression coverage for extreme frame-count timestamp saturation
* **snapcast-tests:** make `audio_correctness` assertions consistent with the harness default codec contract (`flac`) and add unit coverage for the quantization/clamping helper model used by waveform-content checks
* **snapcast-tests:** align `audio` integration-test expectations with the harness default codec (`flac`), remove silent stop-command send failure handling, and add decoded-frame non-empty assertions
* **snapcast-tests:** harden auth integration tests by requiring explicit rejection reasons (`Wrong password` / `Authentication required`), adding missing no-credentials rejection coverage, and stopping client tasks cleanly to avoid silent task failures
* **snapcast-tests:** harden codec-negotiation integration tests by surfacing client-run failures (instead of swallowing them), adding deterministic timeout constants, and waiting for clean client-task shutdown after negotiation assertions
* **snapcast-tests:** add a Linux-only, feature-gated custom-protocol integration check that executes `snapclient-rs --player alsa --list` to validate ALSA backend CLI selection wiring
* **snapcast-tests:** strengthen encryption integration coverage by asserting encrypted `StreamStarted` format in wrong-key flow, using monotonic timestamps in matching-key audio sends, and adding a missing-key rejection regression (`no encryption_psk configured`)
* **snapcast-tests:** tighten handshake assertions to validate `Connected` host/port, bounded default server settings (latency/volume/mute), and the default FLAC stream format contract (`48000` Hz, `2` channels)
* **snapcast-tests:** strengthen multi-client handshake/routing coverage by asserting default FLAC stream-format contracts per client, validating bounded default server settings, and checking that initial grouping is one client per group
* **snapcast-tests:** tighten reconnection sync assertions to validate `Connected` host/port and default FLAC stream format contracts, bound server settings fields, and fail loudly on stop-command send errors
* **snapcast-tests:** harden `server_client_pcm_fixture` by asserting full default handshake contracts (`Connected`, bounded `ServerSettings`, FLAC stream format), checking decoded sample normalization bounds, failing loudly on stop/cleanup errors, and adding a fixture-layout regression unit test
* **snapcast-tests:** harden shutdown-path tests by asserting full default handshake contracts before flow checks, requiring non-empty disconnect reasons for all affected clients, replacing silent `unwrap` stop-sends with explicit expectations, and adding a `tone_frame` shape regression unit test
* **snapcast-tests:** make `stream_routing` assertions explicit by validating full default handshake contracts, proving stream-assignment and mute behavior via decoded-audio presence/absence checks, replacing silent command/audio send handling with explicit failures, and adding frame-builder shape regression coverage
* **snapclient-rs:** normalize PCM integer-to-float playback conversion to clamp signed extrema into `[-1.0, 1.0]` (preventing out-of-range negatives for min-value samples), make output workers stop on explicit watch-signal changes (not only sender drop), and add regression tests for 16/24/32-bit extrema plus stop-signal shutdown behavior

## [0.18.0](https://github.com/metaneutrons/snapcast-rs/compare/v0.17.2...v0.18.0) (2026-09-12)


### ⚠ BREAKING CHANGES

* raise MSRV to Rust 1.94.1

### Build System

* raise MSRV to Rust 1.94.1 ([d5df235](https://github.com/metaneutrons/snapcast-rs/commit/d5df235758fc0825a8fd1a9065ccd6428fb36f08))

### Code Refactoring

* modernize fixed-size audio buffer handling and sender flushing without changing codec behavior ([ee009cc](https://github.com/metaneutrons/snapcast-rs/commit/ee009cc983a551452d9b125b7f9869954eda1a5c))

## [0.17.2](https://github.com/metaneutrons/snapcast-rs/compare/v0.17.1...v0.17.2) (2026-07-02)


### Bug Fixes

* harden audio-path input handling ([#63](https://github.com/metaneutrons/snapcast-rs/issues/63)) ([3e61f21](https://github.com/metaneutrons/snapcast-rs/commit/3e61f211fbf19ccb249d968268729af9c01fc1ae))

## [0.17.1](https://github.com/metaneutrons/snapcast-rs/compare/v0.17.0...v0.17.1) (2026-07-01)


### Bug Fixes

* **ci:** cross-compile release binaries correctly and stop clobbering assets ([#47](https://github.com/metaneutrons/snapcast-rs/issues/47)) ([ee18721](https://github.com/metaneutrons/snapcast-rs/commit/ee18721800487e3fa00064c4f11dc838af1d4663))


### Code Refactoring

* **server:** pure-Rust FLAC encoder via flacenc (drop libflac-sys) ([9c5836c](https://github.com/metaneutrons/snapcast-rs/commit/9c5836cf6cac4b0f2177b7b42df5ba7899eb5788))

## [0.17.0](https://github.com/metaneutrons/snapcast-rs/compare/v0.16.1...v0.17.0) (2026-06-28)


### ⚠ BREAKING CHANGES

* **server:** SnapServer::run(&mut self) is replaced by serve(&mut self, listener: tokio::net::TcpListener) — the library no longer binds a port. ServerConfig drops stream_bind_address/stream_port; the embedder binds the listener and hands it to serve().
* **server:** the snapcast-server library no longer reads or writes files. ServerConfig.state_file (Option<PathBuf>) is replaced by ServerConfig.initial_state (Option<ServerState>); ServerState::load/save are removed. Embedders load the initial snapshot themselves and persist the new ServerEvent::StateChanged(ServerState) events.
* **proto:** ProtoError is now #[non_exhaustive], so downstream match expressions must include a wildcard arm. This lets future variants be added without a breaking change (the enum already gained Json/PayloadTooLarge and lost UnknownMessageType this cycle). Landing it now, in the same breaking release, prevents a churn of one-off breaks later.

### Bug Fixes

* **proto:** bound length-prefixed reads against DEFAULT_MAX_PAYLOAD_SIZE ([#25](https://github.com/metaneutrons/snapcast-rs/issues/25)) ([0e30962](https://github.com/metaneutrons/snapcast-rs/commit/0e30962094d57f52918a353f8779ca15ec5e9946))
* **proto:** consolidate the monotonic clock into snapcast-proto (SSOT) ([#26](https://github.com/metaneutrons/snapcast-rs/issues/26)) ([f6af7e2](https://github.com/metaneutrons/snapcast-rs/commit/f6af7e2c0595206b7bc2f8a244e8188b63d4befe))
* **snapclient:** reuse the PCM buffer in the cpal callback (no RT allocation) ([#28](https://github.com/metaneutrons/snapcast-rs/issues/28)) ([fc2c2b6](https://github.com/metaneutrons/snapcast-rs/commit/fc2c2b66764a15ff242ee27eb0a86dadd7db3292))
* **snapserver:** harden control-API auth and close the WebSocket bypass ([#27](https://github.com/metaneutrons/snapcast-rs/issues/27)) ([b3ce4e8](https://github.com/metaneutrons/snapcast-rs/commit/b3ce4e870c7083218e29af45fc02acd53ab829f7))


### Code Refactoring

* **proto:** mark ProtoError #[non_exhaustive] ([#38](https://github.com/metaneutrons/snapcast-rs/issues/38)) ([952a5b7](https://github.com/metaneutrons/snapcast-rs/commit/952a5b70f0a1662c301c849d30e23efcfd6ada34))
* **server:** inject the TCP listener instead of binding in the library ([#40](https://github.com/metaneutrons/snapcast-rs/issues/40)) ([d766a37](https://github.com/metaneutrons/snapcast-rs/commit/d766a37e2d6ad37c3a3169ae0bb0ef1a1bea0451))
* **server:** remove file persistence from the library; emit StateChanged ([#39](https://github.com/metaneutrons/snapcast-rs/issues/39)) ([9d5493f](https://github.com/metaneutrons/snapcast-rs/commit/9d5493f73d0a702f7ec76a8ed75c2b4c9f377cab))

## [0.16.1](https://github.com/metaneutrons/snapcast-rs/compare/v0.16.0...v0.16.1) (2026-05-31)


### Bug Fixes

* **client:** send ClientInfo to server on volume/mute changes ([2bd0d12](https://github.com/metaneutrons/snapcast-rs/commit/2bd0d12b910dc74e89d0763845f2a0aa98aba4dc))

## [0.16.0](https://github.com/metaneutrons/snapcast-rs/compare/v0.15.0...v0.16.0) (2026-05-23)


### ⚠ BREAKING CHANGES

* **client:** remove mdns from snapcast-client library

### Code Refactoring

* **client:** remove mdns from snapcast-client library ([4c58619](https://github.com/metaneutrons/snapcast-rs/commit/4c586191763f98aafb8049a4c3ae804abd9bb4f9))

## [0.15.0](https://github.com/metaneutrons/snapcast-rs/compare/v0.14.0...v0.15.0) (2026-05-23)


### ⚠ BREAKING CHANGES

* **mdns:** remove mdns module from library entirely
* **mdns:** add TXT record support, document breaking change

### Features

* **mdns:** add TXT record support, document breaking change ([0f0fa65](https://github.com/metaneutrons/snapcast-rs/commit/0f0fa65368b19e8f0772398986f4707750a35661))


### Code Refactoring

* **mdns:** remove mdns module from library entirely ([1ca09fe](https://github.com/metaneutrons/snapcast-rs/commit/1ca09fe330cac7619d59087fcf97a9f85d4b5015))

## [0.14.0](https://github.com/metaneutrons/snapcast-rs/compare/v0.13.0...v0.14.0) (2026-05-23)


### ⚠ BREAKING CHANGES

* ClientConnected carries Hello struct instead of flat fields
* **server:** add_stream() API — multi-stream, library owns encoding

### Features

* --no-mdns and --mdns-name CLI flags for snapserver-rs ([30f7c35](https://github.com/metaneutrons/snapcast-rs/commit/30f7c3527d17429556329545381405fa76fa6a50))
* add mdns_enabled config for runtime mDNS control ([0dfbea9](https://github.com/metaneutrons/snapcast-rs/commit/0dfbea9553a23c307da7c9c97001c7be9554b567))
* add structured logging to f32lz4 encoder/decoder ([c7ab264](https://github.com/metaneutrons/snapcast-rs/commit/c7ab26436d4d5b2ac229b27a162261e422ac377c))
* **binary:** platform-aware default audio backend ([4e704a6](https://github.com/metaneutrons/snapcast-rs/commit/4e704a629f3fb0c7dbd07c876ce4b244f515eafb))
* **binary:** wire JSON-RPC control + HTTP servers in snapserver-rs ([f1b130c](https://github.com/metaneutrons/snapcast-rs/commit/f1b130cc3e34a6fffc798e431c8218e2e254ee57))
* **client-bin:** IPv6 bracket notation and reject WS audio scheme ([e20f0ea](https://github.com/metaneutrons/snapcast-rs/commit/e20f0ea994ea63e74edaa98ed4eab61b6b595b55))
* **client:** 100% functional equivalency with C++ snapclient ([187f226](https://github.com/metaneutrons/snapcast-rs/commit/187f226cbe89657c6f0dc790707207d85d47d9eb))
* **client:** add --daemon and --user CLI options (Unix) ([466893c](https://github.com/metaneutrons/snapcast-rs/commit/466893c68783dfe649626fe6e9160e73dd726a59))
* **client:** audio pump — library outputs f32 via audio_rx channel ([0678848](https://github.com/metaneutrons/snapcast-rs/commit/067884873c7425dd1ba1fec52e1954493cd99f30))
* ClientConnected carries Hello struct instead of flat fields ([cc4fe01](https://github.com/metaneutrons/snapcast-rs/commit/cc4fe01db2c8f4e216c2d49748571cc95e4afd8c))
* **client:** cpal cross-platform audio backend — Windows support ([3c931c0](https://github.com/metaneutrons/snapcast-rs/commit/3c931c09a88395d075a94c91dd6e8afa49ebf65e))
* **client:** enable audio frame reporting and update integration tests ([44aa5a2](https://github.com/metaneutrons/snapcast-rs/commit/44aa5a26cee499890d62e3afdec8c020f052c446))
* **client:** f32 decode path for FLAC and Vorbis, SampleEncoding enum ([6bdf229](https://github.com/metaneutrons/snapcast-rs/commit/6bdf229afe880454820a1ab7bcd98ab2d3fcabe6))
* **client:** graceful shutdown on Ctrl-C ([5b5bee5](https://github.com/metaneutrons/snapcast-rs/commit/5b5bee5794323fb114fd0f740a69fbbe2afc1a66))
* **client:** implement ALSA and PulseAudio player backends ([940687f](https://github.com/metaneutrons/snapcast-rs/commit/940687f74465643d58800b197364629412a24caf))
* **client:** implement ClientSettings and CLI argument parsing ([78ad4c3](https://github.com/metaneutrons/snapcast-rs/commit/78ad4c3b881c86283a8faf50fcc2b1ccc9f9e1d4))
* **client:** implement Controller (main orchestrator) ([9167bd0](https://github.com/metaneutrons/snapcast-rs/commit/9167bd0dcb86910e0cdde86818aec0265fa65e1e))
* **client:** implement CoreAudio player backend ([d331cb3](https://github.com/metaneutrons/snapcast-rs/commit/d331cb34ab4ad1ec4c6a4c3d62c17d12f9065ee0))
* **client:** implement Decoder trait and PCM decoder ([d00bb20](https://github.com/metaneutrons/snapcast-rs/commit/d00bb20df7d9ffc49c037defb29e83d4d30125f3))
* **client:** implement DoubleBuffer and TimeProvider ([b4a4836](https://github.com/metaneutrons/snapcast-rs/commit/b4a48367c1515e4de804de57702c732f1d2c3128))
* **client:** implement FLAC decoder with symphonia ([b5c8440](https://github.com/metaneutrons/snapcast-rs/commit/b5c8440c6084f72463d6c265e038433d96a0c61e))
* **client:** implement mDNS discovery, WebSocket, and WSS connections ([09a598b](https://github.com/metaneutrons/snapcast-rs/commit/09a598b50fb76d7b14b2ce266a6598e38ab63459))
* **client:** implement Player trait and software volume ([667785d](https://github.com/metaneutrons/snapcast-rs/commit/667785d3c44ad3a91fe4714e9e6093999447eece))
* **client:** implement proper logging with --logsink and --logfilter ([7c4ece3](https://github.com/metaneutrons/snapcast-rs/commit/7c4ece3e022d5c081c7259d949b0a709a071e1c3))
* **client:** implement resampler and README ([7925d90](https://github.com/metaneutrons/snapcast-rs/commit/7925d90e7ae4fddb6abef2819f8870f665be0a39))
* **client:** implement Stream (time-synchronized PCM buffer) ([5cb3c21](https://github.com/metaneutrons/snapcast-rs/commit/5cb3c213bf01d4128a19768cb2017f0ea3b0b392))
* **client:** implement TCP connection with frame I/O ([d2645f2](https://github.com/metaneutrons/snapcast-rs/commit/d2645f27544183c6ddae3de0fff058a3520a5fd4))
* **client:** implement Vorbis and Opus decoders ([8d2f33c](https://github.com/metaneutrons/snapcast-rs/commit/8d2f33ce504dbe79b0a4bf5889ea255602af5640))
* **client:** implement Vorbis decoder with symphonia ([9bd3378](https://github.com/metaneutrons/snapcast-rs/commit/9bd33785a196e97d859cd2230b77188c085af22a))
* **client:** replace audiopus (C FFI) with opus-decoder (pure Rust) ([8852e40](https://github.com/metaneutrons/snapcast-rs/commit/8852e40dc097a9733a05cf9d26450789a9db8b91))
* **client:** resampler outputs f32 directly, no i16 quantization ([3f91ea4](https://github.com/metaneutrons/snapcast-rs/commit/3f91ea4bef2fa5f3114a6a68d71ef8522b327f7a))
* custom binary protocol messages (feature-gated: custom-protocol) ([c8ea9a5](https://github.com/metaneutrons/snapcast-rs/commit/c8ea9a507b4c3b8a23d80efc68d3b1e3714e00ad))
* default codecs are now PCM + f32lz4 (pure Rust, zero C deps) ([264e12a](https://github.com/metaneutrons/snapcast-rs/commit/264e12a88cd2669c635eaf2251e84a6599197949))
* eliminate C dependencies with pure Rust FLAC + feature-gated codecs ([f2bf4bd](https://github.com/metaneutrons/snapcast-rs/commit/f2bf4bd9272ca4d8830c0d3462c629418268ac22))
* **encoder:** add PCM→f32 conversion warning to vorbis encoder ([07bf6e1](https://github.com/metaneutrons/snapcast-rs/commit/07bf6e1d0ccdf7de7674144b7a7d236c3ea597aa))
* **encoder:** one-time warnings on input/codec format mismatch ([f42c3c4](https://github.com/metaneutrons/snapcast-rs/commit/f42c3c4cc89d739414c1f636cac77d1fdb0666a6))
* encryption support in binaries with default PSK ([272585c](https://github.com/metaneutrons/snapcast-rs/commit/272585c3e9e78a92d1ec5685b647e70d3c0ebd5d))
* enterprise encryption wiring — EncoderConfig, key injection, integration tests ([36a9f1f](https://github.com/metaneutrons/snapcast-rs/commit/36a9f1fc55a5ca66048d8a33f79eb155298ba05c))
* f32lz4 codec — lossless compressed f32 transmission (feature-gated) ([1863cb7](https://github.com/metaneutrons/snapcast-rs/commit/1863cb78902d55654e5a616049dfe558f1bb94a7))
* feature-gate mdns on both server and client (default on) ([151a16f](https://github.com/metaneutrons/snapcast-rs/commit/151a16f708c7140a31c4a19598082632b2407cf5))
* FLAC as default codec, f32lz4 + encryption optional ([902d6e1](https://github.com/metaneutrons/snapcast-rs/commit/902d6e19f2a1e31ba25de06a87cd37d031de3ba1))
* full C++ API parity — AddStream, RemoveStream, StreamControl, notifications ([f780a91](https://github.com/metaneutrons/snapcast-rs/commit/f780a9101b456736afa67e70359b703358685da7))
* **mdns:** add mdns-os backend via astro-dnssd (default) ([d24eb23](https://github.com/metaneutrons/snapcast-rs/commit/d24eb23f6cb429c136d21c02ac9f654bad63beb8))
* optional ChaCha20-Poly1305 encryption for f32lz4 (--features encryption) ([1ce5fcf](https://github.com/metaneutrons/snapcast-rs/commit/1ce5fcf967c2ba48467b29c4d743a3dd661abffb))
* production-quality structured logging across all crates ([fb2c72c](https://github.com/metaneutrons/snapcast-rs/commit/fb2c72c00d0bba3218ba4721cec3ccb88020b442))
* **proto:** extract Timeval to types module, add SampleFormat ([fc9c835](https://github.com/metaneutrons/snapcast-rs/commit/fc9c835c60f84a6d5d56bb1057a1db475947451b))
* **proto:** implement all message types ([15979d2](https://github.com/metaneutrons/snapcast-rs/commit/15979d2b4252500d6b8b206763297bfcaa8b4878))
* **proto:** implement message factory and full frame serialization ([92ce52e](https://github.com/metaneutrons/snapcast-rs/commit/92ce52ef888ed4d11f89fd64edb2eed312ec5c0d))
* **proto:** wire custom binary protocol messages end-to-end ([8947cbe](https://github.com/metaneutrons/snapcast-rs/commit/8947cbe439a63ee4199d1bde9c92550f999086dc))
* **server-bin:** configurable bind addresses, IPv6 stream URIs ([3d3666b](https://github.com/metaneutrons/snapcast-rs/commit/3d3666bf80b2d9f0e823a03ac091a32e2dc4bc23))
* **server:** 100% pure Rust by default — no C libraries needed ([1ed1823](https://github.com/metaneutrons/snapcast-rs/commit/1ed18236aa90717660cebebcbe3736a0f32ad9c3))
* **server:** add ClientFilter trait for connection-level filtering ([6cd60fc](https://github.com/metaneutrons/snapcast-rs/commit/6cd60fca9db9df762621cdc998f0c25e4b626f86))
* **server:** add F32AudioSender for embedded audio sources ([958d380](https://github.com/metaneutrons/snapcast-rs/commit/958d380f2be6d407436de3eb6625f0b277094dc4))
* **server:** add state persistence and SetStreamMeta command ([0fad761](https://github.com/metaneutrons/snapcast-rs/commit/0fad761bca1ea40985be2eae9ed6ac747cd94b87))
* **server:** add_stream() API — multi-stream, library owns encoding ([8a51bd8](https://github.com/metaneutrons/snapcast-rs/commit/8a51bd8ec6d085f6cdec01814e8a9b754d74592e))
* **server:** audio_tx input channel — embedding apps can push f32 audio ([9c74568](https://github.com/metaneutrons/snapcast-rs/commit/9c74568d516a62e9dbaa3904aa55c7ed31b13b98))
* **server:** auth middleware on HTTP and TCP control ([6de075b](https://github.com/metaneutrons/snapcast-rs/commit/6de075bc15c6e29af3bf44db146b6c0a3f681660))
* **server:** auto-register clients in state and create groups on connect ([086022f](https://github.com/metaneutrons/snapcast-rs/commit/086022f3f58ab08db90756a21f4850710da07b1e))
* **server:** client session management + wired SnapServer::run() ([b270d2e](https://github.com/metaneutrons/snapcast-rs/commit/b270d2ec6fc5268082ee4219befec3ae7a539d85))
* **server:** config file + HTTP/WebSocket/Snapweb — all deferred items done ([bc3d1ea](https://github.com/metaneutrons/snapcast-rs/commit/bc3d1ea1a9006ecb4bdd6dc6cb6431f1d85d89d3))
* **server:** default codec follows compiled features ([431aa13](https://github.com/metaneutrons/snapcast-rs/commit/431aa138bf8c86fddb943b28ead376239cb5ce1b))
* **server:** emit GroupNameChanged, GroupClientsChanged, ServerUpdated events ([3e86590](https://github.com/metaneutrons/snapcast-rs/commit/3e86590b0a1328f2b8504533aa8df980dda0890f))
* **server:** encoders — PCM, FLAC, Opus, Vorbis ([7af68d2](https://github.com/metaneutrons/snapcast-rs/commit/7af68d243d07330c58e2966de9d75e76c83d9d96))
* **server:** group/stream/client state model with JSON persistence ([6bd32ef](https://github.com/metaneutrons/snapcast-rs/commit/6bd32ef289b23360bfdfda0187b2a68f67be3826))
* **server:** include MAC address in ClientConnected event ([737f1b2](https://github.com/metaneutrons/snapcast-rs/commit/737f1b2f2a8b48d4cbb4e6ff035542d7318a9727))
* **server:** JSON-RPC control API — all method handlers ([10a6f9a](https://github.com/metaneutrons/snapcast-rs/commit/10a6f9a3d48d04968e2441229e29ff85c2d6851e))
* **server:** JSON-RPC control transport + extension point wired ([db1a0e4](https://github.com/metaneutrons/snapcast-rs/commit/db1a0e4dfe56b2aab4bb364240fd81902a3039eb))
* **server:** JSON-RPC method/notification registry with proper response flow ([063c916](https://github.com/metaneutrons/snapcast-rs/commit/063c91651bb5040f093d454ae48f0a32fa7a3267))
* **server:** librespot + airplay stream reader specializations ([304d665](https://github.com/metaneutrons/snapcast-rs/commit/304d665aaaa2292e798db2cea3d7ccbb26fdf6a8))
* **server:** mDNS service advertisement + auth/config deferred ([1def82a](https://github.com/metaneutrons/snapcast-rs/commit/1def82aced99e703f0acfa2499fe8e2aa811a343))
* **server:** per-stream codec/format config via add_stream_with_config() ([0d57ca2](https://github.com/metaneutrons/snapcast-rs/commit/0d57ca25fae03aec1f9f4fac01e59c87aecca04d))
* **server:** re-export DEFAULT_ENCRYPTION_PSK for embedders ([edfb9f8](https://github.com/metaneutrons/snapcast-rs/commit/edfb9f86b4075807daec426d4f3e96a9d6ad5a13))
* **server:** realtime pacing for F32 embedded sources ([b6caee3](https://github.com/metaneutrons/snapcast-rs/commit/b6caee365cde44df8328c38e5b4ab8405cdec250))
* **server:** redesign AudioFrame with AudioData enum (F32/Pcm) ([21fcc97](https://github.com/metaneutrons/snapcast-rs/commit/21fcc97fb7da94224a7057b17dcd75db75ae69d9))
* **server:** replace all stubs with real implementations ([3717946](https://github.com/metaneutrons/snapcast-rs/commit/37179463c6cd95a84eb40121e843769fa98ea511))
* **server:** scaffold snapcast-server library + snapserver-rs binary ([2117537](https://github.com/metaneutrons/snapcast-rs/commit/2117537f936e612b4f0e92438cb36d9e1ca09baa))
* **server:** stream manager — routes PCM through encoders to clients ([a5eba1f](https://github.com/metaneutrons/snapcast-rs/commit/a5eba1fbba96b0b94b139f525b919b5ebaed4a3b))
* **server:** stream readers — pipe, file, process, TCP ([773986a](https://github.com/metaneutrons/snapcast-rs/commit/773986aceae3318038989cc9858853ffba00d095))
* **server:** streaming client auth — AuthValidator trait + StaticAuthValidator ([4e2a52c](https://github.com/metaneutrons/snapcast-rs/commit/4e2a52c85599045c65c6182e7b093b51d3167b0c))
* **server:** typed ServerCommand API — no JSON-RPC detour for embedding ([fd17723](https://github.com/metaneutrons/snapcast-rs/commit/fd1772346511a2539fb4830ca12e144893458fd1))
* **server:** typed ServerEvent notifications for all state changes ([2f74ea5](https://github.com/metaneutrons/snapcast-rs/commit/2f74ea5917b50cf6dcdad403f2fe9145a7d540aa))
* **server:** typed ServerStatus API — no more JSON in library boundary ([53decec](https://github.com/metaneutrons/snapcast-rs/commit/53decec0468285ff757e0be56a9707e9796b9c22))
* **server:** warn once on input/codec format mismatch ([1e53bf7](https://github.com/metaneutrons/snapcast-rs/commit/1e53bf7846eb9639df55f1dd8ebb3b9b04f413e0))
* **session:** per-stream chunk routing + mute filtering ([40b82e2](https://github.com/metaneutrons/snapcast-rs/commit/40b82e2af4e83c82f8cb29a3a90067fb12a722fb))
* **snapclient-rs:** implement volume mixer (software + hardware ALSA) ([9d7eeaf](https://github.com/metaneutrons/snapcast-rs/commit/9d7eeaf773ff6f5fd26078695921fc9d9fc03849))
* **snapclient:** add systemd notification support and status reporting ([77e69df](https://github.com/metaneutrons/snapcast-rs/commit/77e69df39199e546752dbe54447f19eac94504f4))
* **snapclient:** implement dynamic format handling and resampler integration ([6d354b7](https://github.com/metaneutrons/snapcast-rs/commit/6d354b72fdc1e9051c2862b10032e5de10948133))
* **status:** full C++ wire-format compatible types ([981bfcf](https://github.com/metaneutrons/snapcast-rs/commit/981bfcf0fa0ba9a51e072affb71af21c074f6edb))
* **status:** typed StreamStatus enum with From&lt;&str&gt; conversion ([cee98fe](https://github.com/metaneutrons/snapcast-rs/commit/cee98fefb1a2c7f77aff5c18c5dcce58036df7a7))


### Bug Fixes

* add readme path to all published crates for crates.io ([e889ac2](https://github.com/metaneutrons/snapcast-rs/commit/e889ac2e8e74aac50a33ce0b370dc263dac5af88))
* add version to workspace internal deps (required for crates.io publish) ([db98108](https://github.com/metaneutrons/snapcast-rs/commit/db981085ac436e19200bac07f99d62129bb992ad))
* align workspace dep versions with 0.5.0 release ([1452d9c](https://github.com/metaneutrons/snapcast-rs/commit/1452d9c3aef1a3c164b3f65666448d4c4ad9922d))
* **alsa:** use CStr for HintIter (alsa crate 0.9 API) ([3f41265](https://github.com/metaneutrons/snapcast-rs/commit/3f4126559b2ef69377eee106c3fc6ed06baf99aa))
* **audio:** cpal callback pulls from Stream directly — no ring buffer ([fc2aefb](https://github.com/metaneutrons/snapcast-rs/commit/fc2aefb489ce1095b95ff771d28e9d87a5eeaee6))
* **binary:** forward codec features (flac, opus, vorbis, f32lz4) to server library ([2344723](https://github.com/metaneutrons/snapcast-rs/commit/2344723822e9a949cdc9268836d97896b1d0ad91))
* **binary:** forward f32lz4 feature to client library, enable by default ([943fe27](https://github.com/metaneutrons/snapcast-rs/commit/943fe270e67731055d06b41e8a764f02bb4b339c))
* **binary:** forward feature flags from snapclient-rs to snapcast-client ([36c6fd0](https://github.com/metaneutrons/snapcast-rs/commit/36c6fd051e33abdb845b499e2a6a95363bf223a0))
* **binary:** remove duplicate disconnect log — controller already logs it ([b4a885c](https://github.com/metaneutrons/snapcast-rs/commit/b4a885c0e19dd7f53648517e1defada2994796a4))
* **binary:** restore native CoreAudio + ALSA backends from v0.1.0 ([37d0345](https://github.com/metaneutrons/snapcast-rs/commit/37d034581e95fffbefc5dbddb632f7fea738923b))
* **binary:** spawn Ctrl-C handler before setup — always exits cleanly ([30cfb1d](https://github.com/metaneutrons/snapcast-rs/commit/30cfb1ddc94a03b6471dbc2ac7f60b1e5c22049c))
* **ci:** aarch64 cross-compile needs arm64 multiarch deps ([f7cba80](https://github.com/metaneutrons/snapcast-rs/commit/f7cba80fc2964f0015253ac68a61e90345ace1a8))
* **ci:** configure release-please for workspace — manifest mode ([8b70fad](https://github.com/metaneutrons/snapcast-rs/commit/8b70fad836e748cb06ac419e82284b6ca4236c5b))
* **ci:** correct ARM runner name to ubuntu-24.04-arm ([e731b23](https://github.com/metaneutrons/snapcast-rs/commit/e731b23675f6a67453bf375b18332217f2f0eae2))
* **ci:** correct release-please manifest format ([55a8459](https://github.com/metaneutrons/snapcast-rs/commit/55a8459c8a01d8c601e1bd57ac7e88de042399c0))
* **ci:** install libasound2-dev for Linux builds (cpal needs ALSA) ([67367e3](https://github.com/metaneutrons/snapcast-rs/commit/67367e3e3e2645cf93553923d4d088e4fd809d3e))
* **ci:** native ARM runner for aarch64-linux — no cross-compile hacks ([bcf24ed](https://github.com/metaneutrons/snapcast-rs/commit/bcf24eda2034f7db8541d77c1b36eafca7dcbfab))
* **ci:** release workflow needs libasound2-dev for Linux builds ([df26332](https://github.com/metaneutrons/snapcast-rs/commit/df263323be5d5218e8b0f9a1e60b0ca583ab7ba8))
* **ci:** release workflow triggers on snapcast-rs-v* tags ([5c5ef63](https://github.com/metaneutrons/snapcast-rs/commit/5c5ef6383ad7fe0d3e46a046710ad53ef8b5167d))
* **ci:** release-please simple mode with workspace toml path ([d56313d](https://github.com/metaneutrons/snapcast-rs/commit/d56313d49638510aa7e1063a44eb5d9fafd10d77))
* **ci:** release-please tags as v0.x.0 (no component prefix) ([7166b3b](https://github.com/metaneutrons/snapcast-rs/commit/7166b3b10189347f13ff1c5312025fbd3355ef3f))
* **ci:** remove empty env block in release workflow ([1749f66](https://github.com/metaneutrons/snapcast-rs/commit/1749f664a46e7c302f424bf311cf349efceee4c5))
* **ci:** remove sccache config from repo — local dev only ([6e461bf](https://github.com/metaneutrons/snapcast-rs/commit/6e461bfe70dde82ec3c117658b6741b8d5f3f574))
* **ci:** remove unnecessary i64 casts in time.rs (clippy on Linux) ([fedfac5](https://github.com/metaneutrons/snapcast-rs/commit/fedfac5871df818861d9116ad36a9eff69d5f309))
* **ci:** skip client + FLAC for aarch64-linux cross-compile ([a5b4242](https://github.com/metaneutrons/snapcast-rs/commit/a5b4242b3e82255d24f9a41ced61985aa5978f8f))
* **ci:** tolerate already-published crates, use CARGO_REGISTRY_TOKEN env ([a5f9466](https://github.com/metaneutrons/snapcast-rs/commit/a5f9466be57f65f9d0c07ebf7edf24c843e354c1))
* **ci:** use ubuntu-latest-arm runner ([65d182d](https://github.com/metaneutrons/snapcast-rs/commit/65d182d5ccc79a252eb351caecc2c466e8e35e30))
* clean Ctrl-C exit — process::exit(0) after mDNS shutdown ([c48b33c](https://github.com/metaneutrons/snapcast-rs/commit/c48b33ccc0fc691bf6bdfd788401db596a85eb0f))
* **client-bin,server-bin:** reject ambiguous unbracketed IPv6 with port ([1b1c844](https://github.com/metaneutrons/snapcast-rs/commit/1b1c844a615c03c2420b15e46dc417ba68718de3))
* **client:** align CLI options with C++ snapclient ([45f1dda](https://github.com/metaneutrons/snapcast-rs/commit/45f1dda0deaa59c13390e9851a717c3b14f5f0f0))
* **client:** clean Stream with working hard_sync, no drift correction ([cd18914](https://github.com/metaneutrons/snapcast-rs/commit/cd189145455e4be4c8391bd3f5b0ac9e09d3ba62))
* **client:** compile_error when no audio backend instead of runtime bail ([666a61a](https://github.com/metaneutrons/snapcast-rs/commit/666a61a4c4b767071f8109bcb97d17f10e3f9e36))
* **client:** confirm audio pipeline works — Stream hard_sync is the bug ([e16a8e6](https://github.com/metaneutrons/snapcast-rs/commit/e16a8e6821e0096992aa6e406ae12b4851364ec5))
* **client:** correct ALSA/Pulse constructor args for Linux build ([485636b](https://github.com/metaneutrons/snapcast-rs/commit/485636bacf0e793193e282891cecdb3c9459a85f))
* **client:** don't clear shared stream on cleanup, handle None safely ([bf84ca6](https://github.com/metaneutrons/snapcast-rs/commit/bf84ca62fef0b2a85da9872d439ccaf82029b5d8))
* **client:** fix audio output issues across all player backends ([a43fc3f](https://github.com/metaneutrons/snapcast-rs/commit/a43fc3f0cf2a409930217af476d1e625e03aafd4))
* **client:** fix FLAC decoder — use SampleBuffer&lt;i16&gt; not &lt;i32&gt; ([51728c4](https://github.com/metaneutrons/snapcast-rs/commit/51728c4222fd9e38736efe517db60435681672f8))
* **client:** fix FLAC/Vorbis decoder output size (capacity vs frames) ([3e10e18](https://github.com/metaneutrons/snapcast-rs/commit/3e10e18abb839eac7092a16dfa701c68bb31351a))
* **client:** full drift correction matching C++ behavior ([d88e564](https://github.com/metaneutrons/snapcast-rs/commit/d88e5643e97c211a700c2c4c6dbefffab2e85b76))
* **client:** graceful shutdown — Stop command exits run() instead of reconnecting ([8883097](https://github.com/metaneutrons/snapcast-rs/commit/88830972b4720901e749efcb00ba72c150ad108c))
* **client:** multi-backend player selection via cfg features ([ef1f194](https://github.com/metaneutrons/snapcast-rs/commit/ef1f194c726bc8edee0f4de85032008dfb452fad))
* **client:** process WireChunks during time sync instead of dropping ([dd8f377](https://github.com/metaneutrons/snapcast-rs/commit/dd8f3772bcfc88c20f1af68f914d300075bd5c53))
* **client:** proper CoreAudio DAC delay from device properties ([4f25891](https://github.com/metaneutrons/snapcast-rs/commit/4f25891bd0ba0bf12448ba53b3b4ee7765ed7bf2))
* **client:** proper drift correction with adjusted chunk timestamps ([781ac9e](https://github.com/metaneutrons/snapcast-rs/commit/781ac9ee19f1cc3538a26ad043a6c11cf3f9f32c))
* **client:** quiet reconnect — warn once, then debug, exponential backoff ([b0675d6](https://github.com/metaneutrons/snapcast-rs/commit/b0675d61a1d93b259960fae1b147bb4d2ddf263b))
* **client:** read stream format dynamically in cpal callback ([9c0b9e9](https://github.com/metaneutrons/snapcast-rs/commit/9c0b9e95dc29653aac4af435d8b8360fde80a19f))
* **client:** reinitialize shared Stream in-place — binary player sees audio ([55c1382](https://github.com/metaneutrons/snapcast-rs/commit/55c1382b1a9caa0b5e9a608355284dac1ba1b10c))
* **client:** remove audio_pump remnants, cpal reads Stream directly ([dba9e47](https://github.com/metaneutrons/snapcast-rs/commit/dba9e4733a9f67c5b87fd9d356ad0cec8eabb16b))
* **client:** remove double-counted buffer period in DAC delay ([ebf2049](https://github.com/metaneutrons/snapcast-rs/commit/ebf204967a5cdaf96d62f13ba20ee095e801663f))
* **client:** replace send_request with send+recv to fix deadlock ([b819c52](https://github.com/metaneutrons/snapcast-rs/commit/b819c5288f2e1d2ccdea8e251c9bae049c673d36))
* **client:** resolve breaking change in rustls-native-certs v0.8 ([bdbfa74](https://github.com/metaneutrons/snapcast-rs/commit/bdbfa74745532b046baee7157e0637084d840191))
* **client:** restore transport support and improve handshake robustness ([29a11b8](https://github.com/metaneutrons/snapcast-rs/commit/29a11b855250aa010dbeab4cf70cb041dc5db5fb))
* **client:** set CoreAudio sample rate to match stream format ([d152e1f](https://github.com/metaneutrons/snapcast-rs/commit/d152e1f19a4e4c1517260813931868766fae09fe))
* **client:** single reader architecture — audio_pump is the only Stream reader ([1ae87b4](https://github.com/metaneutrons/snapcast-rs/commit/1ae87b4595350892c35ee5dc34a6b237bd7f84ea))
* **client:** use CLOCK_MONOTONIC for time sync (matching C++ steady_clock) ([0f6a962](https://github.com/metaneutrons/snapcast-rs/commit/0f6a9628f22bf6cb2877ec3f71daa604b54878b4))
* **client:** use mach_continuous_time on macOS for time sync ([55e7132](https://github.com/metaneutrons/snapcast-rs/commit/55e7132e8a91bbfe2ee308faf23191817019a419))
* **client:** use real MAC address instead of dummy zeros ([0dfe866](https://github.com/metaneutrons/snapcast-rs/commit/0dfe866ffb4194ec6cb6061b2686e4549be5996d))
* **client:** working Stream with hard_sync + soft sync ([a57b508](https://github.com/metaneutrons/snapcast-rs/commit/a57b5087602c920c83bb668adcb2b11e81cef35b))
* **control:** return 'Method not found' for unhandled JSON-RPC on TCP ([df79ef0](https://github.com/metaneutrons/snapcast-rs/commit/df79ef059f9714ac4d158e7fa0fae9c9bfde8697))
* correct Time response latency + handle broadcast lag ([556f41c](https://github.com/metaneutrons/snapcast-rs/commit/556f41c40d18abc3fe92b0707ecd340492209798))
* **cpal:** use actual DAC delay from cpal timestamps instead of hardcoded 5ms ([3677040](https://github.com/metaneutrons/snapcast-rs/commit/367704028a23d8a599ed2e423e22df2a523c9457))
* cross-platform compilation (Linux, Windows, macOS) ([6416aea](https://github.com/metaneutrons/snapcast-rs/commit/6416aea344f91777468f4de7ba3dce54abe6565d))
* Ctrl-C exits within 1 second on both client and server ([cbde047](https://github.com/metaneutrons/snapcast-rs/commit/cbde0471ed501182cfd460e4d60619ee6cdfaff1))
* custom-protocol session_loop — drain outbound before select ([b839f6c](https://github.com/metaneutrons/snapcast-rs/commit/b839f6c40d835fd72ff610625371b21b7bdbe54c))
* **f32lz4:** zero-conversion path for f32 audio input ([3ca3eb2](https://github.com/metaneutrons/snapcast-rs/commit/3ca3eb28a9a26652c9ca74ecc7747d5923d1931f))
* **flac:** generate header by encoding silent frames (flac-codec requires data) ([a1e3be3](https://github.com/metaneutrons/snapcast-rs/commit/a1e3be3f879ee4a24c301657cafc09e9c13aaca2))
* **flac:** raw libflac-sys FFI with write callback — header/frame separation ([56080cb](https://github.com/metaneutrons/snapcast-rs/commit/56080cb398097c8ef7d62c723f647496d4c66487))
* **flac:** use same encoder instance for header and frames ([8c8a544](https://github.com/metaneutrons/snapcast-rs/commit/8c8a544d66c47aa52779f3caadaf65cb71f212a8))
* force exit via OS thread — tokio sleep can't fire when runtime is blocked ([d2a4012](https://github.com/metaneutrons/snapcast-rs/commit/d2a4012a3c3cbb7a55541ec34b043bfecec650c3))
* gate server ChunkDecryptor to #[cfg(test)] only ([30ef650](https://github.com/metaneutrons/snapcast-rs/commit/30ef650cc7258c2a0699b9e6956dd4c994d9c621))
* generate UUID-formatted group IDs matching C++ snapserver ([cf6c4a1](https://github.com/metaneutrons/snapcast-rs/commit/cf6c4a132aa0588718972f705aaeb9a7f933fb31))
* handle ClientInfo (type 7) from streaming clients ([a840032](https://github.com/metaneutrons/snapcast-rs/commit/a84003290cea74ab6bff7df57b4e447c89e4ea24))
* HIGH audit — crash/security fixes ([a9b6f5c](https://github.com/metaneutrons/snapcast-rs/commit/a9b6f5c6df2fe60b79702f48d67dc8ade0717c7e))
* **http:** add debug log before TcpListener::bind for diagnostics ([882ca13](https://github.com/metaneutrons/snapcast-rs/commit/882ca1307c8474a926d418bba8095c60acb2ba84))
* mDNS hostname .local. suffix + FLAC encoder header with None total_bytes ([63e8a65](https://github.com/metaneutrons/snapcast-rs/commit/63e8a6582fa0ed67190ed217bd22be671c74ea2a))
* **mdns:** clean shutdown (no unregister spam) + hostname fix ([385ae53](https://github.com/metaneutrons/snapcast-rs/commit/385ae5352d4a1cf7a3d989773e8214ff7e54de77))
* **mdns:** drop mDNS before aborting tasks — clean Ctrl-C shutdown ([5fb6a90](https://github.com/metaneutrons/snapcast-rs/commit/5fb6a907043270d59148d47d433e79e28633ee8e))
* **mdns:** enable all network interfaces explicitly ([2d7824d](https://github.com/metaneutrons/snapcast-rs/commit/2d7824d9ba0c8739cf5572cfe70c473c23ee6055))
* **mdns:** graceful shutdown — unregister before stopping daemon ([6d385ea](https://github.com/metaneutrons/snapcast-rs/commit/6d385eaa462f355135220b7a39ff1660ac02a992))
* **mdns:** just shutdown daemon on drop — no unregister attempt ([fadff3e](https://github.com/metaneutrons/snapcast-rs/commit/fadff3e5192bf112adc2884f7ccf85f767ad0f2e))
* **mixer:** quadratic curve instead of cubic ([6a74c26](https://github.com/metaneutrons/snapcast-rs/commit/6a74c2645c7fb9701cced21835c8037072776e54))
* never disconnect on unknown message types ([d18169b](https://github.com/metaneutrons/snapcast-rs/commit/d18169bc3388b21b7349edaa8a1bbe06740d8389))
* **player:** detect format from Stream, handle 32-bit f32lz4 correctly ([2fea112](https://github.com/metaneutrons/snapcast-rs/commit/2fea1123ecedfcf3173a6d2fd6c82d0c747e74d6))
* **player:** start cpal immediately — don't wait for AudioFrame gate ([6ae5c44](https://github.com/metaneutrons/snapcast-rs/commit/6ae5c44aa5fb4e732ea52e263ccdfee41c5779cc))
* remove all allow(dead_code) — zero exemptions, zero TODOs ([587b06a](https://github.com/metaneutrons/snapcast-rs/commit/587b06a97cf8bb504f4cde2a56a7d30455416df3))
* remove all blanket #![allow] and dead code from binary modules ([c57478d](https://github.com/metaneutrons/snapcast-rs/commit/c57478d809175f9928eb093416a92c5b0495e826))
* remove duplicate lz4_flex feature in client Cargo.toml ([72faaf8](https://github.com/metaneutrons/snapcast-rs/commit/72faaf8789f18ac786d63521fdb425a8508b4766))
* remove last allow(dead_code) — unused ManagedStream.name field removed ([7a42595](https://github.com/metaneutrons/snapcast-rs/commit/7a42595ac2a43a80b66cd493b727ba5ae449f688))
* remove unwrap/expect from library code ([8d779e7](https://github.com/metaneutrons/snapcast-rs/commit/8d779e7e8e039bffa7a272a673fe4e5c23d42c01))
* rename --no-mdns to --mdns-disable ([fa2f3d0](https://github.com/metaneutrons/snapcast-rs/commit/fa2f3d02d49a487f00489ed76abe13c0b7930df9))
* **server:** add f32lz4 to CLI help, replace panic with error propagation ([da71da2](https://github.com/metaneutrons/snapcast-rs/commit/da71da2446f96895cbf1298464baf95bede4a191))
* **server:** add flush(), fix Instant underflow in encoder gap detection ([0ef253c](https://github.com/metaneutrons/snapcast-rs/commit/0ef253cd3e7856af04e01ae14e8db56f9a966505))
* **server:** deduplicate streams on startup from persisted state ([fd0ccf3](https://github.com/metaneutrons/snapcast-rs/commit/fd0ccf34ab553d831b25de4830e99f99f85776ac))
* **server:** deep audit — wire all channels, fix all TODOs ([ca0eccd](https://github.com/metaneutrons/snapcast-rs/commit/ca0eccd70f9292175d3a941b6964cadb9964368e))
* **server:** default codec PCM until FLAC streaming encoder is fixed ([cedca6c](https://github.com/metaneutrons/snapcast-rs/commit/cedca6c8e260d5bc6f292d279cfb3cd7c47a5a2d))
* **server:** eliminate all TODOs — settings push + stream control fully routed ([7d4dd82](https://github.com/metaneutrons/snapcast-rs/commit/7d4dd8277602d975887d9a737cb2f9e0ebfd8b18))
* **server:** enable automatic IP address discovery in mDNS ServiceInfo ([7507911](https://github.com/metaneutrons/snapcast-rs/commit/7507911dde6c046cc2b2e7682f6083949aad1916))
* **server:** enterprise-grade fixes for F32AudioSender and encoder pacing ([1bb7ae0](https://github.com/metaneutrons/snapcast-rs/commit/1bb7ae01ca5f44135cae3f8ab475dcc8113d7e53))
* **server:** generate codec header from config when no streams exist yet ([c3dae89](https://github.com/metaneutrons/snapcast-rs/commit/c3dae89f1343ad60ec6dae0e615f30008f703ae3))
* **server:** match chunk size to FLAC block size (1152 frames) ([d451d47](https://github.com/metaneutrons/snapcast-rs/commit/d451d472947bcdcfaa5ef4e023e1487a4926e1ed))
* **server:** only create internal stream when no external streams configured ([c921065](https://github.com/metaneutrons/snapcast-rs/commit/c9210652e356a7fc9e7f4411f33143dff1d11f66))
* **server:** persistent streaming FLAC encoder — keeps state across chunks ([44e96d1](https://github.com/metaneutrons/snapcast-rs/commit/44e96d1cb71821526046d39a77f6042b5c0bd259))
* **server:** push volume/latency changes to streaming clients ([02e4b87](https://github.com/metaneutrons/snapcast-rs/commit/02e4b87c10101a816ca80483635d8ecab7089f2b))
* **server:** remove GroupClientsChanged, match C++ snapserver behavior ([09eccc1](https://github.com/metaneutrons/snapcast-rs/commit/09eccc1da0a23f333cfd23cbcaece7c055ab1be0))
* **server:** reuse encoder instance for codec header and stream encoding ([87614bc](https://github.com/metaneutrons/snapcast-rs/commit/87614bcf8bae67820d6e6759ecdc554e0f8c2208))
* **server:** route audio_tx through StreamManager encoder ([981c5b9](https://github.com/metaneutrons/snapcast-rs/commit/981c5b949217a046f9eb1e68a1e7411516399673))
* **server:** sample-count-based chunk timestamps instead of wall clock ([cb7d601](https://github.com/metaneutrons/snapcast-rs/commit/cb7d6011fe5fc743619fdcf68235658ac6d50333))
* **server:** switch FLAC encoder to flac-bound (libflac streaming API) ([4e222dd](https://github.com/metaneutrons/snapcast-rs/commit/4e222ddd39acbe97dd285ea2ec0aed0b62691891))
* **server:** use first-buffered-chunk timestamp for encoded output ([6c88495](https://github.com/metaneutrons/snapcast-rs/commit/6c88495f71e2d99c5db6d9867cd8f59b03d395c1))
* **server:** use monotonic clock for time sync (mach_continuous_time/CLOCK_MONOTONIC) ([0c676de](https://github.com/metaneutrons/snapcast-rs/commit/0c676de1d6672144079786f48c9f4560ba3561ff))
* set refersTo on ServerSettings to match Hello request id ([0b564d7](https://github.com/metaneutrons/snapcast-rs/commit/0b564d70004dac2698a210aa98050543fbcd0019))
* **snapclient-rs:** lifetime error in validate_alsa_control ([e23dfb9](https://github.com/metaneutrons/snapcast-rs/commit/e23dfb9cc5c7df3f6cbf981f6a8e34b0fcf83dba))
* **snapclient-rs:** perceptual volume curve for hardware mixer ([4423c1c](https://github.com/metaneutrons/snapcast-rs/commit/4423c1c2218a2c60d78344fa3093b1ba54fdf4a3))
* **snapclient:** correct custom message field access ([797656f](https://github.com/metaneutrons/snapcast-rs/commit/797656ffab3942de716aaf5c76e8ac9b52a5d97c))
* **snapclient:** gate sd-notify and systemd support for Linux only ([f637aa5](https://github.com/metaneutrons/snapcast-rs/commit/f637aa51037cf7162ddb9e64868a17f086a4415d))
* **snapclient:** resolve lint and formatting errors ([b39e79d](https://github.com/metaneutrons/snapcast-rs/commit/b39e79d01409462bae052a3f00cde95b89dafd6c))
* Stream.OnProperties + Stream.OnUpdate notification broadcasting ([9195b0e](https://github.com/metaneutrons/snapcast-rs/commit/9195b0e0c36746be4209c53529b991cc467d4d0f))
* **test:** encryption tests must explicitly set codec to f32lz4 ([37333bd](https://github.com/metaneutrons/snapcast-rs/commit/37333bd390437f49ef8ab6d69922ec78222d90a2))
* **tests:** fix encryption test destructuring and missing stream/field ([f8d31fd](https://github.com/metaneutrons/snapcast-rs/commit/f8d31fd50c97aec35cd84aa14f3c1a8749a2f7c3))
* three audit findings ([deb61b8](https://github.com/metaneutrons/snapcast-rs/commit/deb61b84843da9e18681cb6d2f426bc869be6ff0))
* three enterprise-grade audit findings ([36d61b0](https://github.com/metaneutrons/snapcast-rs/commit/36d61b0ce4becb3989db35c3a3424cf9b6a9e77e))
* three more audit findings ([d48d326](https://github.com/metaneutrons/snapcast-rs/commit/d48d326c6ed0387e8cf56d6e534154ab89e20f93))
* workspace snapcast-client dep default-features=false for cross-platform ([6c94c2a](https://github.com/metaneutrons/snapcast-rs/commit/6c94c2a99ebf21b7f6a517b9d119540ca8b04d62))

## [0.13.0](https://github.com/metaneutrons/snapcast-rs/compare/v0.12.2...v0.13.0) (2026-05-23)


### Features

* **mdns:** add mdns-os backend via astro-dnssd (default) ([d24eb23](https://github.com/metaneutrons/snapcast-rs/commit/d24eb23f6cb429c136d21c02ac9f654bad63beb8))

## [0.12.2](https://github.com/metaneutrons/snapcast-rs/compare/v0.12.1...v0.12.2) (2026-05-23)


### Bug Fixes

* **mdns:** enable all network interfaces explicitly ([2d7824d](https://github.com/metaneutrons/snapcast-rs/commit/2d7824d9ba0c8739cf5572cfe70c473c23ee6055))

## [0.12.1](https://github.com/metaneutrons/snapcast-rs/compare/v0.12.0...v0.12.1) (2026-05-22)


### Bug Fixes

* **server:** enable automatic IP address discovery in mDNS ServiceInfo ([7507911](https://github.com/metaneutrons/snapcast-rs/commit/7507911dde6c046cc2b2e7682f6083949aad1916))

## [0.12.0](https://github.com/metaneutrons/snapcast-rs/compare/v0.11.0...v0.12.0) (2026-05-19)


### Features

* **client-bin:** IPv6 bracket notation and reject WS audio scheme ([e20f0ea](https://github.com/metaneutrons/snapcast-rs/commit/e20f0ea994ea63e74edaa98ed4eab61b6b595b55))
* **client:** f32 decode path for FLAC and Vorbis, SampleEncoding enum ([6bdf229](https://github.com/metaneutrons/snapcast-rs/commit/6bdf229afe880454820a1ab7bcd98ab2d3fcabe6))
* **client:** resampler outputs f32 directly, no i16 quantization ([3f91ea4](https://github.com/metaneutrons/snapcast-rs/commit/3f91ea4bef2fa5f3114a6a68d71ef8522b327f7a))
* **server-bin:** configurable bind addresses, IPv6 stream URIs ([3d3666b](https://github.com/metaneutrons/snapcast-rs/commit/3d3666bf80b2d9f0e823a03ac091a32e2dc4bc23))


### Bug Fixes

* **client-bin,server-bin:** reject ambiguous unbracketed IPv6 with port ([1b1c844](https://github.com/metaneutrons/snapcast-rs/commit/1b1c844a615c03c2420b15e46dc417ba68718de3))

## [0.11.0](https://github.com/metaneutrons/snapcast-rs/compare/v0.10.1...v0.11.0) (2026-05-15)


### Features

* **client:** enable audio frame reporting and update integration tests ([44aa5a2](https://github.com/metaneutrons/snapcast-rs/commit/44aa5a26cee499890d62e3afdec8c020f052c446))


### Bug Fixes

* **client:** restore transport support and improve handshake robustness ([29a11b8](https://github.com/metaneutrons/snapcast-rs/commit/29a11b855250aa010dbeab4cf70cb041dc5db5fb))
* **snapclient:** correct custom message field access ([797656f](https://github.com/metaneutrons/snapcast-rs/commit/797656ffab3942de716aaf5c76e8ac9b52a5d97c))

## [0.10.1](https://github.com/metaneutrons/snapcast-rs/compare/v0.10.0...v0.10.1) (2026-05-15)


### Bug Fixes

* **snapclient:** gate sd-notify and systemd support for Linux only ([f637aa5](https://github.com/metaneutrons/snapcast-rs/commit/f637aa51037cf7162ddb9e64868a17f086a4415d))

## [0.10.0](https://github.com/metaneutrons/snapcast-rs/compare/v0.9.1...v0.10.0) (2026-05-15)


### Features

* **snapclient:** add systemd notification support and status reporting ([77e69df](https://github.com/metaneutrons/snapcast-rs/commit/77e69df39199e546752dbe54447f19eac94504f4))
* **snapclient:** implement dynamic format handling and resampler integration ([6d354b7](https://github.com/metaneutrons/snapcast-rs/commit/6d354b72fdc1e9051c2862b10032e5de10948133))


### Bug Fixes

* **client:** resolve breaking change in rustls-native-certs v0.8 ([bdbfa74](https://github.com/metaneutrons/snapcast-rs/commit/bdbfa74745532b046baee7157e0637084d840191))
* **snapclient:** resolve lint and formatting errors ([b39e79d](https://github.com/metaneutrons/snapcast-rs/commit/b39e79d01409462bae052a3f00cde95b89dafd6c))

## [0.9.1](https://github.com/metaneutrons/snapcast-rs/compare/v0.9.0...v0.9.1) (2026-05-11)


### Bug Fixes

* **mixer:** quadratic curve instead of cubic ([6a74c26](https://github.com/metaneutrons/snapcast-rs/commit/6a74c2645c7fb9701cced21835c8037072776e54))
* **server:** deduplicate streams on startup from persisted state ([fd0ccf3](https://github.com/metaneutrons/snapcast-rs/commit/fd0ccf34ab553d831b25de4830e99f99f85776ac))
* **snapclient-rs:** perceptual volume curve for hardware mixer ([4423c1c](https://github.com/metaneutrons/snapcast-rs/commit/4423c1c2218a2c60d78344fa3093b1ba54fdf4a3))

## [0.9.0](https://github.com/metaneutrons/snapcast-rs/compare/v0.8.0...v0.9.0) (2026-05-02)


### Features

* **snapclient-rs:** implement volume mixer (software + hardware ALSA) ([9d7eeaf](https://github.com/metaneutrons/snapcast-rs/commit/9d7eeaf773ff6f5fd26078695921fc9d9fc03849))


### Bug Fixes

* **snapclient-rs:** lifetime error in validate_alsa_control ([e23dfb9](https://github.com/metaneutrons/snapcast-rs/commit/e23dfb9cc5c7df3f6cbf981f6a8e34b0fcf83dba))

## [0.8.0](https://github.com/metaneutrons/snapcast-rs/compare/v0.7.0...v0.8.0) (2026-05-01)


### Features

* **server:** add ClientFilter trait for connection-level filtering ([6cd60fc](https://github.com/metaneutrons/snapcast-rs/commit/6cd60fca9db9df762621cdc998f0c25e4b626f86))

## [0.7.0](https://github.com/metaneutrons/snapcast-rs/compare/v0.6.0...v0.7.0) (2026-04-15)


### ⚠ BREAKING CHANGES

* ClientConnected carries Hello struct instead of flat fields

### Features

* ClientConnected carries Hello struct instead of flat fields ([cc4fe01](https://github.com/metaneutrons/snapcast-rs/commit/cc4fe01db2c8f4e216c2d49748571cc95e4afd8c))

## [0.6.0](https://github.com/metaneutrons/snapcast-rs/compare/v0.5.0...v0.6.0) (2026-04-12)


### Features

* --no-mdns and --mdns-name CLI flags for snapserver-rs ([30f7c35](https://github.com/metaneutrons/snapcast-rs/commit/30f7c3527d17429556329545381405fa76fa6a50))
* add mdns_enabled config for runtime mDNS control ([0dfbea9](https://github.com/metaneutrons/snapcast-rs/commit/0dfbea9553a23c307da7c9c97001c7be9554b567))
* full C++ API parity — AddStream, RemoveStream, StreamControl, notifications ([f780a91](https://github.com/metaneutrons/snapcast-rs/commit/f780a9101b456736afa67e70359b703358685da7))
* **server:** add F32AudioSender for embedded audio sources ([958d380](https://github.com/metaneutrons/snapcast-rs/commit/958d380f2be6d407436de3eb6625f0b277094dc4))
* **server:** add state persistence and SetStreamMeta command ([0fad761](https://github.com/metaneutrons/snapcast-rs/commit/0fad761bca1ea40985be2eae9ed6ac747cd94b87))
* **server:** auto-register clients in state and create groups on connect ([086022f](https://github.com/metaneutrons/snapcast-rs/commit/086022f3f58ab08db90756a21f4850710da07b1e))
* **server:** realtime pacing for F32 embedded sources ([b6caee3](https://github.com/metaneutrons/snapcast-rs/commit/b6caee365cde44df8328c38e5b4ab8405cdec250))
* **server:** typed ServerStatus API — no more JSON in library boundary ([53decec](https://github.com/metaneutrons/snapcast-rs/commit/53decec0468285ff757e0be56a9707e9796b9c22))
* **session:** per-stream chunk routing + mute filtering ([40b82e2](https://github.com/metaneutrons/snapcast-rs/commit/40b82e2af4e83c82f8cb29a3a90067fb12a722fb))
* **status:** full C++ wire-format compatible types ([981bfcf](https://github.com/metaneutrons/snapcast-rs/commit/981bfcf0fa0ba9a51e072affb71af21c074f6edb))
* **status:** typed StreamStatus enum with From&lt;&str&gt; conversion ([cee98fe](https://github.com/metaneutrons/snapcast-rs/commit/cee98fefb1a2c7f77aff5c18c5dcce58036df7a7))


### Bug Fixes

* correct Time response latency + handle broadcast lag ([556f41c](https://github.com/metaneutrons/snapcast-rs/commit/556f41c40d18abc3fe92b0707ecd340492209798))
* custom-protocol session_loop — drain outbound before select ([b839f6c](https://github.com/metaneutrons/snapcast-rs/commit/b839f6c40d835fd72ff610625371b21b7bdbe54c))
* gate server ChunkDecryptor to #[cfg(test)] only ([30ef650](https://github.com/metaneutrons/snapcast-rs/commit/30ef650cc7258c2a0699b9e6956dd4c994d9c621))
* generate UUID-formatted group IDs matching C++ snapserver ([cf6c4a1](https://github.com/metaneutrons/snapcast-rs/commit/cf6c4a132aa0588718972f705aaeb9a7f933fb31))
* handle ClientInfo (type 7) from streaming clients ([a840032](https://github.com/metaneutrons/snapcast-rs/commit/a84003290cea74ab6bff7df57b4e447c89e4ea24))
* never disconnect on unknown message types ([d18169b](https://github.com/metaneutrons/snapcast-rs/commit/d18169bc3388b21b7349edaa8a1bbe06740d8389))
* rename --no-mdns to --mdns-disable ([fa2f3d0](https://github.com/metaneutrons/snapcast-rs/commit/fa2f3d02d49a487f00489ed76abe13c0b7930df9))
* **server:** add flush(), fix Instant underflow in encoder gap detection ([0ef253c](https://github.com/metaneutrons/snapcast-rs/commit/0ef253cd3e7856af04e01ae14e8db56f9a966505))
* **server:** enterprise-grade fixes for F32AudioSender and encoder pacing ([1bb7ae0](https://github.com/metaneutrons/snapcast-rs/commit/1bb7ae01ca5f44135cae3f8ab475dcc8113d7e53))
* set refersTo on ServerSettings to match Hello request id ([0b564d7](https://github.com/metaneutrons/snapcast-rs/commit/0b564d70004dac2698a210aa98050543fbcd0019))
* Stream.OnProperties + Stream.OnUpdate notification broadcasting ([9195b0e](https://github.com/metaneutrons/snapcast-rs/commit/9195b0e0c36746be4209c53529b991cc467d4d0f))
* **tests:** fix encryption test destructuring and missing stream/field ([f8d31fd](https://github.com/metaneutrons/snapcast-rs/commit/f8d31fd50c97aec35cd84aa14f3c1a8749a2f7c3))
* three audit findings ([deb61b8](https://github.com/metaneutrons/snapcast-rs/commit/deb61b84843da9e18681cb6d2f426bc869be6ff0))
* three enterprise-grade audit findings ([36d61b0](https://github.com/metaneutrons/snapcast-rs/commit/36d61b0ce4becb3989db35c3a3424cf9b6a9e77e))
* three more audit findings ([d48d326](https://github.com/metaneutrons/snapcast-rs/commit/d48d326c6ed0387e8cf56d6e534154ab89e20f93))

## [0.5.0](https://github.com/metaneutrons/snapcast-rs/compare/v0.4.0...v0.5.0) (2026-04-10)


### Features

* **server:** re-export DEFAULT_ENCRYPTION_PSK for embedders ([edfb9f8](https://github.com/metaneutrons/snapcast-rs/commit/edfb9f86b4075807daec426d4f3e96a9d6ad5a13))

## [0.4.0](https://github.com/metaneutrons/snapcast-rs/compare/v0.3.1...v0.4.0) (2026-04-10)


### ⚠ BREAKING CHANGES

* **server:** add_stream() API — multi-stream, library owns encoding

### Features

* **encoder:** add PCM→f32 conversion warning to vorbis encoder ([07bf6e1](https://github.com/metaneutrons/snapcast-rs/commit/07bf6e1d0ccdf7de7674144b7a7d236c3ea597aa))
* **encoder:** one-time warnings on input/codec format mismatch ([f42c3c4](https://github.com/metaneutrons/snapcast-rs/commit/f42c3c4cc89d739414c1f636cac77d1fdb0666a6))
* encryption support in binaries with default PSK ([272585c](https://github.com/metaneutrons/snapcast-rs/commit/272585c3e9e78a92d1ec5685b647e70d3c0ebd5d))
* **server:** add_stream() API — multi-stream, library owns encoding ([8a51bd8](https://github.com/metaneutrons/snapcast-rs/commit/8a51bd8ec6d085f6cdec01814e8a9b754d74592e))
* **server:** emit GroupNameChanged, GroupClientsChanged, ServerUpdated events ([3e86590](https://github.com/metaneutrons/snapcast-rs/commit/3e86590b0a1328f2b8504533aa8df980dda0890f))
* **server:** include MAC address in ClientConnected event ([737f1b2](https://github.com/metaneutrons/snapcast-rs/commit/737f1b2f2a8b48d4cbb4e6ff035542d7318a9727))
* **server:** per-stream codec/format config via add_stream_with_config() ([0d57ca2](https://github.com/metaneutrons/snapcast-rs/commit/0d57ca25fae03aec1f9f4fac01e59c87aecca04d))
* **server:** redesign AudioFrame with AudioData enum (F32/Pcm) ([21fcc97](https://github.com/metaneutrons/snapcast-rs/commit/21fcc97fb7da94224a7057b17dcd75db75ae69d9))
* **server:** warn once on input/codec format mismatch ([1e53bf7](https://github.com/metaneutrons/snapcast-rs/commit/1e53bf7846eb9639df55f1dd8ebb3b9b04f413e0))


### Bug Fixes

* add readme path to all published crates for crates.io ([e889ac2](https://github.com/metaneutrons/snapcast-rs/commit/e889ac2e8e74aac50a33ce0b370dc263dac5af88))
* **client:** read stream format dynamically in cpal callback ([9c0b9e9](https://github.com/metaneutrons/snapcast-rs/commit/9c0b9e95dc29653aac4af435d8b8360fde80a19f))
* **server:** only create internal stream when no external streams configured ([c921065](https://github.com/metaneutrons/snapcast-rs/commit/c9210652e356a7fc9e7f4411f33143dff1d11f66))
* **server:** remove GroupClientsChanged, match C++ snapserver behavior ([09eccc1](https://github.com/metaneutrons/snapcast-rs/commit/09eccc1da0a23f333cfd23cbcaece7c055ab1be0))
* **server:** reuse encoder instance for codec header and stream encoding ([87614bc](https://github.com/metaneutrons/snapcast-rs/commit/87614bcf8bae67820d6e6759ecdc554e0f8c2208))
* **server:** route audio_tx through StreamManager encoder ([981c5b9](https://github.com/metaneutrons/snapcast-rs/commit/981c5b949217a046f9eb1e68a1e7411516399673))

## [0.3.1](https://github.com/metaneutrons/snapcast-rs/compare/v0.3.0...v0.3.1) (2026-04-10)


### Bug Fixes

* **ci:** tolerate already-published crates, use CARGO_REGISTRY_TOKEN env ([a5f9466](https://github.com/metaneutrons/snapcast-rs/commit/a5f9466be57f65f9d0c07ebf7edf24c843e354c1))

## [0.3.0](https://github.com/metaneutrons/snapcast-rs/compare/snapcast-rs-v0.2.0...snapcast-rs-v0.3.0) (2026-04-10)


### Features

* add structured logging to f32lz4 encoder/decoder ([c7ab264](https://github.com/metaneutrons/snapcast-rs/commit/c7ab26436d4d5b2ac229b27a162261e422ac377c))
* **binary:** platform-aware default audio backend ([4e704a6](https://github.com/metaneutrons/snapcast-rs/commit/4e704a629f3fb0c7dbd07c876ce4b244f515eafb))
* **binary:** wire JSON-RPC control + HTTP servers in snapserver-rs ([f1b130c](https://github.com/metaneutrons/snapcast-rs/commit/f1b130cc3e34a6fffc798e431c8218e2e254ee57))
* **client:** 100% functional equivalency with C++ snapclient ([187f226](https://github.com/metaneutrons/snapcast-rs/commit/187f226cbe89657c6f0dc790707207d85d47d9eb))
* **client:** add --daemon and --user CLI options (Unix) ([466893c](https://github.com/metaneutrons/snapcast-rs/commit/466893c68783dfe649626fe6e9160e73dd726a59))
* **client:** audio pump — library outputs f32 via audio_rx channel ([0678848](https://github.com/metaneutrons/snapcast-rs/commit/067884873c7425dd1ba1fec52e1954493cd99f30))
* **client:** cpal cross-platform audio backend — Windows support ([3c931c0](https://github.com/metaneutrons/snapcast-rs/commit/3c931c09a88395d075a94c91dd6e8afa49ebf65e))
* **client:** graceful shutdown on Ctrl-C ([5b5bee5](https://github.com/metaneutrons/snapcast-rs/commit/5b5bee5794323fb114fd0f740a69fbbe2afc1a66))
* **client:** implement ALSA and PulseAudio player backends ([940687f](https://github.com/metaneutrons/snapcast-rs/commit/940687f74465643d58800b197364629412a24caf))
* **client:** implement ClientSettings and CLI argument parsing ([78ad4c3](https://github.com/metaneutrons/snapcast-rs/commit/78ad4c3b881c86283a8faf50fcc2b1ccc9f9e1d4))
* **client:** implement Controller (main orchestrator) ([9167bd0](https://github.com/metaneutrons/snapcast-rs/commit/9167bd0dcb86910e0cdde86818aec0265fa65e1e))
* **client:** implement CoreAudio player backend ([d331cb3](https://github.com/metaneutrons/snapcast-rs/commit/d331cb34ab4ad1ec4c6a4c3d62c17d12f9065ee0))
* **client:** implement Decoder trait and PCM decoder ([d00bb20](https://github.com/metaneutrons/snapcast-rs/commit/d00bb20df7d9ffc49c037defb29e83d4d30125f3))
* **client:** implement DoubleBuffer and TimeProvider ([b4a4836](https://github.com/metaneutrons/snapcast-rs/commit/b4a48367c1515e4de804de57702c732f1d2c3128))
* **client:** implement FLAC decoder with symphonia ([b5c8440](https://github.com/metaneutrons/snapcast-rs/commit/b5c8440c6084f72463d6c265e038433d96a0c61e))
* **client:** implement mDNS discovery, WebSocket, and WSS connections ([09a598b](https://github.com/metaneutrons/snapcast-rs/commit/09a598b50fb76d7b14b2ce266a6598e38ab63459))
* **client:** implement Player trait and software volume ([667785d](https://github.com/metaneutrons/snapcast-rs/commit/667785d3c44ad3a91fe4714e9e6093999447eece))
* **client:** implement proper logging with --logsink and --logfilter ([7c4ece3](https://github.com/metaneutrons/snapcast-rs/commit/7c4ece3e022d5c081c7259d949b0a709a071e1c3))
* **client:** implement resampler and README ([7925d90](https://github.com/metaneutrons/snapcast-rs/commit/7925d90e7ae4fddb6abef2819f8870f665be0a39))
* **client:** implement Stream (time-synchronized PCM buffer) ([5cb3c21](https://github.com/metaneutrons/snapcast-rs/commit/5cb3c213bf01d4128a19768cb2017f0ea3b0b392))
* **client:** implement TCP connection with frame I/O ([d2645f2](https://github.com/metaneutrons/snapcast-rs/commit/d2645f27544183c6ddae3de0fff058a3520a5fd4))
* **client:** implement Vorbis and Opus decoders ([8d2f33c](https://github.com/metaneutrons/snapcast-rs/commit/8d2f33ce504dbe79b0a4bf5889ea255602af5640))
* **client:** implement Vorbis decoder with symphonia ([9bd3378](https://github.com/metaneutrons/snapcast-rs/commit/9bd33785a196e97d859cd2230b77188c085af22a))
* **client:** replace audiopus (C FFI) with opus-decoder (pure Rust) ([8852e40](https://github.com/metaneutrons/snapcast-rs/commit/8852e40dc097a9733a05cf9d26450789a9db8b91))
* custom binary protocol messages (feature-gated: custom-protocol) ([c8ea9a5](https://github.com/metaneutrons/snapcast-rs/commit/c8ea9a507b4c3b8a23d80efc68d3b1e3714e00ad))
* default codecs are now PCM + f32lz4 (pure Rust, zero C deps) ([264e12a](https://github.com/metaneutrons/snapcast-rs/commit/264e12a88cd2669c635eaf2251e84a6599197949))
* eliminate C dependencies with pure Rust FLAC + feature-gated codecs ([f2bf4bd](https://github.com/metaneutrons/snapcast-rs/commit/f2bf4bd9272ca4d8830c0d3462c629418268ac22))
* enterprise encryption wiring — EncoderConfig, key injection, integration tests ([36a9f1f](https://github.com/metaneutrons/snapcast-rs/commit/36a9f1fc55a5ca66048d8a33f79eb155298ba05c))
* f32lz4 codec — lossless compressed f32 transmission (feature-gated) ([1863cb7](https://github.com/metaneutrons/snapcast-rs/commit/1863cb78902d55654e5a616049dfe558f1bb94a7))
* feature-gate mdns on both server and client (default on) ([151a16f](https://github.com/metaneutrons/snapcast-rs/commit/151a16f708c7140a31c4a19598082632b2407cf5))
* FLAC as default codec, f32lz4 + encryption optional ([902d6e1](https://github.com/metaneutrons/snapcast-rs/commit/902d6e19f2a1e31ba25de06a87cd37d031de3ba1))
* optional ChaCha20-Poly1305 encryption for f32lz4 (--features encryption) ([1ce5fcf](https://github.com/metaneutrons/snapcast-rs/commit/1ce5fcf967c2ba48467b29c4d743a3dd661abffb))
* production-quality structured logging across all crates ([fb2c72c](https://github.com/metaneutrons/snapcast-rs/commit/fb2c72c00d0bba3218ba4721cec3ccb88020b442))
* **proto:** extract Timeval to types module, add SampleFormat ([fc9c835](https://github.com/metaneutrons/snapcast-rs/commit/fc9c835c60f84a6d5d56bb1057a1db475947451b))
* **proto:** implement all message types ([15979d2](https://github.com/metaneutrons/snapcast-rs/commit/15979d2b4252500d6b8b206763297bfcaa8b4878))
* **proto:** implement message factory and full frame serialization ([92ce52e](https://github.com/metaneutrons/snapcast-rs/commit/92ce52ef888ed4d11f89fd64edb2eed312ec5c0d))
* **proto:** wire custom binary protocol messages end-to-end ([8947cbe](https://github.com/metaneutrons/snapcast-rs/commit/8947cbe439a63ee4199d1bde9c92550f999086dc))
* **server:** 100% pure Rust by default — no C libraries needed ([1ed1823](https://github.com/metaneutrons/snapcast-rs/commit/1ed18236aa90717660cebebcbe3736a0f32ad9c3))
* **server:** audio_tx input channel — embedding apps can push f32 audio ([9c74568](https://github.com/metaneutrons/snapcast-rs/commit/9c74568d516a62e9dbaa3904aa55c7ed31b13b98))
* **server:** auth middleware on HTTP and TCP control ([6de075b](https://github.com/metaneutrons/snapcast-rs/commit/6de075bc15c6e29af3bf44db146b6c0a3f681660))
* **server:** client session management + wired SnapServer::run() ([b270d2e](https://github.com/metaneutrons/snapcast-rs/commit/b270d2ec6fc5268082ee4219befec3ae7a539d85))
* **server:** config file + HTTP/WebSocket/Snapweb — all deferred items done ([bc3d1ea](https://github.com/metaneutrons/snapcast-rs/commit/bc3d1ea1a9006ecb4bdd6dc6cb6431f1d85d89d3))
* **server:** default codec follows compiled features ([431aa13](https://github.com/metaneutrons/snapcast-rs/commit/431aa138bf8c86fddb943b28ead376239cb5ce1b))
* **server:** encoders — PCM, FLAC, Opus, Vorbis ([7af68d2](https://github.com/metaneutrons/snapcast-rs/commit/7af68d243d07330c58e2966de9d75e76c83d9d96))
* **server:** group/stream/client state model with JSON persistence ([6bd32ef](https://github.com/metaneutrons/snapcast-rs/commit/6bd32ef289b23360bfdfda0187b2a68f67be3826))
* **server:** JSON-RPC control API — all method handlers ([10a6f9a](https://github.com/metaneutrons/snapcast-rs/commit/10a6f9a3d48d04968e2441229e29ff85c2d6851e))
* **server:** JSON-RPC control transport + extension point wired ([db1a0e4](https://github.com/metaneutrons/snapcast-rs/commit/db1a0e4dfe56b2aab4bb364240fd81902a3039eb))
* **server:** JSON-RPC method/notification registry with proper response flow ([063c916](https://github.com/metaneutrons/snapcast-rs/commit/063c91651bb5040f093d454ae48f0a32fa7a3267))
* **server:** librespot + airplay stream reader specializations ([304d665](https://github.com/metaneutrons/snapcast-rs/commit/304d665aaaa2292e798db2cea3d7ccbb26fdf6a8))
* **server:** mDNS service advertisement + auth/config deferred ([1def82a](https://github.com/metaneutrons/snapcast-rs/commit/1def82aced99e703f0acfa2499fe8e2aa811a343))
* **server:** replace all stubs with real implementations ([3717946](https://github.com/metaneutrons/snapcast-rs/commit/37179463c6cd95a84eb40121e843769fa98ea511))
* **server:** scaffold snapcast-server library + snapserver-rs binary ([2117537](https://github.com/metaneutrons/snapcast-rs/commit/2117537f936e612b4f0e92438cb36d9e1ca09baa))
* **server:** stream manager — routes PCM through encoders to clients ([a5eba1f](https://github.com/metaneutrons/snapcast-rs/commit/a5eba1fbba96b0b94b139f525b919b5ebaed4a3b))
* **server:** stream readers — pipe, file, process, TCP ([773986a](https://github.com/metaneutrons/snapcast-rs/commit/773986aceae3318038989cc9858853ffba00d095))
* **server:** streaming client auth — AuthValidator trait + StaticAuthValidator ([4e2a52c](https://github.com/metaneutrons/snapcast-rs/commit/4e2a52c85599045c65c6182e7b093b51d3167b0c))
* **server:** typed ServerCommand API — no JSON-RPC detour for embedding ([fd17723](https://github.com/metaneutrons/snapcast-rs/commit/fd1772346511a2539fb4830ca12e144893458fd1))
* **server:** typed ServerEvent notifications for all state changes ([2f74ea5](https://github.com/metaneutrons/snapcast-rs/commit/2f74ea5917b50cf6dcdad403f2fe9145a7d540aa))


### Bug Fixes

* **alsa:** use CStr for HintIter (alsa crate 0.9 API) ([3f41265](https://github.com/metaneutrons/snapcast-rs/commit/3f4126559b2ef69377eee106c3fc6ed06baf99aa))
* **audio:** cpal callback pulls from Stream directly — no ring buffer ([fc2aefb](https://github.com/metaneutrons/snapcast-rs/commit/fc2aefb489ce1095b95ff771d28e9d87a5eeaee6))
* **binary:** forward codec features (flac, opus, vorbis, f32lz4) to server library ([2344723](https://github.com/metaneutrons/snapcast-rs/commit/2344723822e9a949cdc9268836d97896b1d0ad91))
* **binary:** forward f32lz4 feature to client library, enable by default ([943fe27](https://github.com/metaneutrons/snapcast-rs/commit/943fe270e67731055d06b41e8a764f02bb4b339c))
* **binary:** forward feature flags from snapclient-rs to snapcast-client ([36c6fd0](https://github.com/metaneutrons/snapcast-rs/commit/36c6fd051e33abdb845b499e2a6a95363bf223a0))
* **binary:** remove duplicate disconnect log — controller already logs it ([b4a885c](https://github.com/metaneutrons/snapcast-rs/commit/b4a885c0e19dd7f53648517e1defada2994796a4))
* **binary:** restore native CoreAudio + ALSA backends from v0.1.0 ([37d0345](https://github.com/metaneutrons/snapcast-rs/commit/37d034581e95fffbefc5dbddb632f7fea738923b))
* **binary:** spawn Ctrl-C handler before setup — always exits cleanly ([30cfb1d](https://github.com/metaneutrons/snapcast-rs/commit/30cfb1ddc94a03b6471dbc2ac7f60b1e5c22049c))
* **ci:** configure release-please for workspace — manifest mode ([8b70fad](https://github.com/metaneutrons/snapcast-rs/commit/8b70fad836e748cb06ac419e82284b6ca4236c5b))
* **ci:** correct release-please manifest format ([55a8459](https://github.com/metaneutrons/snapcast-rs/commit/55a8459c8a01d8c601e1bd57ac7e88de042399c0))
* **ci:** install libasound2-dev for Linux builds (cpal needs ALSA) ([67367e3](https://github.com/metaneutrons/snapcast-rs/commit/67367e3e3e2645cf93553923d4d088e4fd809d3e))
* **ci:** release-please simple mode with workspace toml path ([d56313d](https://github.com/metaneutrons/snapcast-rs/commit/d56313d49638510aa7e1063a44eb5d9fafd10d77))
* **ci:** remove sccache config from repo — local dev only ([6e461bf](https://github.com/metaneutrons/snapcast-rs/commit/6e461bfe70dde82ec3c117658b6741b8d5f3f574))
* **ci:** remove unnecessary i64 casts in time.rs (clippy on Linux) ([fedfac5](https://github.com/metaneutrons/snapcast-rs/commit/fedfac5871df818861d9116ad36a9eff69d5f309))
* clean Ctrl-C exit — process::exit(0) after mDNS shutdown ([c48b33c](https://github.com/metaneutrons/snapcast-rs/commit/c48b33ccc0fc691bf6bdfd788401db596a85eb0f))
* **client:** align CLI options with C++ snapclient ([45f1dda](https://github.com/metaneutrons/snapcast-rs/commit/45f1dda0deaa59c13390e9851a717c3b14f5f0f0))
* **client:** clean Stream with working hard_sync, no drift correction ([cd18914](https://github.com/metaneutrons/snapcast-rs/commit/cd189145455e4be4c8391bd3f5b0ac9e09d3ba62))
* **client:** compile_error when no audio backend instead of runtime bail ([666a61a](https://github.com/metaneutrons/snapcast-rs/commit/666a61a4c4b767071f8109bcb97d17f10e3f9e36))
* **client:** confirm audio pipeline works — Stream hard_sync is the bug ([e16a8e6](https://github.com/metaneutrons/snapcast-rs/commit/e16a8e6821e0096992aa6e406ae12b4851364ec5))
* **client:** correct ALSA/Pulse constructor args for Linux build ([485636b](https://github.com/metaneutrons/snapcast-rs/commit/485636bacf0e793193e282891cecdb3c9459a85f))
* **client:** don't clear shared stream on cleanup, handle None safely ([bf84ca6](https://github.com/metaneutrons/snapcast-rs/commit/bf84ca62fef0b2a85da9872d439ccaf82029b5d8))
* **client:** fix audio output issues across all player backends ([a43fc3f](https://github.com/metaneutrons/snapcast-rs/commit/a43fc3f0cf2a409930217af476d1e625e03aafd4))
* **client:** fix FLAC decoder — use SampleBuffer&lt;i16&gt; not &lt;i32&gt; ([51728c4](https://github.com/metaneutrons/snapcast-rs/commit/51728c4222fd9e38736efe517db60435681672f8))
* **client:** fix FLAC/Vorbis decoder output size (capacity vs frames) ([3e10e18](https://github.com/metaneutrons/snapcast-rs/commit/3e10e18abb839eac7092a16dfa701c68bb31351a))
* **client:** full drift correction matching C++ behavior ([d88e564](https://github.com/metaneutrons/snapcast-rs/commit/d88e5643e97c211a700c2c4c6dbefffab2e85b76))
* **client:** graceful shutdown — Stop command exits run() instead of reconnecting ([8883097](https://github.com/metaneutrons/snapcast-rs/commit/88830972b4720901e749efcb00ba72c150ad108c))
* **client:** multi-backend player selection via cfg features ([ef1f194](https://github.com/metaneutrons/snapcast-rs/commit/ef1f194c726bc8edee0f4de85032008dfb452fad))
* **client:** process WireChunks during time sync instead of dropping ([dd8f377](https://github.com/metaneutrons/snapcast-rs/commit/dd8f3772bcfc88c20f1af68f914d300075bd5c53))
* **client:** proper CoreAudio DAC delay from device properties ([4f25891](https://github.com/metaneutrons/snapcast-rs/commit/4f25891bd0ba0bf12448ba53b3b4ee7765ed7bf2))
* **client:** proper drift correction with adjusted chunk timestamps ([781ac9e](https://github.com/metaneutrons/snapcast-rs/commit/781ac9ee19f1cc3538a26ad043a6c11cf3f9f32c))
* **client:** quiet reconnect — warn once, then debug, exponential backoff ([b0675d6](https://github.com/metaneutrons/snapcast-rs/commit/b0675d61a1d93b259960fae1b147bb4d2ddf263b))
* **client:** reinitialize shared Stream in-place — binary player sees audio ([55c1382](https://github.com/metaneutrons/snapcast-rs/commit/55c1382b1a9caa0b5e9a608355284dac1ba1b10c))
* **client:** remove audio_pump remnants, cpal reads Stream directly ([dba9e47](https://github.com/metaneutrons/snapcast-rs/commit/dba9e4733a9f67c5b87fd9d356ad0cec8eabb16b))
* **client:** remove double-counted buffer period in DAC delay ([ebf2049](https://github.com/metaneutrons/snapcast-rs/commit/ebf204967a5cdaf96d62f13ba20ee095e801663f))
* **client:** replace send_request with send+recv to fix deadlock ([b819c52](https://github.com/metaneutrons/snapcast-rs/commit/b819c5288f2e1d2ccdea8e251c9bae049c673d36))
* **client:** set CoreAudio sample rate to match stream format ([d152e1f](https://github.com/metaneutrons/snapcast-rs/commit/d152e1f19a4e4c1517260813931868766fae09fe))
* **client:** single reader architecture — audio_pump is the only Stream reader ([1ae87b4](https://github.com/metaneutrons/snapcast-rs/commit/1ae87b4595350892c35ee5dc34a6b237bd7f84ea))
* **client:** use CLOCK_MONOTONIC for time sync (matching C++ steady_clock) ([0f6a962](https://github.com/metaneutrons/snapcast-rs/commit/0f6a9628f22bf6cb2877ec3f71daa604b54878b4))
* **client:** use mach_continuous_time on macOS for time sync ([55e7132](https://github.com/metaneutrons/snapcast-rs/commit/55e7132e8a91bbfe2ee308faf23191817019a419))
* **client:** use real MAC address instead of dummy zeros ([0dfe866](https://github.com/metaneutrons/snapcast-rs/commit/0dfe866ffb4194ec6cb6061b2686e4549be5996d))
* **client:** working Stream with hard_sync + soft sync ([a57b508](https://github.com/metaneutrons/snapcast-rs/commit/a57b5087602c920c83bb668adcb2b11e81cef35b))
* **control:** return 'Method not found' for unhandled JSON-RPC on TCP ([df79ef0](https://github.com/metaneutrons/snapcast-rs/commit/df79ef059f9714ac4d158e7fa0fae9c9bfde8697))
* **cpal:** use actual DAC delay from cpal timestamps instead of hardcoded 5ms ([3677040](https://github.com/metaneutrons/snapcast-rs/commit/367704028a23d8a599ed2e423e22df2a523c9457))
* cross-platform compilation (Linux, Windows, macOS) ([6416aea](https://github.com/metaneutrons/snapcast-rs/commit/6416aea344f91777468f4de7ba3dce54abe6565d))
* Ctrl-C exits within 1 second on both client and server ([cbde047](https://github.com/metaneutrons/snapcast-rs/commit/cbde0471ed501182cfd460e4d60619ee6cdfaff1))
* **f32lz4:** zero-conversion path for f32 audio input ([3ca3eb2](https://github.com/metaneutrons/snapcast-rs/commit/3ca3eb28a9a26652c9ca74ecc7747d5923d1931f))
* **flac:** generate header by encoding silent frames (flac-codec requires data) ([a1e3be3](https://github.com/metaneutrons/snapcast-rs/commit/a1e3be3f879ee4a24c301657cafc09e9c13aaca2))
* **flac:** raw libflac-sys FFI with write callback — header/frame separation ([56080cb](https://github.com/metaneutrons/snapcast-rs/commit/56080cb398097c8ef7d62c723f647496d4c66487))
* **flac:** use same encoder instance for header and frames ([8c8a544](https://github.com/metaneutrons/snapcast-rs/commit/8c8a544d66c47aa52779f3caadaf65cb71f212a8))
* force exit via OS thread — tokio sleep can't fire when runtime is blocked ([d2a4012](https://github.com/metaneutrons/snapcast-rs/commit/d2a4012a3c3cbb7a55541ec34b043bfecec650c3))
* HIGH audit — crash/security fixes ([a9b6f5c](https://github.com/metaneutrons/snapcast-rs/commit/a9b6f5c6df2fe60b79702f48d67dc8ade0717c7e))
* **http:** add debug log before TcpListener::bind for diagnostics ([882ca13](https://github.com/metaneutrons/snapcast-rs/commit/882ca1307c8474a926d418bba8095c60acb2ba84))
* mDNS hostname .local. suffix + FLAC encoder header with None total_bytes ([63e8a65](https://github.com/metaneutrons/snapcast-rs/commit/63e8a6582fa0ed67190ed217bd22be671c74ea2a))
* **mdns:** clean shutdown (no unregister spam) + hostname fix ([385ae53](https://github.com/metaneutrons/snapcast-rs/commit/385ae5352d4a1cf7a3d989773e8214ff7e54de77))
* **mdns:** drop mDNS before aborting tasks — clean Ctrl-C shutdown ([5fb6a90](https://github.com/metaneutrons/snapcast-rs/commit/5fb6a907043270d59148d47d433e79e28633ee8e))
* **mdns:** graceful shutdown — unregister before stopping daemon ([6d385ea](https://github.com/metaneutrons/snapcast-rs/commit/6d385eaa462f355135220b7a39ff1660ac02a992))
* **mdns:** just shutdown daemon on drop — no unregister attempt ([fadff3e](https://github.com/metaneutrons/snapcast-rs/commit/fadff3e5192bf112adc2884f7ccf85f767ad0f2e))
* **player:** detect format from Stream, handle 32-bit f32lz4 correctly ([2fea112](https://github.com/metaneutrons/snapcast-rs/commit/2fea1123ecedfcf3173a6d2fd6c82d0c747e74d6))
* **player:** start cpal immediately — don't wait for AudioFrame gate ([6ae5c44](https://github.com/metaneutrons/snapcast-rs/commit/6ae5c44aa5fb4e732ea52e263ccdfee41c5779cc))
* remove all allow(dead_code) — zero exemptions, zero TODOs ([587b06a](https://github.com/metaneutrons/snapcast-rs/commit/587b06a97cf8bb504f4cde2a56a7d30455416df3))
* remove all blanket #![allow] and dead code from binary modules ([c57478d](https://github.com/metaneutrons/snapcast-rs/commit/c57478d809175f9928eb093416a92c5b0495e826))
* remove duplicate lz4_flex feature in client Cargo.toml ([72faaf8](https://github.com/metaneutrons/snapcast-rs/commit/72faaf8789f18ac786d63521fdb425a8508b4766))
* remove last allow(dead_code) — unused ManagedStream.name field removed ([7a42595](https://github.com/metaneutrons/snapcast-rs/commit/7a42595ac2a43a80b66cd493b727ba5ae449f688))
* remove unwrap/expect from library code ([8d779e7](https://github.com/metaneutrons/snapcast-rs/commit/8d779e7e8e039bffa7a272a673fe4e5c23d42c01))
* **server:** add f32lz4 to CLI help, replace panic with error propagation ([da71da2](https://github.com/metaneutrons/snapcast-rs/commit/da71da2446f96895cbf1298464baf95bede4a191))
* **server:** deep audit — wire all channels, fix all TODOs ([ca0eccd](https://github.com/metaneutrons/snapcast-rs/commit/ca0eccd70f9292175d3a941b6964cadb9964368e))
* **server:** default codec PCM until FLAC streaming encoder is fixed ([cedca6c](https://github.com/metaneutrons/snapcast-rs/commit/cedca6c8e260d5bc6f292d279cfb3cd7c47a5a2d))
* **server:** eliminate all TODOs — settings push + stream control fully routed ([7d4dd82](https://github.com/metaneutrons/snapcast-rs/commit/7d4dd8277602d975887d9a737cb2f9e0ebfd8b18))
* **server:** generate codec header from config when no streams exist yet ([c3dae89](https://github.com/metaneutrons/snapcast-rs/commit/c3dae89f1343ad60ec6dae0e615f30008f703ae3))
* **server:** match chunk size to FLAC block size (1152 frames) ([d451d47](https://github.com/metaneutrons/snapcast-rs/commit/d451d472947bcdcfaa5ef4e023e1487a4926e1ed))
* **server:** persistent streaming FLAC encoder — keeps state across chunks ([44e96d1](https://github.com/metaneutrons/snapcast-rs/commit/44e96d1cb71821526046d39a77f6042b5c0bd259))
* **server:** push volume/latency changes to streaming clients ([02e4b87](https://github.com/metaneutrons/snapcast-rs/commit/02e4b87c10101a816ca80483635d8ecab7089f2b))
* **server:** sample-count-based chunk timestamps instead of wall clock ([cb7d601](https://github.com/metaneutrons/snapcast-rs/commit/cb7d6011fe5fc743619fdcf68235658ac6d50333))
* **server:** switch FLAC encoder to flac-bound (libflac streaming API) ([4e222dd](https://github.com/metaneutrons/snapcast-rs/commit/4e222ddd39acbe97dd285ea2ec0aed0b62691891))
* **server:** use first-buffered-chunk timestamp for encoded output ([6c88495](https://github.com/metaneutrons/snapcast-rs/commit/6c88495f71e2d99c5db6d9867cd8f59b03d395c1))
* **server:** use monotonic clock for time sync (mach_continuous_time/CLOCK_MONOTONIC) ([0c676de](https://github.com/metaneutrons/snapcast-rs/commit/0c676de1d6672144079786f48c9f4560ba3561ff))
* **test:** encryption tests must explicitly set codec to f32lz4 ([37333bd](https://github.com/metaneutrons/snapcast-rs/commit/37333bd390437f49ef8ab6d69922ec78222d90a2))
* workspace snapcast-client dep default-features=false for cross-platform ([6c94c2a](https://github.com/metaneutrons/snapcast-rs/commit/6c94c2a99ebf21b7f6a517b9d119540ca8b04d62))
