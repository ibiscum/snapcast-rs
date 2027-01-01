# snapclient-rs buffers, latency, and sync logs

This note explains how `snapclient-rs` keeps audio in sync with Snapserver, how
`--latency` affects behavior, and how to read `Hard sync` log lines.

## Buffer model

There are three relevant buffer layers:

1. **Queued decoded audio chunks** in the client stream (`PcmChunk` queue).
2. **Target playout buffer** in milliseconds (`buffer_ms`) that decides how far
   behind server time playback should run.
3. **Drift history buffers** (mini/short/long) that store recent timing error
   samples (`age_usec`) and use medians to decide soft vs hard correction.

The drift-history windows are:

- mini: 20 samples (fast jitter reaction)
- short: 100 samples (soft correction driver)
- long: 500 samples (stable long-term reference)

## How target buffer is computed

The effective stream target buffer is computed from server settings and local
additional latency:

```text
effective_buffer_ms = max(server.buffer_ms - server.latency - client.latency, 0)
```

- `server.buffer_ms`: base buffer announced by Snapserver.
- `server.latency`: server-side stream latency correction.
- `client.latency`: your CLI `--latency` value (additional device latency).

See also [cli-reference.md](./cli-reference.md) and
[snapclient-raspberry-pi.md](./snapclient-raspberry-pi.md).

## What `--latency` does in practice

`--latency` is a timing compensation knob in milliseconds.

- **Higher `--latency`**: more conservative timing, usually fewer resync events,
  but higher end-to-end delay.
- **Lower `--latency`**: lower delay, but more sensitive to jitter and device
  scheduling variance.

For Raspberry Pi tuning, start conservative and lower step-by-step only if
stable.

## Soft sync vs hard sync

- **Soft sync**: tiny playback-rate nudges (very small ppm-level corrections)
  when drift is small and consistent.
- **Hard sync**: reposition playback cursor (skip/insert silence) when drift is
  too large or persistent.

Hard sync is expected occasionally on jittery systems; frequent hard sync means
latency/device/network tuning is needed.

## Reading the log lines

Example:

```text
Hard sync: buffer full, |median| > 2ms median=-2409
Hard sync: short buffer full, |short_median| > 5ms short_median=11437
```

Interpretation:

- `median=-2409` means long-window median drift is **-2409 µs** (about -2.4 ms),
  exceeding the 2 ms long-buffer hard-sync threshold.
- `short_median=11437` means short-window median drift is **+11437 µs**
  (about +11.4 ms), exceeding the 5 ms short-buffer threshold.
- Sign indicates drift direction around the target timing. If values regularly
  flip between negative and positive, that typically points to jitter or
  oscillating correction pressure.

If a copied line ends with just `short_median` and no value, it is typically a
truncated journal/output capture rather than a different log format.

## State diagram (sync behavior)

```mermaid
stateDiagram-v2
    [*] --> HardSync
    HardSync: Initial align / re-align
    SoftSync: Normal playout with tiny rate correction

    HardSync --> SoftSync: Chunk aligned to target buffer
    SoftSync --> HardSync: |median| > 2ms (long)
    SoftSync --> HardSync: |short_median| > 5ms (short)
    SoftSync --> HardSync: |mini_median| > 50ms (mini)
    SoftSync --> HardSync: |age| > 500ms
    SoftSync --> SoftSync: Small drift => rate nudges
```

## Sequence diagram (one playout cycle)

```mermaid
sequenceDiagram
    participant S as Snapserver
    participant C as Controller
    participant T as Stream
    participant P as Audio player

    S->>C: ServerSettings(buffer_ms, latency)
    C->>T: set_buffer_ms(max(buffer_ms - latency - --latency, 0))
    S->>C: WireChunk (decoded to PCM chunk)
    C->>T: add_chunk(...)
    P->>T: get_player_chunk(server_now, dac_time, frames)
    T->>T: Compute age_usec and medians
    alt Threshold exceeded
        T->>T: Hard sync (seek/insert silence)
        T-->>P: Audio (realigned)
    else Small drift
        T->>T: Soft sync (tiny rate correction)
        T-->>P: Audio (continuous)
    end
```

