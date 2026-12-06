# 35. Retention и disk guard (M6.3)

Удаление старых записей и ограничение размера.

## Конфиг

```rust
RetentionConfig {
    days: 3,
    max_bytes: None, // опционально
}
```

- `days` — удалять сегменты старше N дней;
- `max_bytes` — если задан, удалять самые старые записи, пока суммарный
  размер файлов не станет ≤ лимита.

## Алгоритм

`cleanup_at(db, config, now)`:

1. `recordings_before(now - days*86400)` — старые строки.
2. Для каждой: удалить файл (если есть), затем строку из БД.
3. Если `max_bytes` задан: пройти все записи от старых к новым, суммируя
   размеры файлов, и удалять, пока сумма > лимита.

Ошибки удаления файла логируются, строка из БД удаляется в любом случае
(иначе индекс будет «вечно старым»).

## Интеграция в runner

```bash
strazh run --config … \
  --record-dir /tmp/strazh-cache \
  --recordings-dir /media/frigate/recordings \
  --retain-days 3
```

- `RecordManager` в фоновом потоке:
  - каждые 5 с переносит/индексирует сегменты;
  - раз в час запускает `cleanup`.
- Лог: `retention cleanup recordings=… bytes=…`.

## Тесты

2 теста:

- удаляет запись старше 1 дня, свежую оставляет;
- `max_bytes=150` при двух файлах по 100 байт удаляет самый старый.

## Ограничения

- Retention глобальный (`--retain-days`), не per-camera; в конфиге
  Frigate дни разные (3/1). Следующий шаг — брать `record.continuous.days`/
  `record.motion.days` из камеры.
- Нет проверки свободного места на диске (только `max_bytes`).
- Нет уведомлений/нотисов о нехватке места.
- Удаляются только файлы из `recordings`; cache чистится ffmpeg.

## Ссылки

- `crates/strazh-record/src/retention.rs`.
- `docs/34-index.md`.
