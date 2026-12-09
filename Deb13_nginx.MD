# Debian 13 — nginx + SSL + tailr (OIDC)

Deploy **tailr-OIDC** behind **nginx** with a **wildcard TLS cert**.  
tailr must bind **`127.0.0.1:7700` only** (never `0.0.0.0`) so the UI/API are not reachable except through nginx TLS. nginx terminates **HTTPS on 443** and reverse-proxies to that loopback port.

Replace placeholders:

| Placeholder | Example |
|-------------|---------|
| `YOUR.HOSTNAME` | `system-syslog-01.example.com` |
| `LOG_DIR` | `/srv/syslog` |
| `OIDC_ISSUER` | `https://intranet.example.com/sso/oidc` |
| `OIDC_CLIENT_ID` | `system-syslog-tailr` |

---

## 1. Build and install tailr

```bash
sudo apt update
sudo apt install -y build-essential pkg-config git curl ca-certificates

curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
. "$HOME/.cargo/env"

# Node 20+ for embedded UI
curl -fsSL https://deb.nodesource.com/setup_20.x | sudo -E bash -
sudo apt install -y nodejs

git clone https://github.com/johnshiells/tailr-OIDC.git
cd tailr-OIDC
cd frontend && npm ci && npm run build && cd ..
cargo build --release

sudo install -m 755 target/release/tailr /usr/local/bin/tailr
tailr --version
```

---

## 2. System user and log access

```bash
sudo useradd -r -s /usr/sbin/nologin tailr 2>/dev/null || true
sudo usermod -aG adm tailr
# If logs are not world/group readable under LOG_DIR, grant access, e.g.:
# sudo setfacl -R -m u:tailr:rX LOG_DIR
# sudo setfacl -R -d -m u:tailr:rX LOG_DIR
```

---

## 3. tailr config

```bash
sudo mkdir -p /etc/tailr
sudo nano /etc/tailr/config.toml
```

```toml
log = [
  "LOG_DIR",
]

bind = "127.0.0.1:7700"
token = ""
log_timezone = "local"
# Multi-host /srv/syslog/<IP>/… tree:
# true  = Host/IP jump sidebar + remember last expanded host
# false = hide those (single-host / flat logs). Path filter, .gz, history stay on.
collector_mode = true

[mcp]
enabled = false

[oidc]
enabled = true
issuer = "OIDC_ISSUER"
client_id = "OIDC_CLIENT_ID"
client_secret = ""
redirect_uri = "https://YOUR.HOSTNAME/auth/callback"
scopes = "openid profile email groups offline_access"
session_secret = "REPLACE_WITH_LONG_RANDOM_HEX"
cookie_secure = true
post_logout_redirect_uri = "https://YOUR.HOSTNAME/"
```

Optional secret via env file:

```bash
sudo tee /etc/tailr/env >/dev/null <<'EOF'
# TAILR_OIDC_CLIENT_SECRET=...
EOF
sudo chmod 600 /etc/tailr/env
```

**Hostnames in `redirect_uri` must match DNS exactly** (no typos).

---

## 4. systemd unit

```bash
sudo tee /etc/systemd/system/tailr.service >/dev/null <<'EOF'
[Unit]
Description=tailr log viewer
After=network.target

[Service]
Type=simple
User=tailr
Group=adm
EnvironmentFile=-/etc/tailr/env
ExecStart=/usr/local/bin/tailr --config /etc/tailr/config.toml
Restart=on-failure
RestartSec=3
NoNewPrivileges=true
ProtectSystem=strict
ProtectHome=true
ReadOnlyPaths=/srv/syslog
PrivateTmp=true
LimitNOFILE=65535

[Install]
WantedBy=multi-user.target
EOF

# Adjust ReadOnlyPaths= to your LOG_DIR if different
# LimitNOFILE=65535 — large /srv/syslog trees open many dirs/files while listing

sudo systemctl daemon-reload
sudo systemctl enable --now tailr
sudo systemctl status tailr --no-pager
curl -sS http://127.0.0.1:7700/api/auth/status
```

Expect JSON with `"oidc":true`.

---

## 5. Install nginx (no certbot)

```bash
sudo apt install -y nginx
sudo systemctl enable --now nginx

# Remove certbot if it was installed earlier
sudo systemctl disable --now certbot.timer 2>/dev/null || true
sudo apt purge -y certbot python3-certbot-nginx 2>/dev/null || true
sudo apt autoremove -y
```

---

## 6. Install wildcard certificate

```bash
sudo mkdir -p /etc/nginx/ssl
# Copy your files onto the server, then:
sudo cp fullchain.pem /etc/nginx/ssl/wildcard.crt
sudo cp privkey.pem   /etc/nginx/ssl/wildcard.key
sudo chown root:root /etc/nginx/ssl/wildcard.crt /etc/nginx/ssl/wildcard.key
sudo chmod 644 /etc/nginx/ssl/wildcard.crt
sudo chmod 600 /etc/nginx/ssl/wildcard.key
```

