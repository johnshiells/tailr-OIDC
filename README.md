<p align="center">
  <img src="frontend/public/logo-192x192.png" alt="tailr" width="120">
</p>

<h1 align="center">tailr (OIDC fork)</h1>

<p align="center">
  Tail any log — in your browser or straight into your AI agent. Fast, simple, real-time.<br>
  <strong>This fork adds optional OpenID Connect (authorization code + PKCE) for browser sign-in.</strong>
</p>

<p align="center">
  <a href="https://github.com/johnshiells/tailr-OIDC"><img src="https://img.shields.io/badge/github-johnshiells%2Ftailr--OIDC-blue" alt="GitHub"></a>
  <a href="https://github.com/johnshiells/tailr-OIDC/blob/main/LICENSE"><img src="https://img.shields.io/github/license/johnshiells/tailr-OIDC" alt="License"></a>
  <a href="https://github.com/flolibio/tailr"><img src="https://img.shields.io/badge/upstream-flolibio%2Ftailr-lightgrey" alt="Upstream"></a>
</p>

<p align="center">
  <a href="#quickstart">Quick Start</a> •
  <a href="#features">Features</a> •
  <a href="#openid-connect-oidc">OIDC</a> •
  <a href="#collector-mode">Collector mode</a> •
  <a href="#mcp-for-ai-agents">MCP</a> •
  <a href="#installation">Installation</a> •
  <a href="#debian-13--nginx--ssl">Debian / nginx</a> •
  <a href="#api">API</a> •
  <a href="#license">License</a>
</p>

<p align="center">
  <img src="./docs/screenshots/tailr-demo.gif" alt="tailr demo" width="780">
</p>

---

## About this fork

