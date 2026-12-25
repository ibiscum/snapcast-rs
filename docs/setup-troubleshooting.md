# setup troubleshooting

This quick guide covers common setup/build/playback issues and the fastest
commands to isolate them.

## 1) Build/link errors

### `snapserver-rs` fails to link with `unable to find library -ldns_sd`

Install the Bonjour compatibility development package:

```bash
sudo -A apt-get install -y libavahi-compat-libdnssd-dev
```

Then re-run:

```bash
RUSTFLAGS="-C target-cpu=native" cargo build -j 1 -p snapserver-rs
```

## 2) Find the correct output device and mixer control

List `snapclient-rs` output devices and their indices:

```bash
./target/release/snapclient-rs --list
```

List ALSA PCM names (`default`, `plughw:X,Y`, etc.):

```bash
aplay -L
```

List ALSA hardware cards/devices:

```bash
aplay -l
```

List ALSA mixer controls on card 0:

```bash
amixer -c 0 scontrols
```

### Choosing `--soundcard` and `--mixer hardware:<CONTROL>`

For `HDA Intel PCH, CX20590 Analog`, start with:

- soundcard: `plughw:CARD=PCH,DEV=0`
- mixer: `hardware:Master`

Example:

```bash
./target/release/snapclient-rs --player alsa --mixer hardware:Master --soundcard plughw:CARD=PCH,DEV=0 tcp://<server>:1704
```

If `Master` does not control audible volume, try this order:

1. `hardware:Speaker`
2. `hardware:Digital`
3. `hardware:PCM`
4. `hardware:Headphone`

Use HDMI devices (`DEV=3`, `DEV=7`, `DEV=8`) only when audio should go to an
HDMI sink. Prefer `plughw:*` over `hw:*` unless you explicitly need direct,
no-conversion device access.

## 2.1) Mixer troubleshooting (`--mixer`)

### Start with software mixer

Use software mixer first to validate the audio path independent of ALSA mixer
control naming:

```bash
./target/release/snapclient-rs --player alsa --mixer software --soundcard plughw:CARD=PCH,DEV=0 tcp://<server>:1704
```

### Move to hardware mixer after audio works

Once playback is audible, switch to hardware mixer:

```bash
./target/release/snapclient-rs --player alsa --mixer hardware:Master --soundcard plughw:CARD=PCH,DEV=0 tcp://<server>:1704
```

If `Master` does not affect output loudness, try `Speaker`, then `Digital`,
then `PCM`, then `Headphone` (from `amixer -c 0 scontrols`).

### Expected behavior

- `software`: volume is applied in client DSP before writing samples.
- `hardware:<CONTROL>`: volume is applied through ALSA mixer control.
- `none`: no volume changes are applied by the client.

## 3) No sound although client is connected

### Basic checks

1. Verify local audio output path first:

```bash
speaker-test -D default -c 2 -t sine -f 1000 -l 1
```

2. Verify a known-good local Snapcast tone source:

```bash
snapserver-rs --stream-port 1804 --codec pcm --source "process:///usr/bin/ffmpeg?name=TestTone&sampleformat=48000:16:2&params=-hide_banner%20-loglevel%20error%20-f%20lavfi%20-i%20sine=frequency=1000:sample_rate=48000%20-f%20s16le%20-ac%202%20-ar%2048000%20-"
```

3. Connect client locally:

```bash
./target/release/snapclient-rs --player cpal --mixer software --soundcard default tcp://127.0.0.1:1804
```

### Useful debug command

```bash
RUST_LOG=trace,snapclient_rs=trace,snapcast_client=trace,snapcast_client::stream=trace ./target/release/snapclient-rs --player cpal --mixer software --soundcard default tcp://127.0.0.1:1804
```

### Common findings

- `--player alsa --soundcard hw:X,Y` now auto-negotiates ALSA sample format in
  this order: `FLOAT_LE` -> `S32_LE` -> `S16_LE`.
  If the device does not support float, snapclient-rs keeps direct `S32_LE`
  when available and only falls back to `S16_LE` as a last resort.
  If none of these formats are supported, use `plughw:X,Y` or CPAL selection.
- CPAL may hit runtime backend errors on some systems (for example
  `snd_pcm_avail_delay ... I/O error (5)`). In that case, test ALSA backend
  directly with `--player alsa`.
- For encrypted streams, a PSK mismatch can look like "connected but silent".
  Ensure server and client `--encryption-psk` values are identical.

### Snapweb settings to verify

If client and server logs look healthy but output is still silent, check
Snapweb state:

1. Client is assigned to the expected group.
2. Group/client is not muted.
3. Group/client volume is above zero.
4. The selected stream/source in the group is the active one with audio.

When testing tone/debug sources, refresh Snapweb and confirm the group did not
switch back to a different stream.

## 4) Time sync note

`diff_ms` (logged as `monotonic_offset_ms`) is based on a monotonic clock
domain, not wall-clock time. Large offset values can be normal across hosts and
are not automatically a failure.

## 5) When to enable `resampler` / `adaptive-resampling`

Enable resampling when the stream sample rate and playback-device sample rate
are different.

Typical examples:

- stream at `44100 Hz`, output device at `48000 Hz`
- output device supports only specific rates (common on USB/HDMI/Bluetooth)
- long-running ALSA playback with small clock drift (adaptive mode helps)

For `48000 Hz` stream + `48000 Hz` output (your current logs), resampling is
usually not needed.

Summary:

- same rates: usually no practical benefit
- different rates: needed to avoid pitch/speed artifacts or playback issues
