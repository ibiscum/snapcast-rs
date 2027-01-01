# snapclient-rs and snapserver-rs CLI reference

This document explains all command-line arguments and options for:

- `snapclient-rs`
- `snapserver-rs`

Notes:

- Values shown as defaults are current at the time of writing.
- Some flags are feature-gated and only appear in `--help` if that feature is enabled.

## snapclient-rs

Usage:

```bash
snapclient-rs [OPTIONS] [URL]
```

### Positional argument

- `URL` (optional)
  - Format: `tcp://<host>[:<port>]`, `ws://<host>[:<port>]`, or `wss://<host>[:<port>]`
  - `ws://` requires the `websocket` feature, `wss://` requires `websocket` + `tls`.
  - If an explicit port is invalid (`0`, negative, non-numeric, or out of range), it is ignored and the scheme default is used.
  - URL path/query/fragment components are ignored for endpoint selection.
  - Examples:
    - `tcp://192.168.1.10:1704`
    - `ws://snapserver.local:1780`
    - `wss://snapserver.local:1788`
    - `tcp://[::1]:1704`
    - `tcp://snapserver.local:1704`
  - If omitted:
    - with mDNS feature: defaults to service URI `tcp://_snapcast._tcp` and resolves it via mDNS
    - without mDNS feature: startup fails unless an explicit URL is provided

### Options

- `--host <HOST>` (deprecated)
  - Legacy host override retained for upstream CLI compatibility.
  - Prefer passing a positional URL (`tcp://<host>[:<port>]`).

- `--port <PORT>` (deprecated)
  - Legacy port override retained for upstream CLI compatibility.
  - Only used with `tcp` transport, and primarily together with `--host`.

- `-i, --instance <INSTANCE>`
  - Instance id for multiple client instances on one host.
  - Default: `1`

- `--hostID <HOST_ID>`
  - Unique host id (default is MAC-derived when empty).
  - Default: empty string

- `--cert`, `--cert-key`, `--key-password`, `--server-cert[=<PATH>]`
  - TLS options for `wss://` only.
  - For `tcp://` and `ws://`, these flags are rejected.
  - `--cert` and `--cert-key` must be provided together when client authentication is used.
  - `--key-password` is only accepted together with `--cert` and `--cert-key`.
  - Encrypted private keys are currently not supported.
  - `--server-cert` without a path keeps native/system trust roots only (no extra CA file).

- `-l, --list`
  - List PCM devices from the listing backend.
  - On Linux, omitting `--player` lists ALSA PCM hints, including virtual/plugin devices, with their ALSA descriptions, matching the reference client's default; this does not change the CPAL playback default. Use `--player cpal` to list CPAL output devices and their supported configurations. ALSA listing does not report supported sample formats.
  - On Linux, an enumeration error exits unsuccessfully; an empty list is not an error.

- `-s, --soundcard <SOUNDCARD>`
  - Output device selector: `default`, a CPAL output-device index/name, or an ALSA PCM name.
  - ALSA `--list` indexes are informational; ALSA selection currently requires the PCM name.
  - Examples: `--soundcard default`, `--soundcard 2`, `--soundcard "USB DAC"`, `--player alsa --soundcard "plughw:CARD=PCH,DEV=0"`.

- `--latency <LATENCY>`
  - Additional audio-device latency in milliseconds.
  - Default: `0`

- `--sampleformat <SAMPLEFORMAT>`
  - Rejected for playback. The player negotiates the output format.

- `--player <PLAYER>`
  - Playback backend selector without parameters.
  - `cpal` is always supported (default).
  - `alsa` is supported on Linux when snapclient-rs is built with feature `alsa-backend`.

- `--mixer <MIXER>`
  - Mixer mode and optional params: `software|hardware|script|none[:<params>]`.
  - Default: `software`
  - On Linux, `hardware[:<control>]` uses a playback volume control on the
    default ALSA mixer. If no usable control is found at startup, the client
    warns and uses software volume.