Fork of [flolibio/tailr](https://github.com/flolibio/tailr) with:

- **OpenID Connect** browser login (authorization code + PKCE, signed session cookie)
- Optional **Bearer `token`** still available for MCP / machine clients
- Deploy notes: [AUTH-OIDC-SETUP.md](AUTH-OIDC-SETUP.md), [Deb13_nginx.MD](Deb13_nginx.MD)

Upstream live demo (original project): [tailr.flolib.com](https://tailr.flolib.com/)

## Features

- **Real-time tail** — WebSocket-based live log streaming
- **OpenID Connect (this fork)** — Browser SSO via your IdP; see [OIDC](#openid-connect-oidc)
- **Collector mode (this fork)** — Optional UI for multi-host syslog trees; see [Collector mode](#collector-mode)
- **MCP server for AI agents** — Built-in `/mcp` endpoint; see [docs/mcp.md](docs/mcp.md)
- **Multi-keyword filter** — AND logic, case-insensitive
- **Memory-mapped line index** — Large files open quickly via mmap
- **Multi-file tabs** — Independent filter state per tab
- **Bookmarks** — Persisted per file
- **Share links** — URL encodes file + filters
- **Configurable log levels** — 7 presets including syslog
- **Single binary** — Vue SPA embedded; no separate frontend deploy
- **Log rotation aware** — Survives logrotate / inode changes; `.gz` open via decompress when history is shown
- **Token authentication** — Optional Bearer token (config / env / UI)
- **Path validation** — Requests confined to configured log roots
- **Resource limits** — WS cap + per-IP REST rate limit
- **Optional gzip** — Off by default (better for LAN)
- **i18n** — English (default) and Chinese
- **Cross-platform** — Linux (x86_64/ARM64), macOS (build from source)

## Quickstart

```bash
# Build (this fork does not ship prebuilt release binaries by default)
git clone https://github.com/johnshiells/tailr-OIDC.git
cd tailr-OIDC
cd frontend && npm ci && npm run build && cd ..
cargo build --release
sudo install -m 755 target/release/tailr /usr/local/bin/tailr

# Run against log dirs
tailr --log /var/log/app /var/log/nginx

# Bind locally (put nginx in front for TLS)
tailr --log /var/log -b 127.0.0.1:7700

# Shared Bearer token only (no OIDC)
TAILR_TOKEN=your-secret tailr --log /var/log/app
```

Open `http://localhost:7700` in your browser.

## OpenID Connect (OIDC)

When `[oidc] enabled = true`, unauthenticated browsers are sent to your IdP. Sessions use an HttpOnly signed cookie. Bearer `token` can still unlock MCP/API for machines.

```toml
[oidc]
enabled = true
issuer = "https://auth.example.com/sso/oidc"
client_id = "tailr-syslog"
client_secret = ""   # optional; or TAILR_OIDC_CLIENT_SECRET
redirect_uri = "https://logs.example.com/auth/callback"
scopes = "openid profile email groups offline_access"
session_secret = "long-random-string-at-least-16-chars"
cookie_secure = true
post_logout_redirect_uri = "https://logs.example.com/"
```

| Route | Purpose |
|-------|---------|
| `/auth/login` | Start authorize + PKCE |
| `/auth/callback` | Code exchange + set session cookie |
| `/auth/logout` | Clear cookie; optional IdP end-session |
| `/api/auth/status` | `{ oidc, authenticated, user? }` (public) |

Full IdP checklist: **[AUTH-OIDC-SETUP.md](AUTH-OIDC-SETUP.md)**  
Debian 13 + nginx + wildcard TLS: **[Deb13_nginx.MD](Deb13_nginx.MD)**

## Collector mode

Top-level config flag for a **central multi-host syslog collector** (many host/IP folders under one log root, e.g. `/srv/syslog/<IP>/…`). Default is `false` (single-host / flat log installs).

```toml
# /etc/tailr/config.toml (or ~/.tailr/config.toml)
collector_mode = true
```

| Setting | Effect |
|---------|--------|
| `collector_mode = true` | Sidebar **Host / IP** jump box; remembers last expanded host folder in the browser |
| `collector_mode = false` (default) | Those UI bits hidden |

Always on (not gated): path-aware file filter, history eye for `.N`/`.gz`, mtime under rotations, current-first listing, `.gz` decompress open (no live tail).

Exposed to the UI via `/api/auth/status` (`collector_mode`) and `/api/health` (`collectorMode`). Restart `tailr` after changing the config.

## MCP for AI Agents

Same as upstream. Prefer a Bearer `token` when MCP is enabled.

```json
{
  "mcpServers": {
    "tailr": {
      "type": "http",
      "url": "http://your-server:7700/mcp",
      "headers": { "Authorization": "Bearer YOUR_TOKEN" }
    }
  }
}
```

Details: **[docs/mcp.md](docs/mcp.md)**

## Installation

### Build from source (recommended for this fork)

```bash
git clone https://github.com/johnshiells/tailr-OIDC.git
cd tailr-OIDC
make build
# or: cd frontend && npm ci && npm run build && cd .. && cargo build --release
```

### Upstream binaries

Prebuilt musl binaries (without this fork’s OIDC changes) are published by upstream:

https://github.com/flolibio/tailr/releases

### Debian 13 + nginx + SSL

See **[Deb13_nginx.MD](Deb13_nginx.MD)** for systemd, wildcard certs, reverse proxy, iptables, and OIDC redirect URIs.

## CLI

```
tailr [OPTIONS]           # Start server (default)
tailr <COMMAND>           # Run a subcommand

Commands:
  init                    Initialize config file
  config                  Print config file contents
  stop                    Stop running daemon
  restart                 Restart running daemon
  status                  Show daemon status
  systemd                 Generate systemd service file
  launchd                 Generate launchd plist file (macOS)
  upgrade                 Check for updates / upgrade (upstream-oriented)

Options:
  -l, --log <LOG>...         Log directories or files
  -b, --bind <BIND>          Bind address [default: 0.0.0.0:7700]
  -d, --daemon               Background daemon
      --config <CONFIG>      Config file path
      --pid-file <PID_FILE>  PID file path
      --log-file <LOG_FILE>  Daemon log path
  -h, --help
  -V, --version
```

**Priority:** CLI args > config file > `TAILR_*` env > defaults

### Config file

Default: `~/.tailr/config.toml`

```toml
log = ["/var/log"]
bind = "0.0.0.0:7700"
token = ""
# collector_mode = false   # true = Host/IP jump for multi-host syslog trees

# [oidc]  — see above / AUTH-OIDC-SETUP.md

# [limits]
# max_ws_connections = 50
# rate_limit_rps = 20
# enable_compression = false
# workers = 2

# [mcp]
# enabled = true
```

### Daemon / systemd / launchd

Same as upstream (`tailr -d`, `tailr systemd -l …`, `tailr launchd -l …`). Prefer the unit in [Deb13_nginx.MD](Deb13_nginx.MD) when using OIDC + nginx.

### Self-upgrade

`tailr upgrade` / Web UI upgrade follow **upstream** release channels. On this fork, prefer rebuilding from `johnshiells/tailr-OIDC` so you keep OIDC.

## Environment Variables

| Variable | Default | Description |
|----------|---------|-------------|
| `TAILR_LOG_DIR` | `<exe_dir>/logs` | Comma-separated log directories |
| `TAILR_BIND` | `0.0.0.0:7700` | Listen address |
| `TAILR_CONFIG` | `~/.tailr/config.toml` | Config path |
| `TAILR_TOKEN` | — | Bearer token |
| `TAILR_OIDC_ENABLED` | — | Override `oidc.enabled` |
| `TAILR_OIDC_CLIENT_SECRET` | — | IdP client secret |
| `TAILR_OIDC_SESSION_SECRET` | — | Session HMAC secret |
| `RUST_LOG` | — | Tracing filter |

## API

| Route | Method | Description |
|-------|--------|-------------|
| `/api/auth/status` | GET | OIDC/session status (public) |
| `/auth/login` | GET | Start OIDC |
| `/auth/callback` | GET | OIDC callback |
| `/auth/logout` | GET | Logout |
| `/api/files` | GET | List log files |
| `/api/file/tail` | GET | Last N lines |
| `/api/config/log-levels` | GET/POST | Log level config |
| `/api/upgrade/check` | GET | Upstream release check |
| `/api/upgrade` | POST | Self-replace (token + CSRF) |
| `/api/health` | GET | Health |
| `/api/runtime` | GET | Runtime metrics |
| `/api/docs/openapi.json` | GET | OpenAPI 3.0 |
| `/ws` | WS | Live stream (cookie or `?token=`) |
| `/mcp` | POST | MCP tools |

WebSocket subscribe/append/catchup protocol is unchanged from upstream.

## Development

```bash
cargo run
cd frontend && npm run dev   # proxies /api and /ws to :7700
make test
```

## Architecture

```
src/main.rs
crates/
  core/           # config (incl. [oidc]), daemon, runtime, upgrade
  protocol/
  tail-engine/
  search-engine/
  server/         # axum REST, WS, static, oidc.rs
frontend/         # Vue 3 SPA (OIDC redirect on 401 when enabled)
```

## Security

- **OIDC (fork)** — Browser SSO; PKCE; signed session cookie
- **Token auth** — Optional Bearer for API/MCP/WS
- **Path validation** — Confined to configured roots
- **CSRF** — `X-Requested-With` on sensitive POSTs when token mode is used

## License

[MIT](LICENSE) — same as upstream [flolibio/tailr](https://github.com/flolibio/tailr).
