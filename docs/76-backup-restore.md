# 76. Бэкап и восстановление SQLite (M16.1)

`strazh.db` хранит канонический runtime-config (`config` table, ADR-0017),
индекс записей, события, лица/персоны и **все пользовательские настройки**
(имена, группы, порядок камер, флаги записи/распознавания, retention, маски).
Потеря БД = потеря конфигурации, поэтому бэкап БД обязателен. Копировать файл `strazh.db` на работающем сервисе нельзя:
при `journal_mode=WAL` данные могут быть в `-wal`, и копия окажется
неконсистентной.

## Бэкап (онлайн, без остановки)

```bash
strazh db backup \
  --db /media/frigate/strazh/strazh.db \
  --output /opt/nvr/backups/$(date +%Y%m%d-%H%M)/strazh.db
```

Или через `scripts/backup-db.sh` (в контейнере `STRAZH_DB_PATH` и
`STRAZH_BACKUP_DIR`), держит последние 14 копий. Добавить в cron:

```cron
35 3 * * * /opt/nvr/scripts/backup-db.sh >> /opt/nvr/backups/backup.log 2>&1
```

Команда использует `rusqlite::backup::Backup` (SQLite Online Backup API),
поэтому получает согласованный снимок даже под активной записью.

## Проверка бэкапа

```bash
# целостность
sqlite3 /opt/nvr/backups/.../strazh.db "PRAGMA integrity_check;"
# настройки на месте
sqlite3 /opt/nvr/backups/.../strazh.db "SELECT key FROM settings ORDER BY key;"
```

## Восстановление

1. **Остановить Strazh** (`docker stop strazh`): запись в БД должна прекратиться.
2. Сохранить текущую БД на случай отката: `cp strazh.db strazh.db.pre-restore`.
3. Восстановить:
   ```bash
   strazh db restore \
     --backup /opt/nvr/backups/.../strazh.db \
     --db /media/frigate/strazh/strazh.db
   ```
   Восстановление идёт через временный файл и `rename()`, поэтому не оставляет
   частично записанной БД. Удалить устаревшие `strazh.db-wal` / `strazh.db-shm`
   рядом с целевым файлом, если они остались.
4. Запустить Strazh и проверить `/api/version`, `/api/settings/camera-names`,
   `/api/settings/camera-groups`, `/api/cameras`, `/api/stats`.

## Что бэкапить вместе

- `/opt/strazh/config.yml` (базовый конфиг камер и `auth`, `chmod 600`);
- сертификаты Let's Encrypt (`/opt/strazh/renew_cert.sh`);
- `strazh.db` (этот документ);
- **не** бэкапить `/opt/nvr/media/recordings` (сотни ГБ — восстанавливается
  из архива/переснимается).

## M23.11 — Автобэкап на проде

В cron добавлена задача `35 3 * * * /opt/nvr/scripts/backup-db.sh`.
Скрипт выполняет `docker exec strazh strazh db backup` в смонтированный
каталог `/media/frigate/strazh/backups`, переносит файл в
`/opt/nvr/backups/<YYYYMMDD-HHMM>/strazh.db` и хранит последние 14 снимков.
Проверено на проде 2026-12-25: снимок 122 МБ создан, `PRAGMA integrity_check`
проходит.
