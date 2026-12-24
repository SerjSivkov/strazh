# TODO — Strazh (Rust)

Актуально на **0.4.34** (2026-12-24). Выполненные этапы M0–M14 убраны из
плана — их история осталась в [CHANGELOG.md](CHANGELOG.md) и [docs/](docs/).
Один пункт = один коммит. Отмечать `[x]` только после сборки, тестов и
(для пунктов с нагрузкой) проверки на сервере.

Легенда: `[ ]` — todo, `[~]` — in progress.

## Текущий прод (контекст для задач)

- Docker `ghcr.io/serjsivkov/strazh:0.4.34`, `:5001 → 5000`, Traefik/k3s HTTPS
  `strazh.cloud-basis.ru`, ingress без `basicAuth` (вход через форму в UI).
- 57 камер в `/opt/strazh/config.yml` (43 активные, 14 удалённых в UI),
  `strazh.db` ~96 МБ (239k записей, 60k событий), 6 групп камер.
- Frigate остановлен и контейнеры удалены, watchdog в cron отключён.
- Канонический конфиг (камеры, `auth`, USER-настройки) может храниться в SQLite
  (`config` table) и импортируется из YAML через `strazh config import`;
  YAML остаётся для обратной совместимости.
- Бэкап `strazh.db` — `strazh db backup` / `scripts/backup-db.sh` (docs/76).

## M16. Надёжность и данные (приоритет 1)

- [x] **M16.1** Бэкап `strazh.db` (SQLite online backup через `.backup()` или
      `sqlite3 .backup`, не копировать файл на работающем WAL) + проверка
      восстановления; включить в `backup_config.sh` и задокументировать
      runbook отката. Сейчас при потере БД теряются все пользовательские
      настройки, события и индекс записей.
- [x] **M16.2** Версионируемые миграции SQLite: таблица `schema_version`,
      мигратор в `RecordDb::init()` (`crates/strazh-record/src/db.rs`),
      вместо ad-hoc `ALTER TABLE`. Явный `PRAGMA busy_timeout=5000`.
- [x] **M16.3** Запретить дрейф конфига: убрать декоративные поля
      `camera_groups`/`group` из `/opt/strazh/config.yml` (Rust их не читает)
      или сделать их каноническими; один источник правды для имён/групп.
- [x] **M16.4** `stale`/health по камерам в UI: показывать время последнего
      кадра/сегмента на карточке и в `/api/stats`, чтобы «record» без сегментов
      был виден сразу (как это было с `gcom_00000037`).

## M17. Единое хранилище настроек (ADR-/Раунд 2 из архитектурного трека)

Цель: камеры и настройки хранятся только в БД; YAML остаётся импортом/экспортом.

- [x] **M17.1** Таблица `config (id=1, version, json, updated_at)` + `NvrConfig::to_json`/
      `from_json` в `strazh-core`, команда `strazh config import --config … --db …`
      с переносом всех 7 ключей `settings` в канонический JSON.
- [x] **M17.2** `ApiState.config` → `Arc<RwLock<NvrConfig>>` с загрузкой из БД;
      `auth_middleware` читает auth из кэша с инвалидацией на записи;
      `/api/settings/*` пишут в канонический конфиг в одной транзакции.
- [x] **M17.3** Убрать обязательный `--config` из `run()`/`serve()` и проверку
      файла в `docker/entrypoint.sh`; bootstrap пути к БД и админа через env.
- [x] **M17.4** Секреты (`auth.password`, `mqtt.password`, `telegram.bot_token`):
      либо env (`STRAZH_ADMIN_PASSWORD`, `STRAZH_TELEGRAM_TOKEN`, …), либо
      отдельная таблица `secrets` с запретом экспорта. Реализовать обещанный
      `!env` или убрать его упоминания из docs/example.
- [x] **M17.5** Hot reload камерных циклов по `config.version` (применение
      имени/группы/записи без полного перезапуска контейнера).

## M18. Безопасность и авторизация

- [x] **M18.1** Роли/пользователи в БД (сейчас один `auth.user`/`auth.password`
      в YAML), смена пароля из UI, ограничение попыток входа (rate limit на
      `/api/auth/login`), audit-log входа.
- [x] **M18.2** CSRF-защита для cookie-сессии: сейчас `csrf_middleware`
      проверяет только `Origin` при его наличии; добавить `SameSite` + явный
      CSRF-токен для всех мутирующих запросов.
- [x] **M18.3** Защита `/api/system/restart` (docker.sock): подтверждение и
      аудит, а также флаг отключения в конфиге.

## M19. Интерфейс и UX

- [x] **M19.1** Локализация (i18n): словарь RU/EN и переключатель в topbar
      (сейчас RU захардкожен в `ui/app.js`).
- [x] **M19.2** Drag&drop вершин масок в motion tuner (сейчас только
      добавление/отмена точки по клику).
- [x] **M19.3** Редактирование камер в UI: добавление новой камеры (URL,
      fps/размер, запись) без правки YAML, если M17 не заменяет это целиком.
- [x] **M19.4** Единый блок «Запись» на странице камеры: сейчас статус record
      и кнопка включения разнесены; добавить индикатор «сегменты идут / нет
      сегментов N мин» и быстрый переход к записям камеры.
