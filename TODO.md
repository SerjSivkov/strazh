# TODO — Strazh (Rust)

Актуально на **0.4.53** (2026-12-25). Выполненные этапы M0–M20 и закрытые
пункты M21/M23 удалены из плана — их история в [CHANGELOG.md](CHANGELOG.md) и
[docs/60-frigate-parity.md](docs/60-frigate-parity.md). Один пункт = один
коммит. Отмечать `[x]` только после сборки, тестов и (для пунктов с нагрузкой)
проверки на сервере.

Легенда: `[ ]` — todo, `[~]` — in progress.

## Текущий прод (контекст для задач)

- Docker `ghcr.io/serjsivkov/strazh:0.4.53`, `:5001 → 5000`, Traefik/k3s HTTPS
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

## M22. Функционал (оставшиеся пробелы по Frigate)

- [x] **M22.1** Classes/training UI: словарь классов (`GET/PUT /api/classes`),
      массовая классификация (`PATCH /api/events/bulk/classify`), редактор
      JSON-карты на вкладке «API и конфиг».
- [x] **M22.2** Несколько `detect`-входов на камеру: `FfmpegConfig::detect_inputs()`,
      дополнительные FFmpeg-процессы с подсчётом кадров в `/api/stats`.
- [x] **M22.3** Object cropping/export: `GET /api/events/:id/crop.jpg` по
      `box_norm` с паддингом, превью и кнопка скачивания в карточке события.
- [x] **M22.4** Face training UI + reprocess: `POST /api/persons/:id/train`
      (загрузка фото, сохранение в галерею и `face_embeddings`),
      `POST /api/persons/reprocess`, кнопки в разделе «Персоны».
- [x] **M22.5** Webhooks UI: `GET/PUT /api/settings/webhooks` + форма на вкладке
      «API и конфиг», hot-apply `WebhookSender` без рестарта.

## M24. Производительность, надёжность и качество (по аудиту 0.4.49)

Контекст: ~27.8k LOC Rust (12 crates), ~4.9k LOC UI, 76 docs, 17 ADR, прод на
43 камерах. Аудит кода и документации показал, что формально M21/M23 закрыты,
но остались конкретные узкие места и расхождения плана с фактом.

### Производительность и архитектура

- [ ] **M24.1** Снять синхронный SQLite с tokio-воркеров: `cameras_handler`
      (`crates/strazh-api/src/lib.rs:1097-1195`) открывает БД 4 раза и делает
      43 `last_segment_time` на запрос, `auth_log`/`CameraState` тоже синхронны.
      Ввести пул соединений или `spawn_blocking` + батч-запрос последних сегментов.
- [ ] **M24.2** Hot-apply конфига как дельта: watcher (`strazh-cli/src/bin/strazh.rs:1616-1642`)
      перезапускает все `initial_cameras` при любой смене `config.version`;
      новые/удалённые камеры не подхватываются без рестарта. Атомарная обработка
      `camera_restart_requests` (сейчас двойной consume в `run_camera` и
      `run_camera_once`, `strazh.rs:2146-2153,2805-2820`).
- [ ] **M24.3** Ограничить и коалесцировать FFmpeg в API: семафор на
      `build_clip`/`export_hls`/`camera_frame_handler`/`vod_download_handler`,
      лимит размера body в `live_proxy_handler` (`lib.rs:4606-4640`), кэш кадров
      не только для выключенных камер (сейчас `updatePreviews` даёт ~21 req/s
      к `/api/:camera/latest.jpg`).
- [ ] **M24.4** Дашборд на 43 камеры: `IntersectionObserver` для previews,
      пагинация/виртуализация, использовать существующий WebSocket `/ws`
      (`lib.rs:4772-4798`, сейчас не используется в `ui/app.js`) для инвалидации
      вместо polling.
- [ ] **M24.5** Оптимизировать `birdseye.render()`: сейчас вызывается на каждый
      кадр каждой камеры (~43 × FPS) вместо единого sampling-цикла 1 кадр/с.

### Безопасность и надёжность

- [ ] **M24.6** Убрать `expect()`/`panic!` в production-коде: `session.rs:49,57`,
      `frame.rs:158,169,183`, `strazh.rs:1823,1839,1843,2914`, `db.rs:1329`,
      `tensor.rs:309,316`. При `panic="abort"` это роняет весь процесс.
- [ ] **M24.7** Закрыть CSRF для Basic-авторизации: mandatory `Origin` на
      мутирующих запросах (`csrf_middleware`, `lib.rs:402-449`), проверка
      `X-Forwarded-For` по доверенным прокси в rate limit, fail-fast при
      `auth.enabled: true` без учётных данных.
