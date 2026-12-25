# Security Policy

## Supported versions

Strazh is a young project. Security fixes are applied to the latest commit on
`master` and released as a new tag. There is no long-term support branch yet.

## Reporting a vulnerability

**Do not open a public issue for a security vulnerability.** Use GitHub's
private vulnerability reporting on this repository, or contact the maintainer
directly. Include:

- affected version/commit;
- steps to reproduce;
- potential impact;
- a suggested fix if you have one.

You should receive an acknowledgement within a few days. Please give us a
reasonable time to fix the issue before disclosing it publicly.

## Known hardening notes

- **The API has optional built-in authentication** (`auth:` in config): a web
  login form with HttpOnly cookie sessions, `admin`/`viewer` roles (PBKDF2),
  `X-CSRF-Token` + `Origin` check on cookie mutations, login rate limiting and
  `auth_log`. API clients may also use `Authorization: Bearer` or HTTP Basic.
  Disabled by default for backwards compatibility; the HTTP server binds to
  `0.0.0.0:5000`. Enable `auth` or restrict access with a reverse proxy/SSO or
  firewall. Do **not** attach `basicAuth` middleware in Traefik — it breaks the
  login form (see [docs/58-traefik.md](docs/58-traefik.md)).
- **Secrets** (MQTT password, Telegram token, API password) must be kept out of
  git: use an untracked `config.yml` or environment variables. Do not commit
  them. `!env VAR` in YAML and environment overrides (`STRAZH_ADMIN_PASSWORD`,
  `STRAZH_MQTT_PASSWORD`, `STRAZH_TELEGRAM_TOKEN`) are supported and take
  precedence over the file without being written to the canonical SQLite config.
  `GET /api/config` redacts credential-like keys (`password`, `token`,
  `bot_token`, `secret`, `api_key`, `webhook_url`); `PUT /api/config` merges
  redacted placeholders back from the current config instead of overwriting.
- **Sidecars** (GenAI, semantic search, detector, transcription, classifiers)
  are HTTP/Unix-socket integrations. Response sizes are capped (1 MiB) and
  ffmpeg subprocesses have timeouts, but only configure sidecars you trust.
- **Models** are downloaded from third-party sources by
  `scripts/download-models.sh`. Verify untrusted model files before running
  them in production; ONNX Runtime executes model graphs.
- **FFmpeg child processes** run with the same privileges as the service.
  Run the container as a non-root user where possible and restrict camera URLs
  to trusted sources.

## Scope

Strazh is an NVR for authorized surveillance of your own premises. Reports
about bypassing authentication on systems you do not own, or about abusing
camera streams, are out of scope.

### Self-restart endpoint

`POST /api/system/restart` is disabled by default. It is enabled only when
`STRAZH_RESTART_SOCK` points to a mounted Docker Engine Unix socket (prefer
`/var/run/docker.sock:ro`) and `STRAZH_CONTAINER_NAME` names the container.
Set `STRAZH_RESTART_ENABLED=0` to force it off, and only grant `admin` access.
This lets the UI apply camera/record/detection changes without SSH, but grants
the container the ability to restart itself via Docker. Protect the API with
`auth:` or a reverse proxy/firewall when enabling it.