## Jitter minimization (Raspberry Pi)

Use the following steps as a practical baseline on Pi systems.

### 1) Prefer wired Ethernet and verify link quality

```bash
ip -br link
ethtool eth0
```

Look for `state UP` and `Speed: 1000Mb/s` (or stable Fast Ethernet on older Pi
hardware).

### 2) Set CPU governor to `performance`

```bash
for p in /sys/devices/system/cpu/cpu[0-9]*/cpufreq/scaling_governor; do
  echo performance | sudo -A tee "$p" >/dev/null
done
cat /sys/devices/system/cpu/cpu*/cpufreq/scaling_governor
```

This reduces frequency-scaling latency spikes under bursty load.

### 3) Run `snapclient-rs` with conservative latency first

```bash
snapclient-rs \
  --player alsa \
  --soundcard default \
  --latency 120 \
  --logfilter "*:info,snapcast_client::stream:debug" \
  "tcp://<snapserver-host>:1704"
```

If `Hard sync` logs remain frequent, try `--latency 150`, then `180`.

### 4) Keep one fixed backend/device while tuning

Test only one variable at a time (latency). Do not switch `--player` or
`--soundcard` between runs during comparison.

### 5) Check that stream/device sample rates match

```bash
snapclient-rs --player cpal --list
```

This lists CPAL output devices and reported configurations. The Linux default
`snapclient-rs --list` instead lists ALSA PCM device names and descriptions,
matching the reference client; it does not report supported sample formats.
Use `aplay -L` for an additional ALSA PCM listing. Prefer a 48 kHz end-to-end
path when your Snapserver stream is 48 kHz.

### 6) Reduce competing background load

Quickly spot CPU pressure before/while playback:

```bash
uptime
top -b -n1 | head -n 20
```

If needed, stop heavy transient jobs (package builds, indexing, media
transcoding) while validating audio stability.

### Optional: Wi-Fi band switch helper (2.4 GHz / 5 GHz)

If wired Ethernet is not possible, you can pin a dual-band SSID to 5 GHz
(or force 2.4 GHz for range tests) with:

Find your WLAN interface name:

```bash
sudo iw dev | awk '$1=="Interface"{print $2}'
```

List SSIDs by band (set `BAND=5` or `BAND=2.4`):

```bash
BAND=5; IFACE=wlp3s0; sudo wpa_cli -i "$IFACE" scan >/dev/null; sleep 3; sudo wpa_cli -i "$IFACE" scan_results | awk -F '\t' -v band="$BAND" 'NR>2 {freq=$2+0; ssid=$5; if (ssid=="") next; if ((band=="5" && freq>=4900 && freq<=5900) || (band=="2.4" && freq>=2400 && freq<=2500)) print ssid}' | sort -u
```

If that returns empty, show the currently associated SSID/band directly:

```bash
IFACE=wlp3s0; sudo iw dev "$IFACE" link | awk -F': ' '/SSID|freq/ {print $2}'
```

```bash
perl scripts/wifi-band-switch.pl --ssid "<your-ssid>" --band 5 --ifname wlp3s0
```

You can omit `--ssid` to use the current SSID automatically:

```bash
perl scripts/wifi-band-switch.pl --band 5 --ifname wlan0
```

List matching APs first without reconnecting:

```bash
perl scripts/wifi-band-switch.pl --ssid "<your-ssid>" --band 5 --ifname wlan0 --list
```

The helper picks the strongest access point in the requested band and requests
reassociation via `wpa_cli`. In `--list` mode, if scan triggering is denied, it
falls back to cached `wpa_cli` scan data and (if needed) current-link details
from `iw`.

Recommendation: if 5 GHz gets unstable at your client position, switch back to
2.4 GHz explicitly:

```bash
perl scripts/wifi-band-switch.pl --ssid "<your-ssid>" --band 2.4 --ifname wlan0
```

