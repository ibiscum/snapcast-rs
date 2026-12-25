# Cargo Feature Matrix

This matrix is derived from each crate's `[features]` section and shows what each feature enables.

Notes:
- These are Cargo build-time features, not runtime CLI flags.
- `snapcast-client/flac-rusty-decode` is a dependency feature of `snapcast-client`. When building `snapclient-rs`, enable it via forwarded feature syntax in the `--features` list (for example: `snapcast-client/flac-rusty-decode`).

## `snapcast-proto`

| Feature | Enables local features | Enables optional deps | Forwards to other crates |
|---|---|---|---|
| `custom-protocol` | — | — | — |
| `encryption` | — | `hkdf`, `sha2` | — |

## `snapcast-client`

| Feature | Enables local features | Enables optional deps | Forwards to other crates |
|---|---|---|---|
| `default` | — | — | — |
| `websocket` | — | `tokio-tungstenite`, `futures-util` | — |
| `tls` | `websocket` | `tokio-rustls`, `rustls`, `rustls-native-certs` | — |
| `resampler` | — | `rubato`, `audioadapter-buffers`, `rtrb` | — |
| `adaptive-resampling` | `resampler` | — | — |
| `f32lz4` | — | `lz4_flex` | — |
| `encryption` | `f32lz4` | `chacha20poly1305` | `snapcast-proto/encryption` |
| `custom-protocol` | — | — | `snapcast-proto/custom-protocol` |
| `flac-rusty-decode` | — | `rusty_flac` | — |

## `snapcast-server`

| Feature | Enables local features | Enables optional deps | Forwards to other crates |
|---|---|---|---|
| `default` | `flac` | — | — |
| `flac` | — | `flacenc` | — |
| `flac-rusty` | — | `rusty_flac` | — |
| `opus` | — | `audiopus`, `audiopus_sys` | — |
| `vorbis` | — | `vorbis_rs`, `ogg` | — |
| `f32lz4` | — | `lz4_flex` | — |
| `encryption` | `f32lz4` | `chacha20poly1305` | `snapcast-proto/encryption` |
| `custom-protocol` | — | — | `snapcast-proto/custom-protocol` |

## `snapclient-rs`

| Feature | Enables local features | Enables optional deps | Forwards to other crates |
|---|---|---|---|
| `default` | `mdns`, `f32lz4` | — | — |
| `mdns` | — | `mdns-sd` | — |
| `f32lz4` | — | — | `snapcast-client/f32lz4` |
| `websocket` | — | — | `snapcast-client/websocket` |
| `tls` | — | — | `snapcast-client/tls` |
| `resampler` | — | — | `snapcast-client/resampler` |
| `adaptive-resampling` | `resampler` | — | `snapcast-client/adaptive-resampling` |
| `custom-protocol` | — | — | `snapcast-client/custom-protocol` |
| `encryption` | — | — | `snapcast-client/encryption` |
| `alsa-backend` | — | — | — |

## `snapserver-rs`

| Feature | Enables local features | Enables optional deps | Forwards to other crates |
|---|---|---|---|
| `default` | `mdns` | — | `snapcast-server/default` |
| `flac` | — | — | `snapcast-server/flac` |
| `flac-rusty` | — | — | `snapcast-server/flac-rusty` |
| `opus` | — | — | `snapcast-server/opus` |
| `vorbis` | — | — | `snapcast-server/vorbis` |
| `f32lz4` | — | — | `snapcast-server/f32lz4` |
| `mdns` | — | `astro-dnssd` | — |
| `custom-protocol` | — | — | `snapcast-server/custom-protocol` |
| `encryption` | — | — | `snapcast-server/encryption` |

## `snapcast-tests`

| Feature | Enables local features | Enables optional deps | Forwards to other crates |
|---|---|---|---|
| `custom-protocol` | — | — | `snapcast-proto/custom-protocol`, `snapcast-client/custom-protocol`, `snapcast-server/custom-protocol` |
| `encryption` | — | — | `snapcast-client/encryption`, `snapcast-server/encryption` |
| `flac-rusty` | — | — | `snapcast-server/flac-rusty` |
| `alsa-backend` | — | — | — |