`wildcard.crt` should be **leaf + intermediates** (full chain).

---

## 7. nginx reverse proxy (HTTPS → 7700)

```bash
sudo tee /etc/nginx/sites-available/tailr >/dev/null <<'EOF'
server {
    listen 80;
    listen [::]:80;
    server_name YOUR.HOSTNAME;
    return 301 https://$host$request_uri;
}

server {
    listen 443 ssl;
    listen [::]:443 ssl;
    server_name YOUR.HOSTNAME;

    ssl_certificate     /etc/nginx/ssl/wildcard.crt;
    ssl_certificate_key /etc/nginx/ssl/wildcard.key;
    ssl_protocols       TLSv1.2 TLSv1.3;
    ssl_session_timeout 1d;

    location / {
        proxy_pass http://127.0.0.1:7700;
        proxy_http_version 1.1;
        proxy_set_header Host $host;
        proxy_set_header X-Real-IP $remote_addr;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection "upgrade";
        proxy_read_timeout 3600s;
        proxy_send_timeout 3600s;
    }
}
EOF

sudo ln -sf /etc/nginx/sites-available/tailr /etc/nginx/sites-enabled/tailr
sudo rm -f /etc/nginx/sites-enabled/default
sudo nginx -t && sudo systemctl reload nginx
```

WebSocket headers + long timeouts are required for live tail.

---

## 8. Host firewall (iptables)

Allow HTTP/HTTPS from clients; **do not** expose 7700 publicly.

```bash
sudo iptables -I INPUT -p tcp --dport 80 -j ACCEPT
sudo iptables -I INPUT -p tcp --dport 443 -j ACCEPT
sudo iptables -D INPUT -p tcp --dport 7700 -j ACCEPT 2>/dev/null || true

sudo apt install -y iptables-persistent
sudo netfilter-persist save
```

Confirm nginx listens on all interfaces:

```bash
ss -lntp | grep -E ':443|:7700'
# 443 → 0.0.0.0:443 or *:443
# 7700 → must be 127.0.0.1:7700 only (do not bind 0.0.0.0:7700)
```

---

## 9. OIDC IdP registration

On your OpenID provider, for client `OIDC_CLIENT_ID`:

- Redirect URI (exact): `https://YOUR.HOSTNAME/auth/callback`
- Post-logout / sign-out return: `https://YOUR.HOSTNAME/`
- PKCE S256 supported (tailr always sends it)
- Optional client secret → `/etc/tailr/env` as `TAILR_OIDC_CLIENT_SECRET`

Restart after config changes:

```bash
sudo systemctl restart tailr
```

---

## 10. Verification

**On the server:**

```bash
curl -sS http://127.0.0.1:7700/api/auth/status
curl -sS -k https://127.0.0.1/api/auth/status -H "Host: YOUR.HOSTNAME"
curl -sS -k -D - -o /dev/null -H "Host: YOUR.HOSTNAME" -H "Accept: text/html" https://127.0.0.1/
# expect 307 Location: /auth/login

curl -sS https://YOUR.HOSTNAME/api/auth/status
```

**From a workstation (cmd.exe):**

```bat
nslookup YOUR.HOSTNAME
telnet YOUR.HOSTNAME 443
curl -v --connect-timeout 5 https://YOUR.HOSTNAME/api/auth/status
```

**From PowerShell:**

```powershell
Test-NetConnection YOUR.HOSTNAME -Port 443
```

| Symptom | Likely cause |
|---------|----------------|
| Works on server, `telnet`/`Test-NetConnection` fails on PC | Firewall between PC and host (or 443 not ACCEPTed) |
| `NS_ERROR_CONNECTION_REFUSED` in browser | Same — TCP 443 refused on path to host |
| 504 Gateway Timeout | nginx up, tailr down or wrong `proxy_pass` |
| 401 JSON on `/` with curl | Normal without `Accept: text/html`; browser should redirect |
| Login then Auth rejects redirect | `redirect_uri` typo or not registered on IdP |

---

## 11. Ops cheatsheet

```bash
sudo systemctl status tailr nginx --no-pager
journalctl -u tailr -n 100 --no-pager
sudo tail -n 50 /var/log/nginx/error.log
sudo nginx -t && sudo systemctl reload nginx
sudo systemctl restart tailr
```

Renew wildcard cert: replace files under `/etc/nginx/ssl/` → `sudo systemctl reload nginx`.

---

## Reference layout

```
Browser (HTTPS :443)
    → nginx (TLS, WebSocket proxy)
        → tailr 127.0.0.1:7700
            → OIDC authorize at OIDC_ISSUER
            → reads LOG_DIR
```

Source: https://github.com/johnshiells/tailr-OIDC  
Setup notes: `AUTH-OIDC-SETUP.md` in that repo.