- [ ] **M24.8** Привести прод-деплой к ADR-0017: убрать конфликтующие монты
      `/config` (`scripts/redeploy_strazh.sh:42,45`), смонтировать `docker.sock:ro`
      (сейчас `:rw`, расходится с SECURITY.md), убрать `|| true` на бэкапе БД,
      убрать захардкоженный `STRAZH_RECORD_CAMERAS` из скрипта.
- [ ] **M24.9** Graceful shutdown аудио/record-only потоков по `STOP` и мапинг
      `SQLITE_BUSY` в 503/429 вместо 500.

### UI и доступность

- [ ] **M24.10** Завершить локализацию: 6 оставшихся RU-строк в `ui/app.js`
      (`722,2494,2819,2866,3151`), убрать 16 мёртвых/мусорных ключей
      (`str.009..011` и др.) в `ui/i18n.js`, локализовать `title`/`aria-label`
      в `ui/index.html`.
- [ ] **M24.11** Авто-bump версии SW из `CARGO_PKG_VERSION` при сборке, убрать
      ручной `?v=0.4.49` из `index.html`/`sw.js`; добавить `catch` на
      `cache.addAll(SHELL)` и уведомление пользователя при смене SW.
- [ ] **M24.12** Доступность: focus trap / Escape / возврат фокуса в модалках,
      `<label for>` для полей, `aria-live` для статусов, keyboard-альтернатива
      drag&drop ordering, горизонтальный скролл таблиц на мобильных.
- [ ] **M24.13** Закрыть расхождения M23.4 и M23.9 с фактом: либо реализовать
      группировку событий по треку и hover-превью клипа + полноценный
      `/api/v2/*` с `utoipa`-схемами (сейчас `/api/v2/status` + OpenAPI на
      25 путей из ~75), либо переформулировать их как отдельные этапы.

### Тесты и CI

- [ ] **M24.14** Тесты `strazh-cli` runner: сейчас 3 теста на 3046 строк
      (`strazh.rs:3023-3046`); покрыть `load_effective_config`, `run_camera`,
      `run_camera_once`, `detect_frame`, `run_audio`, `StallWatchdog`.
- [ ] **M24.15** Тесты API handlers: `camera_frame`, `live_proxy`, `vod`,
      `vod_download` (ZIP), `camera_restart`, `events_search`, `settings_import/export`,
      `log`, `prometheus_handler`; feature-gated тесты ORT/OpenVINO.
- [ ] **M24.16** UI-тесты: `node --check` в `ci.yml`, JS unit-тесты для
      `i18n.js`/`app.js`, интерактивные Playwright-сценарии (создание камеры,
      motion tuner, мультивью, purge, EN/RU), cleanup фонового процесса в
      `ui-smoke.yml`, coverage-отчёт в CI (M21.6 заявляет coverage, но его нет).
- [ ] **M24.17** CI hardening: `cargo test --features openvino,ort-dynamic`,
      `cargo audit`, `shellcheck` для shell-скриптов, `@playwright/test` cache,
      синхронизация `RUST_VERSION` в `Dockerfile` (`1.96`) с `Cargo.toml` (`1.80`).

### Документация и релизная дисциплина

- [ ] **M24.18** Расширить `scripts/check-docs.sh`: проверка `CHANGELOG.md`
      ↔ `git tag` (нет дублей версий, все теги отражены), `README.en.md`
      и не-JSON упоминаний версии в `TODO.md`/`docs/60`, ссылок на docs.
- [ ] **M24.19** Актуализировать `config/config.example.yml`: добавить
      закомментированный пример `webhooks:`, `auth.enabled: true` с `!env`;
      уточнить в README, что `STRAZH_MODELS_DIR` влияет только на
      `download-models.sh`, а не на entrypoint контейнера.
- [ ] **M24.20** Убрать остатки исторических инструкций в `docs/56`, `docs/57`,
      `docs/75`, `SECURITY.md` и шаблон `basicAuth` middleware в
      `deploy/k8s/strazh.yaml:39`.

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
  `cargo clippy --workspace --all-targets -- -D warnings`, `./scripts/check-docs.sh`.
- После деплоя проверять: `/api/version`, `/api/auth/session`,
  что секреты не отдаёт `/api/config`, `PUT /api/config` (с бэкапом),
  список камер, load average, отсутствие Frigate-контейнеров.