- [x] **M19.5** Экспорт/импорт настроек (groups, names, order, record, retention)
      как JSON в UI для бэкапа и переноса между серверами.

## M20. Функционал (по docs/60-frigate-parity.md)

- [ ] **M20.1** Classes/training UI для classification-моделей (сейчас только
      ручные атрибуты через API/UI).
- [ ] **M20.2** Multiple ffmpeg inputs per camera (роли `detect`/`record`
      с разных потоков) — сейчас используется только первый detect-вход.
- [ ] **M20.3** Расширенные метрики capture: `skipped`, `decode_ms`, `queue`,
      `drops` в `/api/stats` и графиках.
- [ ] **M20.4** Webhooks/уведомления (помимо Telegram и MQTT) для событий
      и распознанных персон.
- [ ] **M20.5** PTZ/autotracking — отдельный ADR, только для камер с PTZ.
- [ ] **M20.6** Preview clips / Object export UI (сейчас только кадры и clip.mp4).
- [ ] **M20.7** Region grid settings в UI (сейчас только YAML `regions:`).
- [ ] **M20.8** TensorRT / CUDA blocking sync detector (нужен GPU для smoke-теста).
- [ ] **M20.9** Blur confidence filter: параметр `face_recognition.blur_confidence_filter`
      есть в конфиге, но эффект не применяется.
- [ ] **M20.10** Face training UI + reprocess существующих событий (сейчас
      синхронизация каталога `faces_dir` + рестарт).
- [ ] **M20.11** nginx-vod manifest / bootstrap ladder для VOD (сейчас упрощённый HLS).
- [ ] **M20.12** Cloud storage / SMB shares для архивов (по ANALOG/MINIO/SMB).
- [ ] **M20.13** Классы аудиодетекции (bark/speech/yell) из коробки: сейчас
      нужен внешний `audio.classifier_url` HTTP-сайдкар.
- [ ] **M20.14** Генератор конфига / мастер добавления камер для новых
      пользователей (как config generator в Frigate); частично закрывается M19.3.

## M21. Инфраструктура и качество

- [ ] **M21.1** Non-root пользователь в Docker (`USER strazh`), read-only rootfs
      где возможно, resource limits в compose.
- [ ] **M21.2** Уменьшение образа (сейчас ~768 МБ): multi-stage без
      Python-wheel-прослойки, отдельный runtime-слой.
- [ ] **M21.3** arm64-образ: проверить на реальном ARM-хосте (сборка уже multiarch).
- [ ] **M21.4** In-process libav decode (M2.5) при появлении libav-dev в образе;
      ADR-0002.
- [ ] **M21.5** TFLite-детектор (M4.5) при появлении совместимой модели
      без квантования или `libtensorflowlite_c.so`.
- [ ] **M21.6** Интеграционные тесты capture/ffmpeg с синтетическим видео,
      coverage-отчёт.
- [ ] **M21.7** Свести устаревшие статусы в `docs/05`, `docs/60`,
      `docs/58-traefik.md` (basic auth → форма входа), `docs/74-audit` к
      текущей нумерации M0–M21.

## Отложено (не приоритет)

- **M2.5 / M15.4** In-process libav decode — см. M21.4.
- **M4.5 / M15.5** TFLite detector — см. M21.5.
- **M9.4** Наблюдение за продом после остановки Frigate до 2027-01-03.
- **M13.7 / M20.1** Classes/training UI.
- **M13.8 / M20.5** PTZ/autotracking.
- **M14.2 / M19.1** Локализация.
- **M14.5 / M19.2** Drag&drop вершин масок.

## Правила

- Каждый пункт — отдельный коммит с осмысленным сообщением.
- Перед коммитом: `cargo fmt`, `cargo clippy --all-targets -- -D warnings`,
  `cargo test`, `node --check ui/app.js` (для UI-правок).
- Документация по реализации/замерам — в `docs/`; ADR — в `architecture/`.
- Замеры нагрузки — только на тестовом сервере, не на проде без крайней нужды.
- Не коммитить секреты (`.env`, MQTT-пароли, `/opt/strazh/config.yml`).
- Frigate остановлен и удалён; при возврате к нему — только по явному решению.

### Релиз и публикация (проверено на практике)

- Версия в `Cargo.toml` обязательно равна тегу: перед `git tag vX.Y.Z`
  поднять workspace version и запушить Cargo.lock. `/api/version` берётся
  из `CARGO_PKG_VERSION`.
- GitHub Actions НЕ пересобирает образ при повторном push уже существующего
  тега (force-push тега тоже не запускает workflow) — создавать новый тег.
- Перед сборкой проверять диск: `cargo build` создаёт ~8 ГБ в `target/`;
  при ENOSPC удалять `target/` (не коммитится, `.gitignore`).
- `/config/config.yml` смонтирован bind-монтом файла: `rename()` поверх него
  даёт EBUSY; конфиг-редактор пишет in-place с бэкапом. При переходе на M17
  этот пункт станет неактуальным.
- Перед релизом: `cargo fmt --check`, `cargo test --workspace`,
  `cargo clippy --workspace --all-targets -- -D warnings`.
- После деплоя проверять: `/api/version`, `/api/auth/session`,
  что секреты не отдаёт `/api/config`, `PUT /api/config` (с бэкапом),
  список камер, load average, отсутствие Frigate-контейнеров.