- `-d, --daemon[=<PRIORITY>]` (Unix)
  - Daemonize process.
  - Attach the optional priority (nice) with `=`, e.g. `--daemon=-3`.
    Valid range: `-20` through `19`, inclusive. If omitted, the priority is `-3`.
  - Negative nice values require permission to raise priority. Use `--daemon=0` if
    the current nice value is zero and you do not have that permission.
  - The parent reports success after the daemon initializes locally, not after
    the server connects or audio begins.

- `--user <USER>` (Unix)
  - Rejected. Start the process as the intended user instead.

- `--logfilter <LOGFILTER>`
  - Log filters: `<tag>:<level>[,<tag>:<level>]*`.
  - Default: `*:info`
  - A single level like `info` is accepted as shorthand for `*:info`.
  - Tags can be aliases such as `Stream` or Rust targets such as `snapcast_client::stream`.
    For example: `*:info,snapcast_client::stream:debug`.
  - Built-in tag aliases (case-insensitive):
    - `Stream`, `Stats`, `Latency` → `snapcast_client::stream`
    - `Controller` → `snapcast_client::controller`
    - `Connection` → `snapcast_client::connection`
    - `TimeProvider`, `Time_Provider` → `snapcast_client::time_provider`
    - `Player`, `CoreAudioPlayer`, `AlsaPlayer`, `PulsePlayer` → `snapclient_rs::player`
    - `Flac`, `FlacDecoder` → `snapcast_client::decoder::flac`
    - `Opus`, `OpusDecoder` → `snapcast_client::decoder::opus`
    - `Ogg`, `OggDecoder` → `snapcast_client::decoder::vorbis`
  - A nonblank `RUST_LOG` takes precedence and uses tracing syntax (e.g. `info,snapcast_client::stream=debug`).
    When `RUST_LOG` is unset, `--logfilter` is translated to tracing directives and applied.
    Invalid filters fail at startup.

- `--encryption-psk <ENCRYPTION_PSK>` (feature: `encryption`)
  - Pre-shared key for `f32lz4e` decryption.
  - If omitted, built-in default key is used.

- `-h, --help`
  - Print help.

- `-V, --version`
  - Print version and enabled compile-time feature options.

### client examples

```bash
# explicit server
snapclient-rs tcp://192.168.1.50:1704

# IPv6
snapclient-rs "tcp://[fe80::1234%wlan0]:1704"

# list output devices
snapclient-rs --list

# list CPAL output devices and supported configurations
snapclient-rs --player cpal --list

# add latency compensation
snapclient-rs --latency 80 tcp://snapserver.local:1704

# additional features
RUSTFLAGS="-C target-cpu=native" cargo build --features "websocket flac alsa-backend" --release -j1
```

## snapserver-rs

Usage:

```bash
snapserver-rs [OPTIONS]
```

### Options

- `-c, --config <CONFIG>`
  - Config file path.
  - Default: `/etc/snapserver.conf`

- `--stream-port <STREAM_PORT>`
  - TCP port for binary audio protocol (client connections).

- `--stream-bind-address <STREAM_BIND_ADDRESS>`
  - Bind address for binary audio protocol.

- `--control-port <CONTROL_PORT>`
  - TCP port for JSON-RPC control.

- `--control-bind-address <CONTROL_BIND_ADDRESS>`
  - Bind address for JSON-RPC control.

- `--http-port <HTTP_PORT>`
  - HTTP port for JSON-RPC and Snapweb.

- `--http-bind-address <HTTP_BIND_ADDRESS>`
  - Bind address for HTTP endpoint.

- `--doc-root <DOC_ROOT>`
  - Path to Snapweb static files.

- `--buffer <BUFFER>`
  - Audio buffer size in milliseconds.

- `--codec <CODEC>`
  - Default codec.
  - Supported values include: `f32lz4`, `f32lz4e`, `pcm`, `flac`, `flac-rusty`, `opus`, `ogg`.
  - `flac-rusty` is available only when built with feature `flac-rusty`; on
    the wire this still advertises codec `flac` to clients.

- `--sampleformat <SAMPLEFORMAT>`
  - Default sample format (`<rate>:<bits>:<channels>`).

