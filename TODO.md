# TODO — Strazh (Rust)

Актуально на **0.5.2** (2026-12-26). Выполненные этапы M0–M20 и закрытые
пункты M21/M22/M23 удалены из плана — их история в [CHANGELOG.md](CHANGELOG.md) и
[docs/60-frigate-parity.md](docs/60-frigate-parity.md). Один пункт = один
коммит. Отмечать `[x]` только после сборки, тестов и (для пунктов с нагрузкой)
проверки на сервере.

Легенда: `[ ]` — todo, `[~]` — in progress.

## Текущий прод (контекст для задач)

- Docker `ghcr.io/serjsivkov/strazh:0.5.2`, `:5001 → 5000`, Traefik/k3s HTTPS
  `strazh.cloud-basis.ru`, ingress без `basicAuth` (вход через форму в UI).
- 43 активные камеры (в каноническом конфиге SQLite `config` table), 6 групп,
  `strazh.db` ~129 МБ; YAML `/opt/strazh/config.yml` остаётся смонтированным
  только как резервный адаптер импорта (ADR-0017).
- Безопасность: пользователи с ролями `admin`/`viewer` (PBKDF2), cookie-сессия
  + `X-CSRF-Token` + Origin, rate limit логина, `auth_log`, admin-only restart.
- Бэкап: `strazh db backup` / `scripts/backup-db.sh` (cron `35 3 * * *`, docs/76),
  миграции `schema_version` v3. Идемпотентный деплой: `scripts/redeploy_strazh.sh`.
- Frigate остановлен и удалён; watchdog в cron отключён.

## M21. Инфраструктура и качество (остаток)

- [ ] **M21.3** arm64-образ: проверить на реальном ARM-хосте (сборка multiarch уже есть).

## M24. Производительность, надёжность и качество (закрыто в 0.5.0)

Все 20 пунктов M24.1–M24.20 выполнены и закоммичены в 0.5.0–0.5.1;
подробности — в [CHANGELOG.md](CHANGELOG.md).

## M25. Аудит 0.5.1: безопасность, UI, производительность и CI

Контекст: ~29k LOC Rust (12 crates), ~5.2k LOC UI, 76 docs, 17 ADR.
Аудит кода и безопасности выявил незавершённые части M22/M24 и новые дыры.

### P0 — безопасность и корректность

- [x] **M25.1** CI `ui-smoke`: убран EXIT-trap, убивавший сервер между шагами;
      закреплён `@playwright/test@1.49.1`; `ci` и `ui-smoke` зелёные.
- [x] **M25.2** Безопасность API: маскирование `secret` в
      `GET /api/settings/webhooks`, санитизация `person.name` в
      `/api/persons/:id/train`, валидация `box_norm` в `event_crop_handler`,
      allowlist путей `/api/live/:camera/*path`, `is_finite()` в
      `parse_purge_time`, `csrf_token` в `/api/auth/session`.
- [x] **M25.3** Auth по умолчанию: бинд `127.0.0.1:5000` вместо `0.0.0.0`
      или явный `STRAZH_ALLOW_INSECURE=1`; включённый auth в `config.example.yml`.
- [x] **M25.4** Утечка env-секретов в канонический JSON/SQLite:
      `apply_env_secrets()` подставляет пароль в `NvrConfig`, который затем
      сериализуется в `config` table (`config.rs:926-947`, `lib.rs:2310-2315`),
      противореча SECURITY.md/README. Вынести секреты в runtime-only слой.
- [x] **M25.5** Настоящая проверка `STRAZH_TRUSTED_PROXIES` против
      `ConnectInfo<SocketAddr>` + CIDR в rate limit (`lib.rs:1892-1919`);
      сейчас XFF подменяем, лимит 10/5 мин обходится.
- [x] **M25.6** Rate limit на Basic/Bearer 401 в `auth_middleware` и отзыв
      Basic-пароля из конфига при смене пароля в UI (`auth_password_handler`).
- [x] **M25.7** Доделать M22.2 `detect_inputs`: кадры доп. входов сейчас не
     передаются в основной pipeline (временно отключены с warning);
      подключить к общему каналу + hwaccel + STOP.
- [x] **M25.8** Prod-деплой: убрать `docker.sock` и включить
      `STRAZH_RESTART_ENABLED=0`, привести `docker run` к `read_only`,
      `no-new-privileges`, `pids_limit`, `mem_limit`, `tmpfs` из compose.

### P1 — производительность и надёжность

- [x] **M25.9** `/api/stats`: кэш `archive_daily_estimate` на 60 с вместо
      полного перебора `recordings` + `stat` на каждой строке каждые 2–5 с.
- [x] **M25.10** Семафор FFmpeg расширен на `clip_handler` и
      `event_clip_handler`; `updatePreviews` пропускает скрытую вкладку.
- [ ] **M25.11** Унифицировать источник «включённых камер»: env/CLI
      `state.record_cameras`, SQLite `record_cameras`, эвристика
      `archive_daily_estimate` (B1); убрать двойной вызов `fs::metadata`.
- [ ] **M25.12** Гонки рендеров UI: `renderGeneration` token в `route()`,
      `AbortController` для `api()`, очистка таймеров/HLS/observers,
      повторная привязка delegated handler'ов после `renderGroupSections()`.
