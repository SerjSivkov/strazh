# ADR-0017: Канонический runtime-config в SQLite

Дата: 2026-12-25
Статус: принят (реализован в M17, закрепляется как единственный источник правды)

## Контекст

Изначально Strazh читал Frigate-совместимый `config.yml` при каждом старте,
а пользовательские правки из UI сохранял в SQLite (`settings`: `camera_names`,
`camera_groups`, `camera_order`, `camera_state`, `record_cameras`, `retention`,
`retention_cameras`, `motion_config`). Возникли два независимых источника правды:

- реальный инцидент: 21 расхождение `friendly_name` между YAML и SQLite;
- поля `camera_groups`/`group` были добавлены в YAML вручную, но Rust их не
  читал (молча отбрасывались `#[serde(default)]`);
- каждое изменение камеры требовало синхронизации двух мест и перезапуска.

К 0.4.38 в БД появилась таблица `config (id=1, version, json, updated_at)`,
команда `strazh config import`, API `/api/config/canonical` и UI «Добавить камеру».

## Решение

1. **Канонический конфиг** — версионированный JSON строки `NvrConfig` в
   таблице `config` SQLite (`strazh.db`). Каждая успешная запись увеличивает
   `version` в одной транзакции.
2. **YAML** остаётся только адаптером импорта/экспорта:
   `strazh config import --config <yml> --db <db>` для первичного переноса
   и `GET /api/config` (redacted) для совместимости со скриптами.
3. `--config` для `run`/`serve` **опционален**: если в БД есть `config`,
   раннер берёт его; иначе — YAML (обратная совместимость), иначе fail-fast.
4. **Секреты** (`auth.password`, `mqtt.password`, `telegram.bot_token`)
   переопределяются из env (`STRAZH_ADMIN_PASSWORD`, `STRAZH_MQTT_PASSWORD`,
   `STRAZH_TELEGRAM_TOKEN`) или `!env VAR` в YAML и **не записываются** в
   канонический JSON при импорте из env.
5. **API-кэш** `ApiState.config` — `Arc<RwLock<Arc<NvrConfig>>>`, обновляется
   middleware после каждого успешного `PUT/PATCH /api/settings/*` и
   `/api/config/canonical`. Rаннер отслеживает `config.version` (M17.5).

## Последствия

**Плюсы:**
- один авторитетный источник правды; дрейф конфига невозможен;
- добавление/удаление камер, групп, имён и прав выполняется атомарно в БД;
- резервная копия БД (`strazh db backup`) сохраняет всю конфигурацию вместе
  с событиями и индексом записей;
- отказ от bind-монта `config.yml` упрощает non-root/read-only контейнер (M21.1).

**Минусы / риски:**
- секреты в БД при импорте из YAML → требуются env-оверрайды и права `600`
  на файл БД (или отдельный механизм секретов в будущем);
- потеря БД = потеря конфигурации → обязателен ежедневный автобэкап (M23.11);
- реализован hot-apply только для API-кэша и запускаемых камерных циклов;
  полный hot-reload без рестарта процесса — M23.7.

## Альтернативы

- **Оставить YAML + оверрайды (_status quo_):** отклонено из-за дрейфа и
  растущего числа оверрайдов (9 ключей).
- **Нормализовать 17 секций в отдельные SQL-таблицы:** отклонено — 150 полей,
  `serde_yaml::Value` для `detectors`/`zones`/`go2rtc`, избыточная сложность
  для 43–100 камер.

## Откат

`strazh db restore --backup <backup> --db /media/frigate/strazh/strazh.db`.
При необходимости временно подключить YAML: `-v /opt/strazh/config.yml:/config/config.yml:ro`
(не `:rw` — файл должен оставаться только адаптером импорта).
