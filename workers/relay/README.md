# MuteScroll home relay

A small helper for the operator's own always-on Linux laptop. When the production server cannot read
a public video link because the host showed its automated-access check (`blocked_bot_check`), the API
hands that one job to this relay. The relay fetches the audio once from the home connection with the
media worker's own yt-dlp source and posts the file back; the server then transcribes it as usual.

- The server stays the first path. The relay only sees links that already failed with `blocked_bot_check`.
- Same rules as the server worker: public links only, the worker's SSRF and redirect checks, no cookies,
  no sign-in, no browser impersonation, no proxy, no VPN, no third-party service.
- Audio only, low bitrate (`bestaudio[abr<=64]/bestaudio/best`). Temp files are deleted after every job.
- A link longer than the job's length limit is not refused. Its first `max_seconds` plus 60 seconds are
  re-encoded to MP3 and uploaded, and `X-Relay-Duration` keeps the full length, so the server can give a
  partial transcript. Relay and API can be updated in any order: an older API answers `too_long` to such a
  file, and an older relay still reports `too_long` itself.
- A fetch is given up after 6 minutes, and over the media worker's size cap, with `retrieval_failed`, because the
  server waits 10 minutes for the result. Of a long segmented stream only the beginning is fetched. Both need the
  media package from the same checkout: with an older one the relay works, but without these limits.
- One job at a time. The server hands out at most `RELAY_MAX_PER_HOUR` jobs per hour (default 30).
- Logs carry job ids, codes and status numbers. Never the link, the token or upstream error text.

**Turning it off restores today's behaviour.** Stop the service (or unset `RELAY_TOKEN` on the API) and a
blocked link gets the `blocked_bot_check` answer with its one-time upload link, exactly as before. The same
happens when the relay is offline, busy, over its hourly cap, or cannot fetch the link.

## Install (Debian or Ubuntu)

```sh
sudo apt install -y python3-venv ffmpeg curl unzip
# yt-dlp needs a JavaScript runtime for some hosts' challenges. Install deno system-wide.
curl -fsSL https://deno.land/install.sh | sudo DENO_INSTALL=/usr/local sh -s -- -y

sudo mkdir -p /opt/mutescroll-relay
sudo python3 -m venv /opt/mutescroll-relay/venv
# From a checkout of the repository:
sudo /opt/mutescroll-relay/venv/bin/pip install ./workers/media
sudo cp workers/relay/mutescroll_relay.py /opt/mutescroll-relay/

sudo cp workers/relay/mutescroll-relay.service workers/relay/mutescroll-relay-update.service \
  workers/relay/mutescroll-relay-update.timer /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now mutescroll-relay.service mutescroll-relay-update.timer
```

The service runs as the user `labros`. Change `User=` in the unit if the laptop user differs.

## Environment file

`/etc/mutescroll-relay.env`, owned by root, mode `600`:

```sh
MUTESCROLL_API=https://api.mutescroll.xyz
RELAY_TOKEN=<the same value as RELAY_TOKEN on the API service>
```

`RELAY_TOKEN` is 32 to 200 characters. Generate one with `openssl rand -hex 32`. Never commit it.

## Check it

```sh
systemctl status mutescroll-relay
journalctl -u mutescroll-relay -f
systemctl list-timers mutescroll-relay-update.timer
```

`relay.disabled status=404` means the API has no `RELAY_TOKEN`; `status=401` means the tokens differ. The
relay then waits ten minutes before polling again.

## Updates

`mutescroll-relay-update.timer` runs `pip install -U "yt-dlp[default]"` in the venv once a week and restarts
the relay. After a change to `workers/media` or `mutescroll_relay.py`, repeat the `pip install` and `cp`
steps above and run `sudo systemctl restart mutescroll-relay`.

## API contract

All calls carry `Authorization: Bearer <RELAY_TOKEN>`. See `docs/rest-api.md` (Internal: home relay).

## Tests

```sh
pip install -e "workers/media[dev]"
python -m pytest workers/relay
```
