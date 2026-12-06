# FLAC encoder evaluation: pure Rust vs. vendored C

**Status:** **Implemented, 2026-06-30.**  
**Re-evaluated with `rusty_flac`: 2026-12-06 (feature-gated integration added).**
`crates/snapcast-server/src/encoder/flac.rs` now encodes FLAC with `flacenc`
(pure Rust). `libflac-sys`, CMake, and the C-toolchain build requirement are
gone, and `snapcast-server` is now free of `unsafe` entirely. This document
records why FLAC encoding *was* C, what changed on crates.io to make a
pure-Rust move viable, why `flacenc` was chosen, and where `rusty_flac`
currently stands for this repository.

## TL;DR

**Migrated to [`flacenc`](https://crates.io/crates/flacenc).** The original
decision (2026-06-30) was based on a real correctness spike where both
`flacenc` and
[`oxideav-flac`](https://crates.io/crates/oxideav-flac) passed chunked
streaming encode/decode bit-exactly via two independent decoders, including
the partial-block edge case. `flacenc` won on maturity and dependency
footprint without giving up API fit.

On 2026-12-06, we re-evaluated documentation-level crate landscape changes and
added
[`rusty_flac`](https://crates.io/crates/rusty_flac) to this write-up. It looks
technically promising for a wider FLAC envelope (including 32-bit and high
sample rates), now passes this repository's spike harness (same
header-once/chunked-stream shape used for the other candidates), and is now
available as an opt-in server codec backend (`rusty_flac`). The project
decision still remains unchanged: **keep `flacenc` as the default** while
using `rusty_flac` as the widening-path option.

## Why FLAC encoding was C (history)

`snapcast-server`'s FLAC encoder had flipped implementations twice before
this, both times for protocol-correctness reasons, not lack of trying pure
Rust:

1. Originally `flac-bound` (C bindings).
2. Switched to [`flac-codec`](https://crates.io/crates/flac-codec) (pure
   Rust, zero C dependency) — explicitly verified on Windows at the time.
3. Reverted to `flac-bound`, then to the current `libflac-sys`, the same
   day: `flac-codec` produced **complete standalone FLAC files** per
   `encode()` call, but the Snapcast wire protocol needs a **continuous
   stream of raw frames** (header once, then per-`WireChunk` frame bytes).
   Each call's file-level framing leaked into the frame stream, causing
   client decode errors (`frame header reserved bit`).

`libflac-sys` vendored the real libFLAC C source and built it via CMake at
compile time, uniformly on every platform (no system package needed). It
worked correctly. The only real cost was that it wasn't pure Rust: a
`flac`-feature build needed a C/C++ toolchain + CMake available, which is
otherwise unnecessary for this project — and the FLAC write-callback was the
last `unsafe` block in `snapcast-server`. Both are now gone.

## Why revisit now

A 2026-06-30 crates.io search for FLAC crates surfaced several actively
maintained pure-Rust encoders that didn't exist (or weren't relevant) when
the `flac-codec` attempt was reverted. Re-checking made sense rather than
assuming the landscape was still the same.

## Candidates surveyed

| Crate | Downloads | Verdict |
|---|---|---|
| **`flacenc`** | 1.06M | ✅ Selected — implemented in this repo |
| **`rusty_flac`** | 8.7K | ✅ Passes in-repo spike; promising for wider format support |
| **`oxideav-flac`** | 7.2K | ✅ Architecturally excellent fit, revisit later — see below |
| `libflac-rs` | 52 | ❌ Ruled out — see below |
| `flac-io` | 145 | ❌ Ruled out — see below |

**`libflac-rs`** ("bit-exact pure-Rust port of libFLAC") looked promising
from its naming, but a full read of its public API found no incremental
encode path anywhere in the crate. `Encoder::encode_frames(&self, ...)`
takes `&self` (immutable) and the struct holds only encoder *settings*, no
mutable encode state — it cannot remember a frame counter or prediction
history between calls. Its own doc comment gives away the actual design
target: *"the byte stream **MAME/CHD** embeds"* (CHD is the MAME emulator's
disc-image format) — built to encode one complete, known-in-advance track
in one shot, not to take live chunks over time. Same structural limitation
that broke `flac-codec`.

**`flac-io`**'s own crate-level doc comment states its purpose directly:
*"It exists for steganography, watermarking, forensic analysis, and any
audio work that needs the decoded sample plane with a guarantee that a
decode followed by an encode preserves the data exactly."* A decode →
re-encode-to-a-complete-file round-trip tool, by design. Its `encoder`
module exposes zero public items beyond a single top-level `encode(&audio)
-> Vec<u8>` — no lower-level escape hatch.

## The original two real candidates (2026-06-30)

**`flacenc`** (Google, 2022–present): the convenience API
(`encode_with_fixed_block_size`) is whole-buffer, same shape as
`flac-codec`. But it also exports `encode_fixed_size_frame(config,
&framebuf, frame_number, &stream_info) -> Frame` at the crate root — a
lower-level per-block function we call ourselves, holding `frame_number` as
our own field. `Frame`, `StreamInfo`, and `MetadataBlock` each implement
`BitRepr` independently (`.write()` into any `BitSink`), so a frame and the
header serialize to bytes separately — exactly "header once, frame bytes
per chunk."

**`oxideav-flac`** (part of the `OxideAV` multi-codec framework — the same
`Encoder` trait used here is also implemented for cinepak, h264, tta, and
magicyuv): a first-class push/pull streaming API —
`send_frame(&Frame::Audio(..))` / `receive_packet() -> Packet` — the same
shape as FFmpeg's `avcodec_send_frame`/`avcodec_receive_packet`. The header
(STREAMINFO) is exposed separately via `encoder.output_params().extradata`,
populated immediately at construction with placeholder stats for the
fields a live stream can't know yet (total samples, min/max frame size,
MD5) — matching exactly how our current `libflac-sys` header already works.
`receive_packet()` only ever yields raw frame-data packets. Frame numbering
persists on the encoder's own internal state across the whole session — one
less invariant for an integration to track than `flacenc` requires.

