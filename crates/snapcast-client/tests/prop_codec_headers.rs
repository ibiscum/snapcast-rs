//! Wave-3 property/fuzz test: codec-header parser robustness.
//!
//! For every default-reachable decoder (PCM, FLAC, Vorbis, Opus), feed arbitrary
//! `CodecHeader.payload` bytes — any length, truncated, garbage, or crafted to look
//! like a real header — into the untrusted codec-header parsing path
//! (RIFF/WAVE, fLaC/STREAMINFO, OggS/Vorbis, Opus pseudo-header / OpusHead).
//!
//! The single invariant under test: `create()` / `set_header()` must NEVER panic.
//! It must return `Ok` or `Err` for any input. A genuine panic/overflow here would be
//! a real robustness bug in production parsing code (these headers arrive over the
//! network from an untrusted server), so we deliberately do NOT wrap anything in
//! `should_panic` or narrow the input domain to dodge such a case.
//!
//! Uses DEFAULT features only. The `flac`, `opus`, and `vorbis` decoder modules are
//! declared unconditionally in `decoder/mod.rs` (only `f32lz4` is feature-gated), so
//! all four parsers are reachable without `f32lz4`/`encryption`.

use proptest::prelude::*;

use snapcast_client::decoder::{Decoder, PcmDecoder};
use snapcast_proto::message::codec_header::CodecHeader;

fn arb_len() -> impl Strategy<Value = usize> {
    let boundaries = prop::sample::select(vec![
        0usize, 1, 3, 4, 7, 8, 11, 12, 15, 16, 18, 19, 26, 27, 28, 33, 34, 41, 42, 255, 256,
        1023, 1024, 2047,
    ]);
    prop_oneof![
        6 => 0..=256usize,
        3 => 257..=1024usize,
        1 => 1025..=2048usize,
        4 => boundaries,
    ]
}

/// Arbitrary codec-header payload bytes.
///
/// Length spans empty to 2 KiB with weighted buckets plus parser-relevant boundaries.
/// This keeps runs fast while preserving deep parser coverage around magic/length edges.
/// `any::<u8>()` gives fully arbitrary bytes (garbage).
fn arb_payload() -> impl Strategy<Value = Vec<u8>> {
    arb_len().prop_flat_map(|len| prop::collection::vec(any::<u8>(), len))
}

/// A payload that starts with a codec's magic prefix, then arbitrary bytes.
///
/// Pure random bytes almost never reproduce a 4-8 byte magic marker, so most random
/// inputs bail out at the magic check before exercising the deeper field-parsing logic
/// (chunk walking, bit-field extraction, segment tables, length arithmetic). Seeding a
/// valid prefix forces proptest past the magic gate and fuzzes the code that actually
/// does index math on attacker-controlled lengths/counts.
fn arb_payload_with_prefix(prefix: &'static [u8]) -> impl Strategy<Value = Vec<u8>> {
    arb_payload().prop_map(move |mut rest| {
        let mut v = Vec::with_capacity(prefix.len() + rest.len());
        v.extend_from_slice(prefix);
        v.append(&mut rest);
        v
    })
}

fn header(codec: &str, payload: Vec<u8>) -> CodecHeader {
    CodecHeader {
        codec: codec.to_string(),
        payload,
    }
}

proptest! {
    // ---- PCM: RIFF/WAVE header via PcmDecoder::set_header ----

    #[test]
    fn prop_pcm_set_header_never_panics(payload in arb_payload()) {
        let h = header("pcm", payload);
        let mut dec = PcmDecoder::new();
        // Ok or Err both acceptable; the only failure mode is a panic (which aborts the test).
        let _ = dec.set_header(&h);
    }

    // "RIFF" + "WAVE" gate: force proptest past the magic check so the chunk-walking
    // loop (which does `chunk_size` arithmetic on arbitrary bytes) is exercised.
    #[test]
    fn prop_pcm_set_header_riff_prefixed_never_panics(payload in arb_payload_with_prefix(b"RIFF")) {
        let mut payload = payload;
        // Splice "WAVE" into offsets 8..12 when the buffer is long enough, so more inputs
        // clear both magic checks and reach chunk parsing.
        if payload.len() >= 12 {
            payload[8..12].copy_from_slice(b"WAVE");
        }
        let h = header("pcm", payload);
        let mut dec = PcmDecoder::new();
        let _ = dec.set_header(&h);
    }

    // ---- FLAC: fLaC + STREAMINFO via decoder::flac::create ----

    #[test]
    fn prop_flac_create_never_panics(payload in arb_payload()) {
        let h = header("flac", payload);
        let _ = snapcast_client::decoder::flac::create(&h);
    }

    #[test]
    fn prop_flac_create_magic_prefixed_never_panics(payload in arb_payload_with_prefix(b"fLaC")) {
        let h = header("flac", payload);
        let _ = snapcast_client::decoder::flac::create(&h);
    }

    // ---- Vorbis: OggS page + Vorbis id header via decoder::vorbis::create ----

    #[test]
    fn prop_vorbis_create_never_panics(payload in arb_payload()) {
        let h = header("ogg", payload);
        let _ = snapcast_client::decoder::vorbis::create(&h);
    }

    #[test]
    fn prop_vorbis_create_oggs_prefixed_never_panics(payload in arb_payload_with_prefix(b"OggS")) {
        let h = header("ogg", payload);
        let _ = snapcast_client::decoder::vorbis::create(&h);
    }

    // ---- Opus: Opus pseudo-header / OpusHead via decoder::opus::create ----

    #[test]
    fn prop_opus_create_never_panics(payload in arb_payload()) {
        let h = header("opus", payload);
        let _ = snapcast_client::decoder::opus::create(&h);
    }

    #[test]
    fn prop_opus_create_opushead_prefixed_never_panics(payload in arb_payload_with_prefix(b"OpusHead")) {
        let h = header("opus", payload);
        let _ = snapcast_client::decoder::opus::create(&h);
    }

    // Opus pseudo-header magic (0x4F505553, little-endian) prefix — reaches the
    // rate/bits/channels field parsing path rather than the OpusHead branch.
    #[test]
    fn prop_opus_create_pseudo_magic_prefixed_never_panics(
        payload in arb_payload_with_prefix(&[0x53, 0x55, 0x50, 0x4F])
    ) {
        let h = header("opus", payload);
        let _ = snapcast_client::decoder::opus::create(&h);
    }
}
