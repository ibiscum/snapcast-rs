# Build and install `snapclient-rs` on Raspberry Pi from this repository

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

```bash
cargo build -p snapclient-rs --release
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

## 8) Tune latency in 2–3 steps

1. **Baseline**: run with `--latency 120` for 10–15 minutes.
2. **If underruns remain** (`buffer underrun or overrun`): increase to `--latency 180`.
3. **If stable at 180**: try lowering to `--latency 150` (or `120`) and keep the
   lowest value that stays clean in logs.

Keep `--soundcard` fixed while tuning so only latency changes between runs.