## Additional candidate added in re-evaluation: `rusty_flac` (2026-12-06)

[`rusty_flac`](https://crates.io/crates/rusty_flac) was not available at the
time of the original migration decision. Its published API and crate metadata
make it interesting for this project's open question (32-bit and >96 kHz FLAC):

- `Encoder::new(sample_rate, channels, bits_per_sample)` style API with
  streaming push/finalize semantics.
- 8/16/24/32-bit encode support claims and sample-rate coverage up to full
  FLAC header range.
- Very lean mandatory dependency surface (only optional `libm` at runtime;
  dev dependencies excluded).

Current caveats for this repository:

- The performance/compression claims in its README are self-reported and were
  not independently reproduced in this repo yet.
- It has a much shorter public track record than `flacenc`.
- It now passes this repo's streaming-wire compatibility spike (header-once +
  chunked frame stream with independent decoder verification) and is
  integrated as a feature-gated backend, but full real-path throughput
  benchmarking versus `flacenc` is still pending.

## Spike: does it actually round-trip?

The API shape isn't enough on its own — `flac-codec` *looked* usable too,
right up until real decoders rejected its output. So before trusting the
pure-Rust options, all tested candidates were run through a harness that
mimics the production input:
1152-frame blocks (`snapserver-rs`'s actual `FLAC_BLOCK_FRAMES`), 48 kHz /
16-bit / stereo, header emitted once with placeholder stats, frame bytes
concatenated per chunk — tested with both a block-aligned duration and one
with a 240-frame partial final input chunk. Alignment refers to the
1,152-frame input chunks, not the candidate's output blocks. OxideAV's
default 4,096-frame output blocks buffer input across several calls; the tool
reports packets emitted before and during flush separately. Bit-exact
decoding after flush does not verify one packet per input chunk.

Verified two independent ways: the **real C reference libFLAC** (`flac -t`,
completely independent of all three Rust candidates) and **`symphonia`**
(independent Rust decoder used only for spike verification).

| | `flac -t` (C reference) | `symphonia` (independent verifier) |
|---|---|---|
| **flacenc**, aligned | ✅ OK | ✅ bit-exact, 288,000/288,000 samples |
| **flacenc**, partial-tail | ✅ OK | ✅ bit-exact, 288,480/288,480 samples |
| **oxideav-flac**, aligned | ✅ OK | ✅ bit-exact, 288,000/288,000 samples |
| **oxideav-flac**, partial-tail | ✅ OK | ✅ bit-exact, 288,480/288,480 samples |
| **rusty_flac**, aligned | ✅ OK | ✅ bit-exact, 288,000/288,000 samples |
| **rusty_flac**, partial-tail | ✅ OK | ✅ bit-exact, 288,480/288,480 samples |

This directly disproves the failure mode that killed `flac-codec` — none of
the tested streaming candidates leak header bytes into the frame stream,
confirmed by an independent decoder rather than internal self-consistency.

Packet cadence from the spike run also matches each encoder's expected model:

- `flacenc`: one packet per fed chunk (aligned: 125 + 0 on flush; partial:
  126 + 0 on flush).
- `oxideav-flac`: buffered packets with a flush tail (aligned: 35 + 1 on
  flush; partial: 35 + 1 on flush).
- `rusty_flac`: one packet per full block with final-tail flush behavior
  (aligned: 125 + 0 on flush; partial: 125 + 1 on flush).

Tool: [`tools/flac-encoder-spike`](../tools/flac-encoder-spike). Run it
yourself with `cd tools/flac-encoder-spike && cargo run --release`.

**Not yet tested by the spike:** sustained throughput/CPU cost under real
load and broader real-path performance behavior under production load.

## Comparison: integration ergonomics

Against the real trait we'd implement
(`crates/snapcast-server/src/encoder/mod.rs`): synchronous, one
`encode(&mut self, input: &AudioData) -> Result<EncodedChunk>` call per
chunk, `header() -> &[u8]` borrowed from a stored field.

| | `flacenc` | `rusty_flac` | `oxideav-flac` |
|---|---|---|---|
| `header()` | Build once via `Stream::write`, cache as a field | Build once via `stream_info_placeholder().stream_header()`, cache as a field | Build once via `FLAC_MAGIC ++ extradata`, cache as a field |
| `encode()` per chunk | `FrameBuf::with_size` → `.fill_interleaved()` → `encode_fixed_size_frame()` → `frame.write()` | `push_interleaved()` → `take_frames()`; final tail via `finish_frames()` | Build `AudioFrame` → `send_frame()` → drain `receive_packet()` loop |
| Frame numbering | We own and increment it ourselves | Encoder owns internal frame sequence | Encoder owns it internally |
| Tuning knobs | `config::Encoder`: stereo/subframe coding, block size, multithread | compression level + block size (plus other encoder knobs) | `FlacEncoderOptions`: compression level, padding, streamable-subset |
| Per-chunk allocation | Yes (`FrameBuf`) | Yes (encoded frame `Vec<u8>` packets) | Yes (LE-byte `Vec`) |

All three are workable from an API-fit perspective. `oxideav-flac` and
`rusty_flac` both own more of the packetization state internally; `flacenc`
gives us the most explicit low-level control and is already integrated in this
repo.

## Comparison: maturity

Based on crate metadata and in-repo spike/testing evidence:

| | `flacenc` | `rusty_flac` | `oxideav-flac` |
|---|---|---|---|
| Downloads | 1.06M | 8.7K | 7.2K |
| Track record | 4+ years, published comparison report vs. reference encoder | Newer (created 2026-08), fast release cadence | ~8 months, actively developed, part of multi-codec framework |
| Own test suite | Mature suite; already exercised via this repo's spike & integration tests | Has its own tests/benchmarks and now passes this repo's spike | Passed this repo's spike and has dedicated roundtrip tests upstream |
| API stability | `0.5.x` | `0.5.x` | `0.0.x` — semver says anything can break |
| Security advisories | none known | none known | none known |
| MSRV | Works under repo toolchain | crate metadata states Rust 1.85 | latest release metadata states Rust 1.95 (earlier releases used 1.80) |
| Dependency footprint | With `default-features = false`: `crc`/`heapless`/`md-5`/`num-traits` | Very slim runtime deps (optional `libm`) | Pulls `oxideav-core` + `oxideav-id3`; heavier transitive graph than slimmed `flacenc` |

## Decision

`flacenc` (with `default-features = false`) remains the selected default.
For the original decision, both originally tested candidates were
bitstream-verified correct, so this wasn't a correctness call — `flacenc`'s
longer track record, broader adoption, and lean dependency footprint made it
the safer long-term dependency for this project's audio path.

This isn't a rejection of `oxideav-flac` — its API is arguably the more
natural fit for our streaming use case, it passed every test we threw at
it, and it's part of an actively and seriously developed project. It's
simply earlier in its lifecycle than we'd want to depend on for this today.
**Worth a second look once it reaches a more established release** (a
`0.x` past the earliest `0.0` stage, a longer track record, broader
adoption).

This also is not a rejection of `rusty_flac`. It is now a validated option at
the spike level and integrated as an opt-in backend in
`snapcast-server`/`snapserver-rs` (`--codec rusty_flac` with feature
`flac-rusty`). Default guidance remains: keep `flacenc` as default, and use
`rusty_flac` when wider FLAC format support (32-bit and >96 kHz) is required.

## What the migration did

`crates/snapcast-server/src/encoder/flac.rs` was rewritten against `flacenc`:

- The encoder buffers incoming interleaved PCM and emits fixed 1152-sample
  FLAC frames via `flacenc::encode_fixed_size_frame`, with the `fLaC` marker +
  STREAMINFO header built once via `Stream::write`. This keeps the on-wire
  stream byte-structurally the same as the libFLAC version (same frame
  cadence, same fixed-block-size STREAMINFO, same "empty result while
  buffering" contract the server's stream loop already relies on), so every
  existing test stays green.
- `libflac-sys` and its `cmake` build dependency are dropped; the `flac`
  feature now pulls only `flacenc` (no system library, no C toolchain).
- The FLAC write-callback was the last `unsafe` in `snapcast-server`, so the
  crate is now entirely `unsafe`-free under its `#![deny(unsafe_code)]`.
- Validated three independent ways: the existing end-to-end round trip
  (server encode → `symphonia` client decode) in `snapcast-tests/tests/audio.rs`,
  unit tests for 16-bit, 24-bit, buffering cadence, and header/frame
  separation, and a manual `flac -t` (C reference) pass over the production
  buffering output.

The compression-level option (`0..=8`) is still accepted and validated for
CLI/API compatibility, but `flacenc` has no libFLAC-style preset ladder, so
the level is mapped to `flacenc`'s LPC search order rather than reproducing
libFLAC's exact presets (the server never sets it — it's always empty in
practice).

### Supported format envelope (the one behavioral narrowing)

`flacenc` 0.5.x verifies a narrower format envelope at construction than the
vendored libFLAC did:

| Parameter | `flacenc` (now) | libFLAC (before) |
|---|---|---|
| Bit depth | 8–24-bit | up to 32-bit |
| Sample rate | ≤ 96 kHz | up to ~655 kHz |
| Channels | 1–8 | 1–8 |

Every default and realistic Snapcast configuration (`48000:16:2` default,
plus 24-bit and ≤ 96 kHz) is unaffected — this matches the codec table in the
README, which already documents FLAC as 16/24-bit. A stream requesting 32-bit
depth, a rate above 96 kHz, or more than 8 channels now fails at encoder
construction. `FlacEncoder::new` checks these bounds up front and returns an
explicit, actionable error (e.g. *"FLAC (flacenc) supports up to 24-bit
samples, got 32-bit — use a 16- or 24-bit sample format, or a different
codec"*) rather than letting `flacenc`'s opaque `VerifyError` surface as a
generic init failure. Down-quantizing 32-bit to 24-bit was considered but
rejected: it would silently degrade resolution and risk a mismatch between the
STREAMINFO bit depth and the stream's negotiated sample format, so failing
loudly with a clear remedy is the safer default. These limits, and the
channel-interleaving alignment of the streaming buffer, are covered by unit
tests in `flac.rs`.
