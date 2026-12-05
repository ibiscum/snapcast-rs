# Use MPD service as source for snapserver-rs

This guide provides copy-paste-ready systemd wiring for:

- `mpd.service` as audio source producer
- `snapserver-rs.service` as Snapcast server
- a shared FIFO at `/run/snapcast/mpd.pcm`

It targets `48 kHz`, `32-bit`, `2-channel` PCM.

## 1) Install package

```bash
sudo apt update
sudo apt install -y mpd
```

## 2) Configure MPD to write PCM to FIFO

Edit your MPD config (usually `/etc/mpd.conf`) and add:

```conf
audio_output {
    type            "fifo"
    name            "snapcast-fifo"
    path            "/run/snapcast/mpd.pcm"
    format          "48000:32:2"
    mixer_type      "disabled"
}
```

Notes:

- `mixer_type "disabled"` is recommended when volume is controlled by Snapcast client mixers.
- Keep `format` aligned with your Snapserver source URI `sampleformat`.

## 3) Create snapserver-rs drop-in for MPD FIFO

Create `/etc/systemd/system/snapserver-rs.service.d/10-mpd-pipe.conf`:

```ini
[Unit]
Wants=mpd.service
After=network-online.target mpd.service

[Service]
RuntimeDirectory=snapcast
ExecStartPre=/usr/bin/rm -f /run/snapcast/mpd.pcm
ExecStartPre=/usr/bin/mkfifo -m 0660 /run/snapcast/mpd.pcm

ExecStart=
ExecStart=/usr/local/bin/snapserver-rs --source "pipe:///run/snapcast/mpd.pcm?name=MPD&sampleformat=48000:32:2"
```

Notes:

- The blank `ExecStart=` line is required in a drop-in to reset the original command.
- If your binary path differs, update `/usr/local/bin/snapserver-rs`.

## 3b) Variant: keep existing ExecStart

If your base server unit already has the desired MPD source URI, use FIFO-only drop-in:

`/etc/systemd/system/snapserver-rs.service.d/11-mpd-fifo-only.conf`

```ini
[Unit]
Wants=mpd.service
After=network-online.target mpd.service

[Service]
RuntimeDirectory=snapcast
ExecStartPre=/usr/bin/rm -f /run/snapcast/mpd.pcm
ExecStartPre=/usr/bin/mkfifo -m 0660 /run/snapcast/mpd.pcm
```

## 4) Optional: MPD startup ordering drop-in

Create `/etc/systemd/system/mpd.service.d/10-snapcast-order.conf`:

```ini
[Unit]
After=network-online.target
Wants=network-online.target
```

## 5) Reload and restart

```bash
sudo systemctl daemon-reload
sudo systemctl restart mpd.service
sudo systemctl restart snapserver-rs.service
```

Enable at boot:

```bash
sudo systemctl enable mpd.service snapserver-rs.service
```

## 6) Verify

```bash
systemctl status mpd.service
systemctl status snapserver-rs.service
journalctl -u mpd.service -n 100 --no-pager
journalctl -u snapserver-rs.service -n 100 --no-pager
```

## 7) Client recommendation (hardware mixer)

For `snapclient-rs`, use hardware mixer if your output backend exposes it:

```bash
snapclient-rs --mixer hardware --soundcard default --latency 50 tcp://<snapserver-host>:1704
```

Optional explicit ALSA mixer control:

```bash
snapclient-rs --mixer hardware:PCM --soundcard default tcp://<snapserver-host>:1704
```