- [ ] **M25.13** Redaction в `/api/config` URL с инлайн-кредами
      (`rtsp://user:pass@`, `?token=`) и произвольных секретных ключей.
- [ ] **M25.14** O(1) `SessionStore` + очистка/кап `attempts`;
      PBKDF2 310k–600k + dummy-хеш для несуществующего пользователя.
- [ ] **M25.15** `ConfigSync`: дельта hot-apply в watcher сравнивает
      `fresh` с последним применённым конфигом, а не со стартовым;
     атомарный CAS для `camera_restart_requests`; подхват новых/удалённых камер.

### P2 — UI, доступность, тесты и документация

- [x] **M25.16** Локализованы последние 4 RU-строки и оценка архива,
      удалены 3 мёртвых ключа, `colspan` 15, защита от двойного commit
      при переименовании, `safeUrl` для `src`/`href`, очистка hover-видео,
      включена WS-инвалидация с backoff, `rec-purge-camera` guard.
- [ ] **M25.17** Доделать M24.10/M24.12: подписи motion tuner/event modal,
      `aria-live` для статусов, `:focus-visible`, убрать inline `onclick`,
      расширить `i18n.test.js` проверкой used/unused.
- [ ] **M25.18** Восстановить интерактивные Playwright-сценарии (EN/RU,
      webhooks, classes, multiview, purge) и реальный coverage-отчёт
      (`cargo llvm-cov`), убрать `continue-on-error` у `audit-check`.
- [ ] **M25.19** Авто-bump `sw.js`/`index.html` из `CARGO_PKG_VERSION`;
      расширить `check-docs.sh` (проверка `?v=`, `strazh-shell-vN`, git-теги,
      `RUST_VERSION`); единый Rust toolchain (1.96 везде).
- [ ] **M25.20** Security headers (CSP, X-Content-Type-Options,
      X-Frame-Options, Referrer-Policy), `DefaultBodyLimit`,
      `sanitize_camera` против `.`/`..`, скрытие admin-кнопок для `viewer`.

## Отложено (требует внешних ресурсов)

- **M21.4 / M2.5** In-process libav decode — нет `libav-dev` в образе, ADR-0002.
- **M21.5 / M4.5** TFLite detector — нет совместимой модели/`libtensorflowlite_c`.
- **M22.6** PTZ/autotracking — нет PTZ-камер, нужен отдельный ADR.
- **M22.7** TensorRT/CUDA — нет GPU для разработки и smoke-теста.
- **M22.8** nginx-vod manifest / bootstrap ladder — упрощённый HLS устраивает.
- **M22.9** Cloud storage / SMB (S3/MinIO/SMB) — нет хранилища.
- **M9.4** Наблюдение за продом после остановки Frigate до 2027-01-03.

## Правила

- Каждый пункт — отдельный коммит с осмысленным сообщением.
- Перед коммитом: `cargo fmt`, `cargo clippy --all-targets -- -D warnings`,
  `cargo test`, `node --check ui/app.js` (для UI-правок), `./scripts/check-docs.sh`.
- Документация по реализации/замерам — в `docs/`; ADR — в `architecture/`.
- Замеры нагрузки — только на тестовом сервере, не на проде без крайней нужды.
- Не коммитить секреты (`.env`, MQTT-пароли, `/opt/strazh/config.yml`).
- Frigate остановлен и удалён; при возврате к нему — только по явному решению.

### Релиз и публикация (проверено на практике)

- **Правило (обязательное): перед проставлением тега `vX.Y.Z` CI должен быть
  зелёным** — `ci` и `ui-smoke` на коммите, который тегируется. Не создавать
  тег и не пушить его, если любой из workflows красный или ещё выполняется;
  сначала исправить причину и дождаться success. `publish.yml` запускается
  только на теге и не является предусловием тега.

- Версия в `Cargo.toml` обязательно равна тегу: перед `git tag vX.Y.Z`
  поднять workspace version, `ui/index.html`/`ui/sw.js` (`?v=X.Y.Z`,
  `strazh-shell-vN`), примеры `/api/version` в docs и запушить `Cargo.lock`.
  `/api/version` берётся из `CARGO_PKG_VERSION`.
- GitHub Actions НЕ пересобирает образ при повторном push уже существующего
  тега (force-push тега тоже не запускает workflow) — создавать новый тег.
- Перед сборкой проверять диск: `cargo build` создаёт ~8 ГБ в `target/`;
  при ENOSPC удалять `target/` (не коммитится, `.gitignore`).
- При публикации multiarch локальный `docker pull` на Mac arm64 получает
  arm64-образ; для передачи на прод всегда указывать `--platform linux/amd64`.
- Если GHCR/Docker Hub отдают слои с таймаутом, доставлять образ через
  `docker save/load` (AMD64!).
- Перед релизом: `cargo fmt --check`, `cargo test --workspace`,
  `cargo clippy --workspace --all-targets -- -D warnings`, `./scripts/check-docs.sh`,
  `node --check ui/*.js`, `node ui/i18n.test.js`, `./scripts/check-ci-green.sh`
  (проверяет зелёный `ci` и `ui-smoke` для HEAD перед тегом).
- После деплоя проверять: `/api/version`, `/api/auth/session`,
  что секреты не отдаёт `/api/config`, `PUT /api/config` (с бэкапом),
  список камер, load average, отсутствие Frigate-контейнеров.
