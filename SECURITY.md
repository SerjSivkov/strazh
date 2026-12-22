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

- **The API has optional built-in authentication** (`auth:` in config: basic
  auth and/or Bearer token), disabled by default for backwards compatibility.
  The HTTP server binds to `0.0.0.0:5000` by default. Enable `auth` or put it
  behind a reverse proxy with basic auth / SSO or a firewall. See
  [docs/58-traefik.md](docs/58-traefik.md).
- **Secrets** (MQTT password, Telegram token, API password) must be kept out of
  git: use an untracked `config.yml` or environment variables. Do not commit
  them. The `!env` YAML tag is not supported. `GET /api/config` redacts
  credential-like keys (`password`, `token`, `bot_token`, `secret`, `api_key`,
  `webhook_url`) from the YAML it serves; the config editor reads the raw file,
  so keep the editor behind auth/reverse proxy as well.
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
`STRAZH_RESTART_SOCK` points to a mounted Docker Engine Unix socket (e.g.
`/var/run/docker.sock:ro`) and `STRAZH_CONTAINER_NAME` names the container.
This lets the UI apply camera/record/detection changes without SSH, but grants
the container the ability to restart itself via Docker. Protect the API with
`auth:` or a reverse proxy/firewall when enabling it.
