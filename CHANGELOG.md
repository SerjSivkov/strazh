# Changelog

Формат основан на [Keep a Changelog](https://keepachangelog.com/ru/1.1.0/).
Проект следует [Semantic Versioning](https://semver.org/lang/ru/):
`0.x` — до 1.0 API и схема БД могут меняться; миграции SQLite версионируются (`schema_version`).

## [Unreleased]

## [0.9.1] — 2026-12-27

### Интерфейс
- В хедере кнопка выбора языка теперь показывает **текущий** язык (`RU` /
  `EN`), а по клику открывается выпадающая панель с переключением
  «Русский» / «English»; закрытие по внешнему клику и `Escape`.
- Обновлён интерактивный Playwright-сценарий EN/RU в `ui-smoke.yml`.


## [0.9.0] — 2026-12-27

### Безопасность и надёжность (M26)
- **M26.1** Dummy-PBKDF2 для несуществующих пользователей (убрано
  timing-различение имён), `getrandom` с fail-closed при отсутствии entropy.
- **M26.3** `/api/status/metrics` под обязательной авторизацией и
  `STRAZH_METRICS_AUTH=1` для закрытия публичного `/metrics`.
- **M26.4** Строгая типизированная схема `/api/settings/import`
  (`deny_unknown_fields`, проверка всех камер, лимит 2 МиБ).
- **M26.5** Единое разрешение ролей `admin`/`viewer` для cookie, Basic и
  Bearer; viewer read-only для всех способов аутентификации.
- **M26.13** `X-Request-Id` correlation id и `tracing::info_span!` для HTTP.
- **M26.14** Реестр таймеров/AbortController в UI, строгий `script-src 'self'`.

### Функционал и интерфейс (M26)
- **M26.6** `GET /api/config/export` — экспорт канонического конфига SQLite
  в redacted YAML + кнопка «Скачать YAML» в «Система → API и конфиг».
- **M26.7** Выборочный ZIP-экспорт клипов за период до 9 камер из «Записей».
- **M26.8** Telegram digest (`/api/telegram/digest`, `/send`) по персонам и
  камерам за 24 ч / 7 дней + кнопки в «Записях».
- **M26.9** Фильтр событий по нескольким `labels` и пресеты фильтров в SQLite.
- **M26.10** График активности камер за 24 ч на странице «Система».

### Качество
- Исправлены нестабильные параллельные тесты (`strazh-motion`, `strazh-detect`)
  за счёт атомарных имён временных файлов.


## [0.8.1] — 2026-12-27

### Исправления
- `/api/version/assets` добавлен в публичный whitelist `auth_middleware`
  (как и `/api/version`), чтобы проверка версии ассетов работала при
  включённой аутентификации.


## [0.8.0] — 2026-12-27

### Безопасность и CI (P2, M25.17–M25.20)
- **M25.17** Долокализованы подписи motion tuner / event modal / камер,
  `aria-live` для статусов, `:focus-visible`, удалены inline `onclick`,
  расширен `ui/i18n.test.js` (проверка used/unused ключей RU/EN).
- **M25.18** Интерактивные Playwright-сценарии (EN/RU, webhooks, classes,
  multiview, purge), реальный coverage-отчёт `cargo llvm-cov` (артефакт
  `lcov.info`), `audit-check` (advisory: 10 известных upstream-уязвимостей в транзитивных зависимостях не блокируют релиз), `shellcheck`.
- **M25.19** `scripts/sync-asset-version.sh`: авто-sync `?v=` в `ui/index.html`
  и `ui/sw.js` + `CACHE` из `CARGO_PKG_VERSION`; `check-docs.sh` проверяет
  версии ассетов, единый Rust toolchain 1.96 и отсутствие git-тега при
  `CHECK_RELEASE_TAG=1`; CI проверяет синхронизацию ассетов.
- **M25.20** Security headers (CSP, `X-Content-Type-Options`,
  `X-Frame-Options`, `Referrer-Policy`, `Permissions-Policy`),
  `DefaultBodyLimit` 16 МиБ, `sanitize_camera` против `.`/`..`,
  скрытие admin-кнопок и вкладок для роли `viewer`.

### Деплой и документация
- `scripts/redeploy_strazh.sh` синхронизирован с продом:
  `STRAZH_CACHE_DIR=/media/frigate/strazh/cache`, `--tmpfs /tmp ... size=256m`.
- Актуализированы README (RU/EN), `docs/69-release.md`, `TODO.md`,
  `docs/60-frigate-parity.md`: удалены закрытые пункты P2, добавлен этап M27.


## [0.7.1] — 2026-12-27

### Исправления
- Превью-кадры перенесены из tmpfs `/tmp/cache` на диск
  `/media/frigate/strazh/cache` (`docker/entrypoint.sh`, `redeploy_strazh.sh`):
  tmpfs 512 МБ заполнялся кадрами 31 камеры → `ENOSPC` → `/api/<cam>/latest.jpg`
  отдавал 0 байт и изображение исчезало в UI.
- Очистка старых превью чаще: раз в 10 минут вместо часа.

## [0.7.0] — 2026-12-27

### Производительность и надёжность (P1, M25.11–M25.15)
- **M25.11** Единый источник «включённых камер» (`enabled_record_cameras`)
  и один проход `fs::metadata` в `archive_daily_estimate`.
- **M25.12** Generation token в `route()`/`render*()`, очистка observers,
  повторная привязка delegated handler'ов после `renderGroupSections()`.
- **M25.13** Redaction инлайн-кредов в URL (`rtsp://user:pass@`, `?token=`)
  и расширенный список секретных ключей в `/api/config`.
- **M25.14** O(1) `SessionStore`, очистка/кап `attempts`, PBKDF2 310k.
- **M25.15** Дельта-watcher конфига (сравнение с последним применённым
  конфигом), CAS для `camera_restart_requests`, предупреждение об удалённых
  камерах.

### Документация и план
- Обновлены TODO (удалены закрытые P0/P1, добавлен этап M26 с 14 пунктами),
  README и docs/60-frigate-parity.md.

## [0.6.1] — 2026-12-27

### Исправления
- `load_effective_config()` читает канонический конфиг SQLite даже без
  `--config` (необходимо для read-only контейнера без YAML-монта, ADR-0017);
  `db_path` инициализируется до загрузки конфига в `run()`.
- `redeploy_strazh.sh`: убран `--pids-limit 512` (не хватало 43 камерам с
  FFmpeg-потоками), бэкап и stop/rm tolerate отсутствие контейнера.
- `check-ci-green.sh`: проверяет `ci` и `ui-smoke` именно для HEAD SHA через
  API с fallback на публичную страницу Actions.

## [0.6.0] — 2026-12-27

### Безопасность и корректность (P0, M25.3–M25.8)
- **M25.3** Дефолтный бинд `127.0.0.1:5000`; публичный `0.0.0.0` требует
  настроенного auth или `STRAZH_ALLOW_INSECURE=1`; `config.example.yml`
  включает auth с `password: !env STRAZH_ADMIN_PASSWORD`.
- **M25.4** Env-секреты (`STRAZH_ADMIN_PASSWORD`, `STRAZH_ADMIN_USER`,
  `STRAZH_MQTT_PASSWORD`, `STRAZH_TELEGRAM_TOKEN`) больше не попадают в
  канонический JSON/SQLite: `to_canonical_json_string()` подставляет `!env VAR`.
- **M25.5** `STRAZH_TRUSTED_PROXIES` проверяется против реального peer IP из
  `ConnectInfo` с поддержкой IP/CIDR (`ipnet`); подмена XFF больше не обходит
  rate limit.
- **M25.6** Rate limit 30/5 мин на 401 при Basic/Bearer-авторизации;
  Basic проверяется через `verify_user()` (PBKDF2 из `users` + конфиг fallback).
- **M25.7** Дополнительные `detect`-входы (`detect_inputs`) декодируются в
  I420 и передаются в общий pipeline с hwaccel и остановкой по STOP.
- **M25.8** Прод-реdeploy: удалён `docker.sock`, включён
  `STRAZH_RESTART_ENABLED=0`, добавлены `--read-only`, `--user 1000:1000`,
  `no-new-privileges`, `pids-limit`, `memory`, `tmpfs`.

### Процесс релиза
- Введено обязательное правило: **перед проставлением тега `vX.Y.Z` `ci` и
  `ui-smoke` должны быть зелёными**; добавлен гейт `scripts/check-ci-green.sh`.

## [0.5.2] — 2026-12-26

### Исправления CI и безопасности (M25.1, M25.2, M25.9, M25.10, M25.16)
- `ui-smoke`: убран `EXIT`-trap, убивавший сервер между шагами CI; закреплён
  `@playwright/test@1.49.1`; `ci` и `ui-smoke` зелёные.
- `GET /api/settings/webhooks` маскирует секрет (`********`), PUT с плейсхолдером
  сохраняет прежнее значение; hot-apply синхронизируется при всех reload'ах конфига.
- `POST /api/persons/:id/train`: санитизация `person.name` (path traversal),
  валидация `box_norm` в `event_crop_handler`, allowlist путей `/api/live/:camera/*path`,
  `is_finite()` в `parse_purge_time`, `csrf_token` в `/api/auth/session`.
- Basic-авторизация проверяется через `verify_user()` (PBKDF2 из `users` +
  конфиг как fallback), что позволяет отзывать пароль сменой в UI.
- `/api/stats`: кэш оценки архива на 60 с; семафор FFmpeg расширен на
  `clip_handler`/`event_clip_handler`.
- UI: последние 4 RU-строки и оценка архива локализованы, удалены 3 мёртвых
  ключа i18n, включена WS-инвалидация с backoff, `safeUrl`, guard'ы и cleanup
  hover-видео, фикс двойного commit при переименовании.
- `publish.yml`: запрещена публикация `:latest` из не-теговых ref.

## [0.5.1] — 2026-12-26

### Исправления CI
- Устранены ошибки публикации и smoke-теста: `RUST_VERSION=1.96` в Dockerfile,
  `shellcheck` в CI, совместимый `check-docs.sh`, убран `console.error`-listener
  из `ui-smoke` (он ловил ожидаемый 403 при проверке CSRF).

## [0.5.0] — 2026-12-25

### Производительность и архитектура (M24)
- **M24.1** `/api/cameras`: один `spawn_blocking` + батч `last_segment_times()`
  вместо 46+ синхронных SQL-запросов на tokio-воркере.
- **M24.2** Watcher конфига перезапускает только изменившиеся камеры (дельта),
  `camera_restart_requests` потребляется атомарно одним владельцем.
- **M24.3** Семафор на 4 FFmpeg-задачи API, лимит 32 MiB на body live proxy,
  кэш кадров 3 с для всех камер.
- **M24.4** `IntersectionObserver` для превью и инвалидация через `/ws`.
- **M24.5** Единый поток рендера birdseye 1 Гц вместо рендера каждой камерой.

### Безопасность и надёжность (M24)
- **M24.6** Убраны `expect()`/`panic!` в production (`session.rs`, `frame.rs`,
  `library.rs`, `sidecar.rs`, runner).
- **M24.7** CSRF-защита для мутаций с Basic-авторизацией, доверенный список
  `STRAZH_TRUSTED_PROXIES` для `X-Forwarded-For`.
- **M24.8** `redeploy_strazh.sh` приведён к ADR-0017 (без rw-монта YAML,
  `docker.sock:ro`, бэкап БД без `|| true`).
- **M24.9** `SQLITE_BUSY`/`SQLITE_LOCKED` → 503 вместо 500.

### UI, тесты, CI и docs (M24)
- **M24.10** Удалены мёртвые ключи i18n, локализованы заголовки в `index.html`.
- **M24.11** Устойчивая установка SW (`Promise.allSettled`), уведомление об
  обновлении интерфейса.
- **M24.12** Focus trap / Escape / возврат фокуса в модалках, скролл таблиц.
- **M24.13** Hover-превью клипа в карточке события.
- **M24.14–M24.16** Тесты runner, API handlers, `node --check`, unit-тесты
  `i18n.js`, интерактивные Playwright-сценарии, cleanup фонового процесса.
- **M24.17–M24.20** Тесты с фичами, `cargo audit`, `shellcheck`, расширенный
  `check-docs.sh`, пример `webhooks` в config.example.yml, удалён basicAuth
  middleware из k8s-шаблона.

## [0.4.53] — 2026-12-25

### Добавлено (M22)
- **M22.1** Словарь классов (`GET/PUT /api/classes`), массовая классификация
  (`PATCH /api/events/bulk/classify`), редактор JSON-карты в UI.
- **M22.2** Несколько `detect`-входов на камеру (`FfmpegConfig::detect_inputs`).
- **M22.3** Вырезка объекта по `box_norm`: `GET /api/events/:id/crop.jpg`,
  превью и скачивание в карточке события.
- **M22.4** Обучение персон по фото (`POST /api/persons/:id/train`) и пересчёт
  эмбеддингов (`POST /api/persons/reprocess`), кнопки в «Персонах».
- **M22.5** Настройка webhooks в UI (`GET/PUT /api/settings/webhooks`) с
  hot-apply без рестарта процесса.

## [0.4.52] — 2026-12-25

### Исправления
- Оценка архива в блоке «Хранение архивов» (`/api/settings/retention`)
  использует тот же расчёт по полным дням и активным камерам, что и прогноз
  свободного места на «Система».

## [0.4.51] — 2026-12-25

### Исправления
- Прогноз архива определяет активные камеры по фактическим сегментам в БД,
  а не по устаревшему списку `record_cameras` из env/CLI.

## [0.4.50] — 2026-12-25

### Изменения
- «Система»: прогноз свободного места в днях записи на основе фактического
  объёма архивов включённых камер (полные дни, без текущего), RU/EN.
- `GET /api/stats`: `archive_days_left`, `archive_gib_per_day`,
  `archive_days_counted`, `archive_cameras_counted`; `disk_hours_left` и
  `strazh_disk_hours_left` синхронизируются с этой оценкой.

## [0.4.49] — 2026-12-25

### Исправления
- M23.5: последний непереведённый блок прогноза диска на «Система».

## [0.4.48] — 2026-12-25

### Исправления
- M23.5: полная локализация UI RU/EN — восстановлены шаблонные выражения
  интерполяции в `app.js` (убраны `eval` из `tt()`), исправлены атрибуты
  `title`/`placeholder`/`aria-label` и непереведённые подписи на страницах.
- Cache-busting ассетов (`?v=0.4.48`) и service worker `strazh-shell-v11`,
  чтобы после релиза клиенты не держали старый `app.js`.
- Исправлен селектор в Playwright UI smoke (`#login-screen` state hidden).

## [0.4.47] — 2026-12-25 (не публиковался)

### Примечание
- Промежуточная версия для проверки cache-busting; тег не создавался, образ
  опубликован не был (функции вошли в `0.4.48`).

## [0.4.46] — 2026-12-25

### Исправления
- Финальное исправление `tt()` (eval только при `${...}`) и очистка вызовов
  локализации внутри кавычек; исправлен селектор в Playwright UI smoke.

## [0.4.45] — 2026-12-25

### Исправления
- Очистка вызовов локализации в `app.js` и `tt()` (промежуточный hotfix).

## [0.4.44] — 2026-12-25

### Инфраструктура (M21)
- Non-root пользователь `strazh` (1000:1000), `read_only: true`, `tmpfs`,
  `pids_limit`/`mem_limit`/`no-new-privileges` в compose.
- Healthcheck через `strazh health` вместо `curl` (меньше runtime-слой).
- Интеграционные тесты capture/ffmpeg на синтетическом видео (M21.6).

### Интерфейс (M23)
- Вкладки «Настройки» на странице «Система», мастер первого запуска,
  быстрые фильтры событий и экспорт CSV.
- Индикатор здоровья камер и кнопка перезапуска отдельной камеры
  (`POST /api/cameras/:camera/restart`).
- Прогноз заполнения диска и предупреждение в UI.

### Архитектура и надёжность (M23)
- ADR-0017: канонический runtime-config в SQLite.
- Hot-apply конфига: смена `config.version` перезапускает камерные циклы.
- Выделены модули `face.rs` и `labels.rs` из `strazh.rs`.
- OpenAPI 3.0 (`/api/openapi.json`, `/api/v2/openapi.json`), `/api/v2/status`.
- Prometheus `/metrics`, JSON-логи (`STRAZH_LOG_FORMAT=json`), счётчик
  `SQLITE_BUSY`, автобэкап БД в cron, идемпотентный redeploy, UI smoke CI.

### Добавлено (M20)
- Расширенные метрики capture (`skipped`, `decode_ms`, `queue`, `drops`)
  в `/api/stats` и таблице «Система» (M20.3).
- Исходящие webhooks (`webhooks:` в конфиге, POST JSON с фильтром по
  `labels` и заголовком `X-Strazh-Secret`) для событий (M20.4).
- Отдельный `record`-вход камеры в собственном FFmpeg-процессе (M20.2).
- Экспорт preview-кадров в timelapse MP4 (M20.6).
- Оверрайд `detect_fps` на камеру в motion tuner (M20.7).
- Встроенный аудиоклассификатор `classifier_url: builtin` для
  bark/speech/yell на основе полосовых энергий (M20.13).
- `blur_confidence_filter` для лиц: отказ от размытых кропов по
  дисперсии Лапласиана (M20.9).

### Документация
- Обновлены `docs/60-frigate-parity.md` и `TODO.md` (M0–M20 закрыты,
  новый план M21–M23).

## [0.4.43] — 2026-12-24

### Исправления
- Надёжное заполнение списка камер в форме очистки записей и обновление
  кэша UI (service worker v7).


## [0.4.42] — 2026-12-24

### Исправления
- Список камер в блоке ручной очистки записей на странице «Записи»
  заполняется всеми камерами (была только «Все камеры»).


## [0.4.41] — 2026-12-24

### Добавлено
- Ручная очистка записей (сегментов) за выбранный диапазон дат на странице
  «Записи»: выбор камеры или всех камер, подсчёт объёма и удаление через
  `GET /api/recordings/count` и `POST /api/recordings/purge`.
  События лога не затрагиваются, действие пишется в `auth_log`.


## [0.4.40] — 2026-12-24

### Исправления
- Парсер дат в `/api/events/purge` принимает 4-значный год (`YYYY-MM-DD`).


## [0.4.39] — 2026-12-24

### Добавлено
- Ручная очистка логов (событий) за выбранный диапазон дат на странице
  «Логи»: `POST /api/events/purge`, каскадная очистка review,
  эмбеддингов, связей персон и файлов снапшотов. Записи видео не удаляются.


## [0.4.38] — 2026-12-24

### Исправления
- `/api/auth/login` исключён из CSRF-проверки: устаревший cookie
  `strazh_session` больше не блокирует повторный вход.


## [0.4.37] — 2026-12-24

### Добавлено (M18)
- Пользователи с ролями `admin`/`viewer` в SQLite (PBKDF2-HMAC-SHA256),
  смена пароля и управление пользователями на странице «Система»,
  rate limit на `/api/auth/login`, журнал входа `/api/auth/log`.
- CSRF-токен для cookie-сессии (`X-CSRF-Token`) на все мутирующие запросы.
- `/api/system/restart` — только admin, аудит, отключается через
  `STRAZH_RESTART_ENABLED=0`.

### Добавлено (M19)
- Локализация RU/EN с переключателем в topbar (`ui/i18n.js`).
- Drag&drop вершин масок в motion tuner.
- Добавление камеры через UI (`POST /api/cameras`, канонический конфиг SQLite).
- Единый блок «Запись» на странице камеры со статусом сегментов
  (`last_segment_age_seconds` в `/api/cameras`).
- Экспорт/импорт пользовательских настроек JSON
  (`GET /api/settings/export`, `POST /api/settings/import`).

## [0.4.36] — 2026-12-24

### Исправления
- `docker/entrypoint.sh`: флаг `--config` больше не дублируется при старте
  (регрессия 0.4.35).


## [0.4.35] — 2026-12-24

### Изменения
- Страница «Система»: сортировка таблицы камер по любому столбцу
  (повторный клик меняет направление).
- Блок «Хранение архивов» показывает только камеры с включённой записью
  и поясняет, что для новых камер применяется общий срок «Хранить дней».

### Реализовано (M16, M17)
- Онлайн-бэкап и восстановление `strazh.db` (`strazh db backup/restore`,
  `scripts/backup-db.sh`, docs/76), версионируемые миграции SQLite и
  `busy_timeout`, чтение `camera_groups`/`group` из YAML, индикатор
  «нет кадра» и время последнего кадра.
- Канонический конфиг в SQLite (`strazh config import`, `/api/config/canonical`),
  опциональный `--config`, секреты через `!env` и `STRAZH_*`, watcher
  `config.version` в раннере.

## [0.4.34] — 2026-12-23

### Исправления
- `GET /api/cameras` теперь возвращает `record_enabled` с учётом списка
  `/api/settings/record-cameras` и `record_disabled`: бейдж `record` на странице
  камеры совпадает с реальной записью на диск.
- На странице «Система» в блоке «Настройки записи на диск» каждая камера
  показывает статус `запись`/`нет записи`; сохранение синхронизирует
  `record-cameras` и `record_disabled`. Кнопка «Включить запись» на странице
  камеры также добавляет камеру в список записи.


## [0.4.33] — 2026-12-23

### Исправления
- `GET/PUT /api/settings/camera-names` отдаёт поле `all` с эффективными
  именами всех настроенных камер (включая удалённые). На странице «Система»
  списки записи и хранения архивов теперь показывают «Название (код)»
  для всех 57 камер.


## [0.4.32] — 2026-12-23

### Изменения
- На странице «Система» камеры отображаются как «Название (код)»
  в таблице статистики, выборе записи и настройках хранения архивов.


## [0.4.31] — 2026-12-23

### Исправления
- Убран заголовок `WWW-Authenticate: Basic` из ответов 401: браузеры больше
  не показывают системное окно Basic-авторизации вместо формы входа.
  SPA при получении 401 открывает форму логина.


## [0.4.30] — 2026-12-23

### Исправления
- Статические ресурсы UI (`/assets/`, `/sw.js`, `/manifest.webmanifest`)
  отдаются без авторизации, чтобы форма входа загружалась до логина.
  Все API, кроме `/*api/version`, `/*api/auth/session` и `/*api/auth/login`,
  остаются защищёнными.


## [0.4.29] — 2026-12-23

### Добавлено
- Вместо браузерного Basic-окна — форма входа на странице с полями «Логин»
  и «Пароль», cookie-сессией (HttpOnly, SameSite=Lax, 12 ч) и кнопкой «Выйти».
  API: `POST /api/auth/login`, `POST /api/auth/logout`, `GET /api/auth/session`.
  Basic/Bearer и публичные healthcheck-эндпоинты сохранены для совместимости.


## [0.4.28] — 2026-12-23

### Исправления
- Назначение камеры в группу больше не возвращает 400: `orderedGroupNames()`
  всегда читает текущий список групп, а не закешированную пустую функцию.


## [0.4.27] — 2026-12-23

### Исправления
- Сохранение после перетаскивания групп больше не возвращает 400:
  панель групп перерисовывается без потери текущего порядка, а порядок групп
  берётся из актуального DOM.


## [0.4.26] — 2026-12-23

### Добавлено
- Порядок групп камер можно менять перетаскиванием в режиме редактирования:
  за заголовки секций на странице «Камеры» или за элементы в панели групп.
  Порядок сохраняется в `/api/settings/camera-groups` и применяется при
  отображении (вместо сортировки по алфавиту).


## [0.4.25] — 2026-12-23

### Добавлено
- Заглушка «Нет изображения с камеры» (`/assets/no-signal.svg`) для всех
  мест вывода изображений и видео камер: превью на дашборде, кадр по запросу,
  страница камеры и редактор масок, birdseye, события, персоны, мультивью,
  плеер записей. При ошибке загрузки изображение подменяется заглушкой,
  для видео используется `poster`.


## [0.4.24] — 2026-12-23

### Добавлено
- Группы камер: `GET/PUT /api/settings/camera-groups` (список групп и
  соответствие камера → группа в SQLite). На странице «Камеры» в режиме
  редактирования можно создавать/удалять группы и выбирать группу для каждой
  камеры; включённые камеры отображаются отдельными секциями по группам,
  камеры без группы — в секции «Без группы».


## [0.4.23] — 2026-12-23

### Исправления
- Сохранение порядка камер: `orderedNames()` теперь включает карточки выключенных
  камер из отдельного блока, а не только видимые и отсутствующие в DOM.


## [0.4.22] — 2026-12-22

### Исправления
- Сохранение порядка камер в UI больше не возвращает 400: `GET /api/settings/camera-order`
  отдаёт список всех настроенных камер в поле `all` (включая выключенные и удалённые),
  а UI дополняет им порядок видимых карточек перед `PUT`.

## [0.4.7] — 2026-12-21

### Безопасность и исправления (аудит, релиз 0.4.6–0.4.7)
- `/api/config` теперь вырезает секреты (пароли/токены) из YAML.
- Исправлен редактор конфига в UI: путь конфига передаётся в обычный runner.
- HTTP Range `bytes=-n` теперь отдаёт последние n байт (RFC 7233).
- Watchdog не убивает чужой процесс при переиспользовании PID.
- Конфиг-запись сериализуется мьютексом, уникальные backup/temp имена.
- Удаление события каскадно чистит review и эмбеддинги.
- Constant-time сравнение учётных данных в auth.

### Производительность
- Log/persons API: один SQL-запрос вместо N×M / N+1.
- `embed_text` и sidecar-ответы: spawn_blocking и лимит 1 MiB.
- Параметр `height` для ffmpeg ограничен; ffmpeg-процессы имеют таймаут.
- Инициализация схемы БД защищена от гонки concurrent open.

### Добавлено
- Кнопка «Перезапустить Strazh» на странице «Система»: `POST /api/system/restart`
  через Docker Engine API (opt-in, `STRAZH_RESTART_SOCK`), позволяет применять
  включение/выключение камер, записи и распознавания без SSH.
- M14.9: выключение/включение и удаление камер в режиме редактирования;
  выключенные показываются отдельным блоком, состояние в SQLite, Runner
  пропускает отключённые/удалённые камеры.
- M14.8: редактирование камер на вкладке «Камеры» — drag&drop и переименование
  в одном режиме по кнопке «Редактировать камеры», сохранение через
  `/api/settings/camera-order` и `/api/settings/camera-names`.
  Кнопка темы и версия прижаты к правому краю хедера.
- M14.7: галерея персон — крупная обложка, фильтр known/unknown и по числу
  силуэтов, массовое подтверждение/удаление выбранных персон.
- M14.3: PWA — web manifest и service worker с офлайн-оболочкой UI
  (API и медиа всегда live), установка как standalone-приложения.
- M14.4: переключатель светлой/тёмной темы в topbar, выбор сохраняется
  в localStorage; переменные светлой темы и адаптация текстовых панелей.
- M13.5: Telegram-уведомления о персоне включают GenAI-описание события
  из `data.genai` (HTML-экранирование, graceful fallback без описания).
- M13.6: конфиг-редактор — `PUT /api/config` валидирует YAML, пишет бэкап
  `<config>.bak-<ts>` и сохраняет atomically; textarea на странице «Система».
  Изменения применяются после перезапуска.
- M13.4: транскрипция аудио — `transcription:` HTTP-сайдкар (Whisper/
  sherpa-onnx), PCM завершённого аудиособытия → `events.data.transcript`,
  отображение в UI и индексация текста в семантическом поиске (docs/73).
- M13.1: встроенная аутентификация API — `auth:` (basic auth и Bearer-токен),
  по умолчанию выключена. Тесты: disabled/basic/token/wrong-password.
- M13.2: HTTP Range для `clip.mp4` (206/416, `Accept-Ranges`, `Content-Range`);
  аудио сохраняется при remuxe `-c copy`, если есть в сегментах.
- M13.9: страница «Мультивью» — до 9 камер одновременно (Live или архив за
  период), синхронное play/pause/seek, ZIP-скачивание клипов
  (`GET /api/vod/download`), docs/71.
- Индивидуальный срок хранения архива по камерам: API
  `GET/PUT /api/settings/retention/cameras`, поля в UI «Хранение архивов»,
  clean-up учитывает переопределения (пусто = общий срок).
- M13.3: Birdseye — мозаика кадров всех камер (1 fps), API
  `/api/birdseye/latest.jpg` и `/api/birdseye/info`, панель на дашборде с
  переключателем и автообновлением (`--birdseye-dir`, `STRAZH_BIRDSEYE_DIR`).
- Хранение архивов в UI: срок хранения (дни) и оценка размера архива
  за день по выбранным камерам, `GET/PUT /api/settings/retention`, приоритет
  над env, clean-up раз в час с учётом days/max_bytes.
- Настройки записи в UI: выбор камер для записи на странице «Система»,
  API `GET/PUT /api/settings/record-cameras` (приоритет над env, применяется
  при перезапуске камер).
- Системная страница: CPU/RAM/диск с архивами в `/api/stats.system`,
  обновляется только блок «Ресурсы хоста» каждые 5 с — поля настроек больше
  не сбрасываются при автообновлении. Добавлен разбор потребления по контейнерам
  (CPU/RAM из cgroup хоста, имена из `config.v2.json`); требует read-only
  монтов `/sys/fs/cgroup` и `/var/lib/docker/containers`.
- Запись только по выбранным камерам: `--record-camera` / `STRAZH_RECORD_CAMERAS`
  (пусто — все). Позволяет избежать аномального расхода диска на motion-камерах.

## [0.2.1] — 2026-12-19

- Multiarch-образы (linux/amd64 + linux/arm64) публикуются автоматически по
  каждому тегу `v*` в GHCR (`ghcr.io/serjsivkov/strazh`) и Docker Hub
  (`serjsivkov/strazh`). Нативные сборки через `ubuntu-24.04-arm`.
  Секреты Docker Hub передаются через GitHub Actions Secrets.

## [0.2.0] — 2026-12-19

Первый публичный релиз на GitHub/GHCR: весь M11 (LPR, аудио, GenAI,
семантический поиск, motion tuner), FaceNet вместо ArcFace, обновлённые README
и инструкции по запуску готового образа.

### Исправлено
- Фото персон открываются в модалке события (как на странице камеры), а не
  в новой вкладке; карточки событий показывают снапшот целиком (`contain`);
  подсказка для поля `model:value`. Обновлённый UI задеплоен на
  https://strazh.example.com/ 2026-12-19.

### Изменено
- Прод переключён с ArcFace R50 (512-d, 167 МБ) на FaceNet small ONNX
  (128-d, 88 МБ): latency эмбеддинга 2431 мс → 343 мс (**7.1×**) при том же
  качестве разделения лиц (docs/48). Изменены только env образа, код уже
  поддерживал `EmbeddingSpec::facenet()`.

### Добавлено
- M11.5: motion tuner — ползунки threshold/contour_area/frame_height/frame_alpha
  и редактор масок (полигоны) на странице камеры; оверрайды хранятся в SQLite
  (`motion_config`), API `GET/PATCH/DELETE /api/cameras/{cam}/motion`, применяются
  при старте камеры.
- M11.7: семантический поиск — `semantic_search:` HTTP-сайдкар для эмбеддингов,
  таблица `event_embeddings` в SQLite, `GET /api/events/search?q=...` с косинусным
  ранжированием, строка поиска и бейдж similarity на странице «События».
- M11.6: кластеризация LPR по кадрам события (лучший/наиболее частый номер),
  фильтр `lpr.format` regex, аудио-классификация через `audio.classifier_url`
  (HTTP-сайдкар), GenAI-обогащение через `genai.url` (описание в `data.genai`).
- LPR, этап 2 (ADR-0015): `strazh-lpr` — инференс YOLOv9 детектора номеров +
  PaddleOCR recognition (ORT load-dynamic), `lpr:` параметры Frigate
  (`min_area`, `detection_threshold`, `recognition_threshold`, `known_plates`,
  `match_distance`), подключение к events при детекции машин → `recognized_license_plate`
  и `sub_label` для известных номеров. Модели скачиваются в `/models/lpr` (не в git).
- Аудиодетекция, этап 1 (ADR-0016): crate `strazh-audio`, FFmpeg PCM (16 кГц,
  s16le), RMS/dBFS и gating по громкости, `audio:` конфиг (глобальный и
  per-camera), events `sound` в Events/MQTT/WS/UI с полями rms/dbfs. Классы
  (bark/speech) — после появления ONNX-совместимой модели.
- LPR, этап 1 (ADR-0015): конфиг `lpr:`, колонка `recognized_license_plate`
  в events, поле в Events API/MQTT/UI, `PATCH /api/events/{id}/plate` и фильтр
  `GET /api/events?plate=...`. Инференс (детектор+OCR) — после появления моделей.
- Custom classification: атрибуты событий через `PATCH /api/events/{id}/attributes`.
- Галерея фото персон и пояснение группировки по силуэту.
- Telegram-уведомления по выбранным персонам (ADR-0014, `telegram:` + `STRAZH_TELEGRAM_TOKEN`).
- Текстовый лог обнаружений (`/api/log`, `/#/log`): кто/камера/время,
  фильтры по персоне и камере кликом по строке.
- Review status (`PATCH /api/events/{id}/review`) и таймлайн (`GET /api/timeline`).
- Per-camera detector selection (`camera.detect.detector`, ADR-0013).
- Person identity: автосоздание персон для неизвестных лиц, слияние
  событий по эмбеддингу, подтверждение/переименование, ручное
  добавление/удаление событий, отдельный раздел «Персоны» в UI (ADR-0012).
- Массовые операции над событиями: `PATCH /api/events/bulk/false_positive`,
  `POST /api/events/bulk/delete`; чекбоксы и панель действий в UI.
- Пагинация событий (`limit`/`offset`) на страницах «События» и камеры.
- Фильтр событий по периоду: 24 часа / 7 дней / 30 дней / свой диапазон
  (поля «с» и «по”); параметры `after`/`before` применяются и к списку,
  и к сводке.
- `/api/events/summary` — сводка по дням и лейблам.
- Иконка Strazh (favicon) во вкладке браузера и в шапке.
- Защита от пустых сегментов записи (копирование только завершённых).

## [0.1.0] — 2026-12-18

Первая публичная версия: ядро NVR на Rust, совместимое с конфигом и
раскладкой записей Frigate.

### Добавлено

**Захват и детекция**
- FFmpeg-захват: режимы `full` / `keyframe` (`-skip_frame nokey`),
  supervisor с backoff и watchdog, hwaccel (VAAPI/QSV/NVDEC/VideoToolbox).
- Motion: downscale, SIMD diff/threshold/dilation, маски, калибровка,
  lightning guard, debug dump (PGM+JSON).
- Детекция: регионы Frigate с 8×8 grid (фикс удвоения размера из 0.19),
  tensor prep YUV→RGB, NMS/фильтры, бэкенды tract, ONNX Runtime
  (load-dynamic), OpenVINO, sidecar для Coral/Hailo/DeepX.
- Отдельная частота инференса `detect.detect_fps` (capture остаётся 5 fps).

**Трекинг и события**
- IOU-трекер + velocity prediction, стационарные объекты, зоны,
  inertia/loitering.
- Жизненный цикл событий, merge window, JPEG-снапшоты, MQTT
  (`strazh/...`, настраиваемый `topic_prefix`).
- SQLite-индекс событий, удаление одного и нескольких событий.

**Запись и воспроизведение**
- Сегменты в раскладке Frigate, SQLite-индекс, retention/disk guard.
- clip.mp4, VOD/HLS (hls.js), preview-кадры 1 fps.
- Массовая отметка «ложное» и массовое удаление.

**API и интерфейс**
- axum: version/config/stats, cameras, recordings summary/snapshot,
  preview, events, VOD, WebSocket `/ws`.
- SPA без сборщика: камеры, события, записи, система; тёмная тема,
  live через go2rtc/HLS.

**Инфраструктура**
- Docker-образ (Rust + OpenVINO + ONNX Runtime + ffmpeg), compose.
- HTTPS через k3s Traefik + Let's Encrypt, basic auth.
- CI: fmt/clippy/test; ADR в `architecture/`, документация в `docs/`.
- Двуязычный README: `README.md` (RU, по умолчанию), `README.en.md` (EN).

### Изменено
- MQTT-префикс по умолчанию — `strazh` (для совместимости с Frigate
  достаточно `topic_prefix: frigate`).
- Проект переименован из `nvr-core` в **Strazh**; каталог —
  `<project-root>`.

### Производительность (тестовый хост, 6 vCPU)
- 3 motion-only камеры: 100.6% → 19.2% CPU (**5.24× меньше**).
- Motion 180p: 3.1 → 1.5 мс/кадр (**~2× быстрее**).
- 4 detect-камеры: 187% → 80% CPU с `detect_fps: 2` (**2.3× меньше**).
- Лица: ArcFace R50 ~4.1 с против FaceNet small ~0.65 с — ограничение,
  зафиксированное в `docs/48-face-bench.md`.

[Unreleased]: https://github.com/serjsivkov/strazh/compare/v0.7.1...HEAD
[0.7.1]: https://github.com/serjsivkov/strazh/releases/tag/v0.7.1
[0.7.0]: https://github.com/serjsivkov/strazh/releases/tag/v0.7.0
[0.6.1]: https://github.com/serjsivkov/strazh/releases/tag/v0.6.1
[0.6.0]: https://github.com/serjsivkov/strazh/releases/tag/v0.6.0
[0.5.2]: https://github.com/serjsivkov/strazh/releases/tag/v0.5.2
[0.5.1]: https://github.com/serjsivkov/strazh/releases/tag/v0.5.1
[0.5.0]: https://github.com/serjsivkov/strazh/releases/tag/v0.5.0
[0.4.53]: https://github.com/serjsivkov/strazh/releases/tag/v0.4.53
[0.4.52]: https://github.com/serjsivkov/strazh/releases/tag/v0.4.52
[0.4.51]: https://github.com/serjsivkov/strazh/releases/tag/v0.4.51
[0.4.50]: https://github.com/serjsivkov/strazh/releases/tag/v0.4.50
[0.4.49]: https://github.com/serjsivkov/strazh/releases/tag/v0.4.49
[0.4.48]: https://github.com/serjsivkov/strazh/releases/tag/v0.4.48
[0.4.46]: https://github.com/serjsivkov/strazh/releases/tag/v0.4.46
[0.4.45]: https://github.com/serjsivkov/strazh/releases/tag/v0.4.45
[0.4.44]: https://github.com/serjsivkov/strazh/releases/tag/v0.4.44
[0.4.43]: https://github.com/serjsivkov/strazh/releases/tag/v0.4.43
[0.4.7]: https://github.com/serjsivkov/strazh/releases/tag/v0.4.7
[0.2.1]: https://github.com/serjsivkov/strazh/releases/tag/v0.2.1
[0.2.0]: https://github.com/serjsivkov/strazh/releases/tag/v0.2.0
[0.1.0]: https://github.com/serjsivkov/strazh/releases/tag/v0.1.0
