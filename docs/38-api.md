# 38. HTTP API (M7.1)

Axum-сервер с первыми маршрутами, совместимыми с Frigate.

## Запуск

Только API:

```bash
strazh serve --config /etc/strazh/config.yml --addr 0.0.0.0:5000
```

Вместе с захватом/детекцией:

```bash
strazh run --config /etc/strazh/config.yml \
  --api-addr 127.0.0.1:5000 \
  --record-dir /tmp/strazh-cache \
  --recordings-dir /media/frigate/recordings
```

Сервер поднимается в отдельном потоке со своим tokio-runtime; `Stats`
разделяется с потоками камер через `Arc`.

## Маршруты

| Маршрут | Ответ |
| --- | --- |
| `GET /api/version` | `{"service":"strazh","version":"0.9.0"}` |
| `GET /api/config` | исходный YAML, `text/yaml; charset=utf-8` |
| `PUT /api/config` | сохранить YAML (валидация + бэкап, M13.6) |
| `GET /api/stats` | счётчики по камерам + uptime |

### Редактирование конфига (M13.6)

`PUT /api/config` принимает `text/yaml` в теле запроса. Сервер:

1. Проверяет YAML через `NvrConfig::from_yaml_str` (невалидный → `400`,
   файл не меняется).
2. Делает бэкап текущего файла как `<config>.yaml.bak-<unix-ts>`.
3. Пишет новый файл atomically (`.yaml.tmp` → rename).

Ответ:

```json
{"success":true,"message":"config saved; restart Strazh to apply","backup":"/config/config.yml.bak-176..."}
```

Работающий процесс продолжает использовать загруженный при старте конфиг —
для применения изменений нужен перезапуск. В UI редактор доступен на странице
«Система». Файл конфига должен быть смонтирован в контейнер **read-write**
(в проде монт `/config/config.yml` изменён с `:ro` на `:rw`).

`/api/stats`:

```json
{
  "service": "strazh",
  "version": "0.7.1",
  "uptime_seconds": 123.4,
  "cameras": {
    "gcom_00000040": {
      "frames": 640,
      "detections": 12,
      "tracks": 9,
      "events": 2,
      "snapshots": 2,
      "preview_frames": 64,
      "last_frame_time": 1764890000.0
    }
  }
}
```

Счётчики обновляются в hot-path без блокировок на кадр: один `Mutex` на
камеру-мапу, критическая секция — несколько инкрементов.

## Устройство

`crates/strazh-api`:

```rust
ApiState {
    config: Arc<NvrConfig>,
    config_yaml: Arc<String>,
    stats: Arc<Stats>,
    db_path: Option<PathBuf>,
    preview_dir: Option<PathBuf>,
    snapshot_dir: Option<PathBuf>,
}

router(state) -> Router
serve(state, SocketAddr).await
serve_blocking(state, SocketAddr)
```

`ApiState` уже содержит пути к БД, preview и snapshots — следующие пункты
M7.2–M7.6 добавляют маршруты без изменения CLI.

## Тесты

4 теста через `tower::ServiceExt::oneshot` (без сети): version, config
(заголовок и тело), stats (счётчики), 404.

## Ограничения

- Auth реализован: форма входа + cookie-сессия (`X-CSRF-Token` на мутации),
  `Authorization: Bearer`, HTTP Basic; пользователи с ролями `admin`/`viewer`,
  PBKDF2, rate limit, `auth_log`. TLS terminating на reverse proxy (docs/58).
  Публичный API: `/api/openapi.json`, `/api/v2/openapi.json`, `/api/v2/status`,
  Prometheus `/metrics` (публичный по умолчанию, `STRAZH_METRICS_AUTH=1`
  требует auth) и `/api/status/metrics` (всегда под auth, M26.3).
- `/api/stats` — упрощённая схема, не полный Frigate (`cpu_usages`,
  `service`, `detectors`).
- `run` не перезапускает API-поток при ошибке bind — ошибка только в логе.
- Изменения канонического конфига в SQLite применяются к камерным циклам
  без рестарта процесса (M23.7); добавление/удаление камер требует рестарта.

## Ссылки

- `crates/strazh-api/src/lib.rs`.
- `docs/06-api-compat.md`.


## Telegram-уведомления

`telegram.persons` — список имён персон, при распознавании которых бот шлёт
сообщение с камерой, временем и ссылкой на снапшот. Токен задаётся только
через `STRAZH_TELEGRAM_TOKEN` (см. `config/config.example.yml`,
`architecture/adr-0014-telegram-notifications.md`).
