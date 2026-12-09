# OpenID Connect setup for tailr

tailr can require browser sign-in via a standard OpenID Connect provider
(authorization code + PKCE). This is separate from the optional Bearer `token`.

## 1. Register an OIDC client at your IdP

1. Create a confidential or public client with id matching `oidc.client_id`
   (example: `tailr-syslog`).
2. Register redirect URI exactly:
   ```
   http://127.0.0.1:7700/auth/callback
   ```
   (or your real public callback URL).
3. Register post-logout / sign-out return URI if used:
   ```
   http://127.0.0.1:7700/
   ```
4. Note the issuer base (no trailing slash), e.g. `https://auth.example.com/sso/oidc`.
5. Discovery must return JSON at:
   `{issuer}/.well-known/openid-configuration`
6. Optional client secret → `oidc.client_secret` or env `TAILR_OIDC_CLIENT_SECRET`.
   PKCE S256 is always sent.

## 2. Configure tailr

See `[oidc]` in `config.local.toml` (or your config file):

```toml
# Optional: multi-host syslog collector UI (Host/IP jump + remember last host).
# Leave false for a single host / flat log tree. See README "Collector mode".
collector_mode = false

[oidc]
enabled = true
issuer = "https://auth.example.com/sso/oidc"
client_id = "tailr-syslog"
client_secret = ""
redirect_uri = "http://127.0.0.1:7700/auth/callback"
scopes = "openid profile email groups offline_access"
session_secret = "replace-with-long-random-string"
cookie_secure = false
post_logout_redirect_uri = "http://127.0.0.1:7700/"
```

On a central collector with many IP directories under one root (e.g. `/srv/syslog`),
set `collector_mode = true` in the same config file (Debian deploy:
`/etc/tailr/config.toml`) and restart the service. That only enables Host/IP
jump and last-host restore; filtering, history/`.gz`, and sort stay available
either way.

## 3. Expected endpoints

| Step | URL |
|------|-----|
| Authorize | `{issuer}/authorize.php` |
| Token | `{issuer}/token.php` |
| Userinfo | `{issuer}/userinfo.php` |
| JWKS | `{issuer}/jwks.php` |
| Logout | `{issuer}/end_session.php` |

On callback, tailr validates the ID token signature against JWKS (`iss` /
`aud` / `exp` / RS256) before creating a session. The session cookie holds
identity claims only — not the raw `id_token`.

Logout clears the app cookie, then auto-POSTs to `{issuer}/end_session.php`
with `client_id` and `post_logout_redirect_uri` (IdPs that require POST or
`id_token_hint` for RP-initiated logout). Register the post-logout URI on
the OpenID client exactly (example: `https://YOUR.HOSTNAME/`).

Adjust path suffixes in code if your IdP uses different endpoint paths
(discovery-driven endpoint resolution can be added later).