- `--encryption-psk <ENCRYPTION_PSK>` (feature: `encryption`)
  - Pre-shared key for `f32lz4e` encryption.

- `--source <SOURCES>`
  - Stream source URI (repeatable).
  - Can be passed multiple times.

- `--auth`
  - Require authentication on control/HTTP/WebSocket APIs.

- `--auth-secret <AUTH_SECRET>`
  - Secret to sign/verify control API auth tokens.
  - Required if `--auth` is enabled.

- `--mdns-disable` (feature: `mdns`)
  - Disable mDNS advertisement.

- `--mdns-name <MDNS_NAME>` (feature: `mdns`)
  - mDNS service name (default service name is Snapserver).

- `--logfilter <LOGFILTER>`
  - Log filter string.
  - Default: `info`
  - A nonblank `RUST_LOG` takes precedence.

- `-h, --help`
  - Print help.

- `-V, --version`
  - Print version and enabled compile-time feature options.

## source URI reference for --source

Format:

```text
scheme:///<path-or-endpoint>?key=value&key=value
```

Common query params:

- `name=<stream-name>` stream name shown in status/control APIs
- `sampleformat=<rate>:<bits>:<channels>` source format override

### pipe source

- Scheme: `pipe`
- Path: FIFO path
- Example:

```text
pipe:///run/snapcast/snapfifo?name=Music&sampleformat=48000:16:2
```

### file source

- Scheme: `file`
- Path: PCM/WAV file path
- Reader loops on EOF and paces playback in real time.
- RIFF/WAVE inputs are scanned for a `data` chunk; if parsing fails, the file is replayed as raw PCM.
- Example:

```text
file:///home/pi/music.raw?name=File&sampleformat=48000:16:2
```

### process source

- Scheme: `process`
- Path: executable path
- Query params:
  - `params=<arg string>` process argument string
- Example:

```text
process:///usr/bin/ffmpeg?name=Tone&sampleformat=48000:16:2&params=-f lavfi -i sine=frequency=1000:sample_rate=48000 -f s16le -ac 2 -ar 48000 -
```

### tcp source

- Scheme: `tcp`
- Endpoint: `tcp://<host>[:port]`
- Default port if omitted: `4953`
- Example:

```text
tcp://0.0.0.0:4953?name=TcpIn&sampleformat=48000:16:2
```

### librespot source

- Scheme: `librespot`
- Starts `librespot` internally and reads stdout PCM.
- Query params:
  - `devicename` default `Snapcast`
  - `bitrate` default `320`
  - `username` (must be provided together with `password`)
  - `password` (must be provided together with `username`)
  - `cache`
  - `volume` default `100`
  - `normalize` `true|false` (case-insensitive) default `false`
  - `autoplay` `true|false` (case-insensitive) default `false`
  - Invalid boolean values are rejected.
  - Partial credentials are rejected.
- Example:

```text
librespot:///librespot?name=Spotify&sampleformat=48000:16:2&devicename=LivingRoom&bitrate=320
```

### airplay source

- Scheme: `airplay`
- Starts `shairport-sync` internally and reads stdout PCM.
- Query params:
  - `devicename` default `Snapcast`
  - `port` default `5000` (valid range `1..=65535`)
  - `password` optional
- Example:

```text
airplay:///shairport-sync?name=AirPlay&sampleformat=44100:16:2&devicename=Kitchen&port=5000
```

## Practical server examples

```bash
# minimal
snapserver-rs --source "pipe:///tmp/snapfifo?name=Music"

# multiple sources
snapserver-rs \
  --source "pipe:///run/snapcast/radio.pcm?name=Radio&sampleformat=48000:16:2" \
  --source "process:///usr/bin/ffmpeg?name=Tone&sampleformat=48000:16:2&params=-f lavfi -i sine=frequency=1000:sample_rate=48000 -f s16le -ac 2 -ar 48000 -"

# secure control API
snapserver-rs --auth --auth-secret "change-me" --source "pipe:///tmp/snapfifo?name=Music"
```

## Notes on precedence

- `snapserver-rs` loads config file first, then applies CLI overrides.
- Repeatable `--source` values override config sources when provided on CLI.
