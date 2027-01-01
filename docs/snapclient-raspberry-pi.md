# Build, install and run `snapclient-rs` on Raspberry Pi

`snapclient-rs` depends on `snapcast-client` and `snapcast-proto` via workspace
path dependencies, so building from this repository root uses the local crates
from the same revision.

## 1) Create a source bundle on your dev machine

```bash
git archive --format=tar.gz --prefix=snapcast-rs/ HEAD -o snapcast-rs-src.tar.gz
```

## 2) Copy to Raspberry Pi and unpack

```bash
scp snapcast-rs-src.tar.gz pi@<pi-host>:/home/pi/
ssh pi@<pi-host>
tar xzf /home/pi/snapcast-rs-src.tar.gz
cd /home/pi/snapcast-rs
```

## 3) Install build prerequisites

```bash
sudo apt update
sudo apt install -y build-essential pkg-config libasound2-dev libavahi-compat-libdnssd1 libavahi-compat-libdnssd-dev curl ca-certificates
```

## 4) Install Rust toolchain (if needed)

```bash
curl https://sh.rustup.rs -sSf | sh -s -- -y
. "$HOME/.cargo/env"
```

## 5) Build from workspace root

General machine-local optimization:

```bash
RUSTFLAGS="-C target-cpu=native" \
  CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 \
  CARGO_PROFILE_RELEASE_LTO=thin \
  cargo build -j 1 -p snapclient-rs --release --no-default-features --features "mdns,f32lz4,resampler,adaptive-resampling,alsa-backend,flac-rusty-decode"
```

Raspberry Pi 4 Model B (Revision 1.5) explicit variant:

```bash
RUSTFLAGS="-C target-cpu=cortex-a72 -C target-feature=+crc,+crypto" \
  CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 \
  CARGO_PROFILE_RELEASE_LTO=thin \
  cargo build -j 1 -p snapclient-rs --release --no-default-features --features "mdns,f32lz4,resampler,adaptive-resampling,alsa-backend,flac-rusty-decode"
```

Raspberry Pi 3 Model B Plus Rev 1.3 explicit variant:

```bash
RUSTFLAGS="-C target-cpu=cortex-a53 -C opt-level=3 -C panic=abort" \
    CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 \
    CARGO_PROFILE_RELEASE_LTO=thin \
    cargo build -j 1 -p snapclient-rs --release --no-default-features --features "mdns,f32lz4,resampler,adaptive-resampling,alsa-backend,flac-rusty-decode"
```

## 6) Install binary

```bash
sudo install -Dm755 target/release/snapclient-rs /usr/local/bin/snapclient-rs
snapclient-rs --help
```

## Optional offline build (vendored crates)

Vendor dependencies before creating the tarball:

```bash
mkdir -p .cargo
cargo vendor vendor > .cargo/config.toml
tar czf snapcast-rs-src-vendored.tar.gz --exclude .git --exclude target .
```

## Start with a known-good Raspberry Pi command

List output devices once:

```bash
snapclient-rs --player alsa --list
```

Then start with ALSA backend, pinned device, and conservative latency:

```bash
snapclient-rs \
  --player alsa \
  --soundcard "default" \
  --latency 120 \
  --logfilter "*:info,snapcast_client::stream:debug,snapclient_rs::player:debug" \
  "tcp://<snapserver-host>:1704"
```

If your build does not include `alsa-backend`, use:

```bash
snapclient-rs \
  --player cpal \
  --soundcard "default" \
  --latency 120 \
  --logfilter "*:info,snapcast_client::stream:debug,snapclient_rs::player:debug" \
  "tcp://<snapserver-host>:1704"
```

### Handshake compatibility note (temporary)

Current `snapclient-rs` prefers upstream-style Hello request/response semantics.
For legacy snapserver behavior that does not correlate `ServerSettings` to Hello
via `refers_to`, the client keeps a temporary fallback handshake path.
This legacy server-side behavior should be removed; the fallback is intended to
be dropped once server deployments are updated.

## 8) Tune latency in 2–3 steps

1. **Baseline**: run with `--latency 120` for 10–15 minutes.
2. **If underruns remain** (`buffer underrun or overrun`): increase to `--latency 180`.
3. **If stable at 180**: try lowering to `--latency 150` (or `120`) and keep the
   lowest value that stays clean in logs.

Keep `--soundcard` fixed while tuning so only latency changes between runs.

## 9) Switch this host's group to `MPD` (auto-detect group id)

Run this on the Snapserver host. It finds the group containing a client whose
Snapcast host name matches `hostname -s`, then switches that group to stream
`MPD` without hardcoded IDs:

```bash
HOSTNAME_SHORT="$(hostname -s)"
SNAPSERVER_JSONRPC="${SNAPSERVER_JSONRPC:-http://127.0.0.1:1780/jsonrpc}"

STATUS_JSON="$(curl -sS -X POST "$SNAPSERVER_JSONRPC" \
  -H 'content-type: application/json' \
  --data '{"id":1,"jsonrpc":"2.0","method":"Server.GetStatus"}')"

GROUP_ID="$(printf '%s' "$STATUS_JSON" | perl -MJSON::PP -e '
  my $host = lc($ENV{HOSTNAME_SHORT} // q());
  my $j = decode_json(join q(), <>);
  for my $g (@{ $j->{result}{server}{groups} // [] }) {
    for my $c (@{ $g->{clients} // [] }) {
      my $name = lc($c->{host}{name} // q());
      if ($name eq $host) { print $g->{id}; exit 0; }
    }
  }
  exit 1;
')"

test -n "$GROUP_ID" || { echo "No matching local group found for host: $HOSTNAME_SHORT" >&2; exit 1; }

curl -sS -X POST "$SNAPSERVER_JSONRPC" \
  -H 'content-type: application/json' \
  --data "{\"id\":2,\"jsonrpc\":\"2.0\",\"method\":\"Group.SetStream\",\"params\":{\"id\":\"$GROUP_ID\",\"stream_id\":\"MPD\"}}"
echo
```
