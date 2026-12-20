# Потребление ресурсов по контейнерам

Страница «Система» (`#/system`) показывает не только суммарные CPU/RAM/диск,
но и разбор потребления по Docker-контейнерам хоста.

## Источник данных

- CPU: `/sys/fs/cgroup/cpu,cpuacct/docker/<id>/cpuacct.usage` — накопительное
  время процессора в наносекундах. Процент считается между двумя последова-
  тельными запросами `/api/stats`; 100% = одно полностью загруженное ядро.
- RAM: `/sys/fs/cgroup/memory/docker/<id>/memory.usage_in_bytes` — текущее
  потребление контейнера (RSS + кэш) в МБ.
- Имена контейнеров: `/var/lib/docker/containers/<id>/config.v2.json`,
  поле `Name`.

Данные возвращаются в `system.containers` ответа `/api/stats` в виде массива
`{ name, cpu_percent, ram_mb }`, отсортированного по имени.

## Требования к запуску

изнутри контейнера cgroup'ы соседних контейнеров и Docker socket **не видны**.
Чтобы разбор работал, смонтируйте каталоги хоста только для чтения:

```yaml
volumes:
  - /sys/fs/cgroup:/sys/fs/cgroup:ro
  - /var/lib/docker/containers:/var/lib/docker/containers:ro
```

Для `docker run`:

```bash
-v /sys/fs/cgroup:/sys/fs/cgroup:ro \
-v /var/lib/docker/containers:/var/lib/docker/containers:ro \
```

Docker socket внутри Strazh **не нужен** — доступ к cgroup'ам и конфигурации
контейнеров в режиме read-only достаточно, привилегий не требуется.

## Поведение без монтов

Если cgroup'ы не смонтированы, `system.containers` — пустой массив, а в UI
отображается «Нет данных cgroup хоста». Остальные метрики работают как обычно.

## cgroup v2

На хостах с cgroup v2 пути отличаются (`/sys/fs/cgroup/docker/<id>/...`),
и текущая реализация (cgroup v1) данные не покажет. Поддержка v2 планируется.
