# systemd recommendations for snapserver-rs + snapclient-rs

This guide provides systemd recommendations for both:

- `snapserver-rs` (system service)
- `snapclient-rs` (user service, and an optional system-service variant)

It includes:

- service units
- configuration files
- dependency wiring
- startup sequence

See also:

- [CLI reference](./cli-reference.md)
- [shairport source integration](./shairport-source-systemd.md)
- [MPD source integration](./mpd-source-systemd.md)

---

## 1) Recommended startup sequence

For stable startup and recovery, use this order:

1. `network-online.target`
2. audio source producer(s), if any (for example `shairport-sync.service`, custom ffmpeg producer, librespot)
3. `snapserver-rs.service`
4. `snapclient-rs` instances

Notes:

- `snapserver-rs` can start without a live producer, but pipe/tcp source streams may remain idle until producers attach.
- `snapclient-rs` should use `Restart=always` so it reconnects if server/network is not ready yet.
- A **user** `snapclient-rs` service cannot directly enforce strict ordering on a **system** `snapserver-rs.service`; rely on reconnect + restart policy (or run both as system services if strict dependency ordering is required).

---

## 2) Server configuration file (`/etc/snapserver.conf`)

Use explicit sections supported by `snapserver-rs`:

```ini
[stream]
source = pipe:///run/snapcast/music.pcm?name=Music&sampleformat=48000:32:2
codec = flac
sampleformat = 48000:32:2
buffer = 1000
# encryption_psk = change-me   ; only when encryption feature/build is used

[tcp-streaming]
bind_to_address = 0.0.0.0
port = 1704

[tcp-control]
bind_to_address = 0.0.0.0
port = 1705

[http]
bind_to_address = 0.0.0.0
port = 1780
# doc_root = /usr/share/snapweb

[auth]
enabled = false
# secret = replace-with-strong-secret-if-auth-enabled
```

Rules:

- Add multiple sources by repeating `source = ...` lines in `[stream]`.
- If `[auth].enabled = true`, set a non-empty `secret`.
- Prefer `/run/snapcast/...` over `/tmp/...` for FIFOs in services.

### Pipe sources: shairport-sync + MPD (`48 kHz`, `32-bit`, `2 channels`)

Use separate FIFOs and declare both sources explicitly:

```ini
[stream]
source = pipe:///run/snapcast/shairport-sync.pcm?name=AirPlay&sampleformat=48000:32:2
source = pipe:///run/snapcast/mpd.pcm?name=MPD&sampleformat=48000:32:2
codec = flac
sampleformat = 48000:32:2
buffer = 1000
```

Recommended FIFO preparation in the server unit:

```ini
RuntimeDirectory=snapcast
ExecStartPre=/usr/bin/rm -f /run/snapcast/shairport-sync.pcm /run/snapcast/mpd.pcm
ExecStartPre=/usr/bin/mkfifo -m 0660 /run/snapcast/shairport-sync.pcm
ExecStartPre=/usr/bin/mkfifo -m 0660 /run/snapcast/mpd.pcm
```

If both producers run as services, add dependencies:

```ini
[Unit]
Wants=shairport-sync.service mpd.service
After=shairport-sync.service mpd.service
```

---

## 3) Server service unit (`/etc/systemd/system/snapserver-rs.service`)

```ini
[Unit]
Description=snapserver-rs
Wants=network-online.target
After=network-online.target
# Optional producer dependencies:
# Wants=shairport-sync.service
# After=shairport-sync.service
# Wants=mpd.service
# After=mpd.service

[Service]
Type=simple
User=snapcast
Group=audio
EnvironmentFile=-/etc/default/snapserver-rs
RuntimeDirectory=snapcast

# If using a FIFO source in /run, recreate on each start:
ExecStartPre=/usr/bin/rm -f /run/snapcast/music.pcm
ExecStartPre=/usr/bin/mkfifo -m 0660 /run/snapcast/music.pcm

ExecStart=/usr/local/bin/snapserver-rs --config /etc/snapserver.conf $SNAPSERVER_EXTRA_ARGS
Restart=always
RestartSec=2

NoNewPrivileges=yes
PrivateTmp=yes
ProtectSystem=strict
ProtectHome=true
ReadWritePaths=/run/snapcast

[Install]
WantedBy=multi-user.target
```

Recommended optional environment file `/etc/default/snapserver-rs`:

```bash
# Example only; keep secrets out of world-readable files.
SNAPSERVER_EXTRA_ARGS=""
# Example when auth is enabled from CLI instead of config:
# SNAPSERVER_EXTRA_ARGS="--auth --auth-secret=...long-random-secret..."
```

Security recommendations:

- Prefer config/secret files readable only by the service user (`chmod 600`).
- Avoid placing auth/encryption secrets directly in unit files.

---

## 4) Client configuration approach

`snapclient-rs` is CLI-driven (no dedicated INI config file).  
Recommended pattern: put runtime flags in an environment file and keep the unit stable.

Example `/etc/default/snapclient-rs`:

```bash
SNAPCLIENT_SERVER_URL="tcp://127.0.0.1:1704"
SNAPCLIENT_ARGS="--soundcard hw:sndrpihifiberry,0 --mixer hardware:Digital"
# Optional with encryption feature/build:
# SNAPCLIENT_ARGS="$SNAPCLIENT_ARGS --encryption-psk=...secret..."
# Optional explicit ALSA mixer control:
# SNAPCLIENT_ARGS="$SNAPCLIENT_ARGS --mixer hardware:PCM"
# Optional WebSocket transport (requires a snapclient-rs build with the `websocket` feature):
# SNAPCLIENT_SERVER_URL="ws://127.0.0.1:1780"
```

