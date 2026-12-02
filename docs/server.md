# Running a Firekeeper server

> **Draft (M2).** The server works and is tested, but the CLI and app cannot use it yet. This page will change.

The server stores save versions and blobs for all your devices. It is one binary with an SQLite database, shipped as a Docker image. Back up its data folder (`/data` in the container) and you have every save.

## Start it with Docker Compose

From the repository root:

```sh
docker compose -f server/docker-compose.yml up -d --build
docker compose -f server/docker-compose.yml logs
```

Edit `FIREKEEPER_PUBLIC_URL` in `server/docker-compose.yml` first: it is the address you will use to reach the server, and it is used to print the setup link.

Or with plain Docker:

```sh
docker build -f server/Dockerfile -t firekeeper-server .
docker run -d --name firekeeper -p 8710:8710 -v firekeeper-data:/data \
  -e FIREKEEPER_PUBLIC_URL=https://saves.example.com firekeeper-server
```

The container runs as an unprivileged user, listens on port 8710, and has a health check (`firekeeper-server --healthcheck`).

## First start: set the owner password

On first start the server logs a one-time link:

```text
WARN no owner yet: open https://saves.example.com/setup?token=… to set the owner password (works once)
```

Open it and choose the owner password (at least 12 characters). Until you do, a new link is printed on every restart.

## Pair a device

The owner starts pairing and gets a 6-digit code (valid for 10 minutes); the device uses it once. The app will have screens for both; for now the owner side is `curl` and the device side is the CLI:

```sh
SERVER=https://saves.example.com

# 1. Owner: log in (the session lasts one hour) and start pairing.
SESSION=$(curl -fsS -X POST "$SERVER/api/v1/owner/login" \
  -H 'content-type: application/json' -d '{"password":"your owner password"}' | jq -r .session)
curl -fsS -X POST "$SERVER/api/v1/pair/start" -H "authorization: Bearer $SESSION"

# 2. On the device: pair with the code. The token goes into the OS keychain
#    and config.toml is set to use the server (see docs/cli.md).
firekeeper pair "$SERVER" 123456 --name "Steam Deck"
#    A device without a keychain (Steam Deck in Game Mode) keeps it in a file:
#    firekeeper pair "$SERVER" 123456 --name "Steam Deck" --token-file ~/.config/firekeeper/token.json

# Owner: list and revoke devices.
curl -fsS "$SERVER/api/v1/devices" -H "authorization: Bearer $SESSION"
curl -fsS -X DELETE "$SERVER/api/v1/devices/<device id>" -H "authorization: Bearer $SESSION"
```

Five wrong codes cancel the pairing; start it again. Ten wrong owner passwords lock login for five minutes.

The full API is described in [`schemas/openapi.yaml`](../schemas/openapi.yaml).

## HTTPS

The server speaks plain HTTP and expects HTTPS from a reverse proxy or tunnel in front of it. Setup, owner login and pairing send secrets, so the server refuses them unless the proxy reports HTTPS with the `X-Forwarded-Proto: https` header. For testing on a trusted LAN only, start it with `--insecure-local` (or `FIREKEEPER_INSECURE_LOCAL=true`). `firekeeper pair` has the matching rule: plain `http://` only to the same computer, or with `--insecure`.

Check your proxy with:

```sh
curl -sS -X POST https://saves.example.com/api/v1/pair/complete \
  -H 'content-type: application/json' -d '{"code":"x","name":"x","os":"linux"}'
```

`unauthorized` means HTTPS is recognised; `https_required` means the proxy does not send `X-Forwarded-Proto: https`.

### Caddy

Caddy gets a certificate automatically and sends `X-Forwarded-Proto`:

```caddyfile
saves.example.com {
    reverse_proxy localhost:8710
}
```

### nginx

```nginx
server {
    listen 443 ssl;
    server_name saves.example.com;
    # ssl_certificate …; ssl_certificate_key …;

    client_max_body_size 0;          # blob uploads are streamed and can be large
    location / {
        proxy_pass http://127.0.0.1:8710;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-Proto $scheme;
        proxy_request_buffering off;
    }
}
```

### Cloudflare Tunnel

Reach the server from anywhere without opening a port:

```yaml
# ~/.cloudflared/config.yml
tunnel: <tunnel id>
credentials-file: /home/you/.cloudflared/<tunnel id>.json
ingress:
  - hostname: saves.example.com
    service: http://localhost:8710
  - service: http_status:404
```

Cloudflare terminates HTTPS and forwards `X-Forwarded-Proto: https`. Check with the `curl` above. Cloudflare limits request bodies on some plans (100 MB on Free), which caps the size of a single save file.

### Tailscale

To reach the server only from your own devices:

```sh
tailscale serve --bg --https=443 http://localhost:8710
```

This has not been checked yet: if the `curl` check above answers `https_required`, Tailscale Serve is not sending `X-Forwarded-Proto` and the server needs a small change (tracked for step 2.6).

## Configuration

Settings come from command-line flags, then environment variables, then an optional TOML file (`--config FILE` or `FIREKEEPER_CONFIG`), then defaults.

| Setting | Flag / env var | File key | Default |
| --- | --- | --- | --- |
| Listen address | `--bind` / `FIREKEEPER_BIND` | `bind` | `0.0.0.0:8710` |
| Data folder | `--data-dir` / `FIREKEEPER_DATA_DIR` | `data_dir` | `./data` (`/data` in the image) |
| Public URL (for the setup link) | `--public-url` / `FIREKEEPER_PUBLIC_URL` | `public_url` | `http://<bind>` |
| Allow plain HTTP for secrets | `--insecure-local` / `FIREKEEPER_INSECURE_LOCAL` | `insecure_local` | off |
| Log format (`text` or `json`) | `--log-format` / `FIREKEEPER_LOG_FORMAT` | `log_format` | `text` |
| Maintenance interval (hours) | | `maintenance_interval_hours` | 24 |
| Keep unused blobs at least (minutes) | | `blob_grace_minutes` | 60 |
| Versions always kept per game | | `[retention] keep_last` | 20 |
| Days with one version kept per day | | `[retention] keep_daily_days` | 30 |

Log verbosity follows `RUST_LOG` (for example `RUST_LOG=debug`).

## Maintenance

A background job runs a minute after start and then every `maintenance_interval_hours`. For each game it keeps the latest version, every pinned version, the newest `keep_last`, and the newest version of each day for `keep_daily_days`, deletes the rest, then removes blobs no version uses (if older than `blob_grace_minutes`, so uploads in progress are safe).

## Backups

Everything is in the data folder: `firekeeper.db` (with `-wal` and `-shm` files while running) and `blobs/`. Stop the server, or use SQLite's `.backup` command, before copying the database.