### 7) 3-command memory split mini-check (anon/file/shared)

Set the PID once (example uses `snapclient-rs`):

```bash
PID="$(pgrep -n snapclient-rs)"
```

Then run exactly these three commands:

```bash
pmap -x "$PID" | tail -n 1
```

```bash
grep -E '^(Rss|Pss|Shared_Clean|Shared_Dirty|Private_Clean|Private_Dirty|Anonymous|Swap):' "/proc/$PID/smaps_rollup"
```

```bash
ps -p "$PID" -o pid,comm,%cpu,%mem,vsz,rss --no-headers
```

How to document findings:

- Record `VIRT/VSZ` and `RSS` separately (large VSZ alone is not a leak).
- From `smaps_rollup`, summarize:
  - **Anonymous** + `Private_*` = process-private memory pressure.
  - `Shared_*` = shared/file-backed pages.
  - `Swap` > 0 and growing = reclaim pressure risk.
- Add timestamp + uptime/load snapshot (`top` header) next to the values.

Recommendations from findings:

- High `Anonymous` with steady growth over time: investigate leaks or long-lived
  caches.
- High `Shared_*` with stable `RSS`: usually mapped files/libraries, typically
  less concerning for jitter than CPU scheduling/IRQ latency.
- Rising `Swap`: reduce memory pressure (stop heavy background jobs, increase
  latency margin, avoid concurrent builds on client).

## Post-hw A/B next steps

If your `plughw` vs `hw` comparison is already done and `hw` is clearly better,
focus on system-level jitter reduction:

1. Keep `--soundcard hw:CARD=PCH,DEV=0` as the baseline path.
2. Keep `--latency` conservative (for example 180 ms) and only lower after long
   stable runs; if hard sync remains frequent, test 200/220 ms.
3. Keep CPU governor at `performance`.
4. Prioritize client scheduling (for example with `chrt` or systemd scheduling
   policy settings).
5. Separate CPU affinity for `snapclient-rs` and dominant audio IRQ threads when
   possible to reduce scheduling contention.
6. Keep network path stable (wired Ethernet preferred; avoid Wi-Fi power-save
   behavior for the audio client path).

### Manual run with `RUST_LOG` (after stopping system service)

```bash
RUST_LOG='info,snapcast_client::stream=debug,snapclient_rs::player=debug' \
snapclient-rs \
  --player alsa \
  --mixer hardware:Master \
  --soundcard hw:CARD=PCH,DEV=0 \
  --latency 200 \
  tcp://192.168.8.100:1704
```

### Next steps (keep `hw` path, no `plughw` switch)

1. Run with RT scheduling and keep the same ALSA device:

```bash
RUST_LOG='info,snapcast_client::stream=debug,snapclient_rs::player=debug' \
sudo --preserve-env=RUST_LOG chrt -f 60 \
target/release/snapclient-rs \
  --player alsa \
  --mixer hardware:Master \
  --soundcard hw:CARD=PCH,DEV=0 \
  --latency 200 \
  tcp://192.168.8.100:1704
```

Use a higher FIFO priority (example: 75) with the same command:

```bash
RUST_LOG='info,snapcast_client::stream=debug,snapclient_rs::player=debug' \
sudo --preserve-env=RUST_LOG chrt -f 75 \
target/release/snapclient-rs \
  --player alsa \
  --mixer hardware:Master \
  --soundcard hw:CARD=PCH,DEV=0 \
  --latency 200 \
  tcp://192.168.8.100:1704
```

Check active scheduling policy/priority of the running process:

```bash
pidof snapclient-rs | xargs -r chrt -p
```

2. Observe ALSA runtime status during playback:

```bash
watch -n 0.5 'grep -H . /proc/asound/card*/pcm*/sub*/status'
```

3. Capture kernel/service warnings in the same time window:

```bash
sudo -A dmesg --color=never | grep -Ei 'alsa|snd|xrun|underrun|irq|hda'
journalctl --no-pager -u snapclient-rs.service -n 200
```