---

## 5) Client user service (`~/.config/systemd/user/snapclient-rs.service`)

```ini
[Unit]
Description=snapclient-rs (user)
Wants=network-online.target pipewire.service pipewire-pulse.service wireplumber.service
After=network-online.target pipewire.service pipewire-pulse.service wireplumber.service

[Service]
Type=simple
EnvironmentFile=-%h/.config/snapclient-rs/env
Environment="RUST_LOG=info"
ExecStart=/usr/local/bin/snapclient-rs $SNAPCLIENT_SERVER_URL $SNAPCLIENT_ARGS
StandardError=journal
Restart=always
RestartSec=2

LimitRTPRIO=95
LimitMEMLOCK=infinity
Nice=-5

NoNewPrivileges=yes
PrivateTmp=yes
ProtectSystem=strict
ProtectHome=read-only
ReadWritePaths=%h/.local/state

[Install]
WantedBy=default.target
```

User env file example `~/.config/snapclient-rs/env`:

```bash
SNAPCLIENT_SERVER_URL=tcp://192.168.1.50:1704
SNAPCLIENT_ARGS=--soundcard default --latency 60 --mixer hardware
# Optional log level/filter override:
# RUST_LOG=info,snapcast_client::stream=debug
```

Enable boot start for user manager:

```bash
sudo loginctl enable-linger <user>
systemctl --user daemon-reload
systemctl --user enable --now snapclient-rs.service
```

---

## 6) Client system-service variant (strict ordering with server)

If you need strict dependency sequencing with server startup, run client as a system service:

`/etc/systemd/system/snapclient-rs.service`

```ini
[Unit]
Description=snapclient-rs (system)
Wants=network-online.target snapserver-rs.service
After=network-online.target snapserver-rs.service

[Service]
Type=simple
User=snapcast
Group=audio
EnvironmentFile=-/etc/default/snapclient-rs
ExecStart=/usr/local/bin/snapclient-rs $SNAPCLIENT_SERVER_URL $SNAPCLIENT_ARGS
Restart=always
RestartSec=2

NoNewPrivileges=yes
PrivateTmp=yes
ProtectSystem=strict
ProtectHome=true

[Install]
WantedBy=multi-user.target
```

Use this variant only if your audio stack works correctly without a logged-in user session. It is recommended to run with a dedicated user.

```bash
sudo useradd --system --no-create-home --shell /usr/sbin/nologin snapcast
sudo usermod -aG audio snapcast

sudo systemctl daemon-reload
sudo systemctl enable --now snapclient-rs.service
```



---

## 7) Dependency and rollout checklist

1. Install binaries:
   - `/usr/local/bin/snapserver-rs`
   - `/usr/local/bin/snapclient-rs`
2. Create config/env files:
   - `/etc/snapserver.conf`
   - optional `/etc/default/snapserver-rs`
   - `/etc/default/snapclient-rs` or user env file
3. Install server unit and any producer units/drop-ins.
4. Enable/start producer(s), then server, then client(s).
5. Verify health:

```bash
sudo systemctl status snapserver-rs.service
journalctl -u snapserver-rs.service -n 100 --no-pager

systemctl --user status snapclient-rs.service
journalctl --user -u snapclient-rs.service -n 100 --no-pager
```

---

## 8) Common failure patterns

### Pipe not available (`pipe:///...`)

If logs show:

```text
Pipe not available, retrying path="/tmp/snapfifo" error=No such file or directory (os error 2)
```

the configured FIFO does not exist yet.

Quick manual fix:

```bash
rm -f /tmp/snapfifo
mkfifo /tmp/snapfifo
snapserver-rs --source "pipe:///tmp/snapfifo?name=Music"
```

Then feed audio in a second shell:

```bash
ffmpeg -re -i music.mp3 -f s16le -ar 48000 -ac 2 pipe:1 > /tmp/snapfifo
```

Service-safe fix (recommended):
- use `RuntimeDirectory=snapcast`
- recreate FIFO in `ExecStartPre` on every start

```ini
RuntimeDirectory=snapcast
ExecStartPre=/usr/bin/rm -f /run/snapcast/snapfifo
ExecStartPre=/usr/bin/mkfifo -m 0660 /run/snapcast/snapfifo
ExecStart=/usr/local/bin/snapserver-rs --source pipe:///run/snapcast/snapfifo?name=Music
```

### mDNS discovers `fe80::...` but client cannot connect

If logs show a discovered `fe80::...` host followed by connection failures,
you are likely hitting IPv6 link-local scope issues.

Use one of these:

```bash
# 1) Explicit IPv6 link-local with interface scope (replace wlan0)
snapclient-rs "tcp://[fe80::9afe:54ff:fe1c:f51f%wlan0]:1704"

# 2) Stable IPv4
snapclient-rs tcp://192.168.1.50:1704

# 3) Hostname
snapclient-rs tcp://snapserver.local:1704
```

For long-running services, prefer an explicit server target in `ExecStart`
instead of relying on auto-discovery.

### Client starts before server

Keep `Restart=always`; for strict dependency ordering use the system-service
variant with `After=snapserver-rs.service`.

### No audio device

Verify PipeWire user services (user mode) or ALSA device permissions (system
mode).

### Realtime priority errors

Relax/remove `LimitRTPRIO`/`Nice`, or configure host policy/rtkit accordingly.
