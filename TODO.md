# TODO — Strazh (Rust)

Актуально на **0.7.0** (2026-12-27). Выполненные этапы M0–M20, M21/M22/M23,
P0 и P1 M25 удалены из плана — их история в [CHANGELOG.md](CHANGELOG.md) и
[docs/60-frigate-parity.md](docs/60-frigate-parity.md). Один пункт = один
коммит. Отмечать `[x]` только после сборки, тестов и (для пунктов с нагрузкой)
проверки на сервере.

Легенда: `[ ]` — todo, `[~]` — in progress.

## Текущий прод (контекст для задач)

- Docker `ghcr.io/serjsivkov/strazh:0.6.1` → `0.7.0`, `:5001 → 5000`, Traefik/k3s HTTPS
  `strazh.cloud-basis.ru`, ingress без `basicAuth` (вход через форму в UI).
- 43 активные камеры (в каноническом конфиге SQLite `config` table), 6 групп,
  `strazh.db` ~129 МБ; YAML-монт `/opt/strazh/config.yml` удалён, канонический
  конфиг в SQLite (ADR-0017). Контейнер: `read_only`, `user 1000:1000`,
  `no-new-privileges`, `docker.sock` не монтируется, `STRAZH_RESTART_ENABLED=0`.
- Безопасность: пользователи с ролями `admin`/`viewer` (PBKDF2), cookie-сессия
  + `X-CSRF-Token` + Origin, rate limit логина и Basic/Bearer, `auth_log`;
  `STRAZH_TRUSTED_PROXIES` проверяется против peer IP/CIDR; PBKDF2 310k.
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

### P0 и P1 (закрыто в 0.6.0–0.6.1 / 0.7.0)

- **M25.1–M25.8 (P0)** — CI `ui-smoke`, безопасность API, безопасный бинд,
  защита env-секретов в SQLite, trusted proxies, rate limit Basic/Bearer,
  `detect_inputs`, прод-деплой по ADR-0017.
- **M25.9–M25.15 (P1)** — кэш `/api/stats`, семафор FFmpeg, unify enabled
  cameras, гонки рендеров UI, redaction URL, O(1) SessionStore, дельта-watcher.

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

## M26. Новые улучшения и фичи (по аудиту 0.6.1/0.7.0)

Контекст: после закрытия P0/P1 M25 главные резервы — это observability,
удобство публичного продукта и защита от инцидентов при росте камер.

### Безопасность и надёжность

- [ ] **M26.1** Dummy-PBKDF2 для несуществующего пользователя (убрать
      timing-различение имён), `getrandom`/fail-closed при отсутствии entropy.
- [ ] **M26.2** Security headers (`CSP`, `X-Content-Type-Options`,
      `X-Frame-Options`, `Referrer-Policy`), `DefaultBodyLimit` и `sanitize_camera`
      против `.`/`..`.
- [ ] **M26.3** Защита `/metrics`: отдельный порт или `/api/status/metrics`
      под auth + документирование reverse-proxy gate.
- [ ] **M26.4** Строгая схема `/api/settings/import` (serde по каждому ключу,
      проверка всех камер, лимит размера).
- [ ] **M26.5** Uniфицировать роли `admin`/`viewer` для cookie и Basic/Bearer;
      скрывать admin-кнопки в UI при `role !== 'admin'`.

### Функционал и публичный продукт

- [ ] **M26.6** Экспорт конфигурации в YAML из UI (`GET /api/config/export`)
      и `strazh config import` без ручного редактирования файла.
- [ ] **M26.7** Планировщик архивов: выборочный экспорт клипов за период
      по выбранным камерам/событиям в ZIP из страницы «Записи» (сейчас ZIP
      только в `#/multiview`).
- [ ] **M26.8** Уведомления о событиях по расписанию (digest в Telegram:
      сводка за день/неделю по персонам и камерам) + настройка в UI.
- [ ] **M26.9** Поиск по событиям с фильтром по диапазону confidence/label
      и сохранённые пресеты фильтров в SQLite.
- [ ] **M26.10** Health-дашборд камер: график FPS/событий/диска за 24 ч
      на странице «Система» с использованием существующих `/metrics` и `/api/stats`.

### Инфраструктура и качество

- [ ] **M26.11** Реальный coverage-отчёт (`cargo llvm-cov`) в CI и
      актуализация интерактивных Playwright-сценариев из M25.18.
- [ ] **M26.12** Авто-bump `sw.js`/`index.html` из `CARGO_PKG_VERSION`;
      единый Rust toolchain 1.96 в `Cargo.toml`/`rust-toolchain.toml`/Dockerfile.
- [ ] **M26.13** Единый формат JSON-логов для всех потоков (capture, detector,
      API, retention) с correlation id запроса.
- [ ] **M26.14** Реестр таймеров/HLS/AbortController в UI + полный отказ от
      inline `onclick` ради строгой CSP (M25.12, M25.17).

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
