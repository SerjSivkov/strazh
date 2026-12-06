# 13. Runner: capture + motion + record

`strazh run` — первый end-to-end запуск: конфиг → capture → motion →
(опционально) запись сегментов. Детекции, трекинга и API пока нет.

## Команды

```bash
# Проверить конфиг и увидеть план по камерам
strazh validate --config /opt/nvr/config/config.yml

# Запустить все включённые камеры на 60 секунд
strazh run --config /opt/nvr/config/config.yml --duration 60

# Одна камера, запись сегментов, статистика раз в 5 секунд
strazh run --config /opt/nvr/config/config.yml \
  --camera gcom_00000034 \
  --duration 60 \
  --record-dir /tmp/strazh-cache \
  --stats-interval 5

# На сервере внутри контейнера Frigate
docker exec frigate /tmp/strazh run \
  --config /config/config.yml \
  --ffmpeg /usr/lib/ffmpeg/8.0/bin/ffmpeg \
  --camera gcom_00000080 \
  --duration 60 \
  --record-dir /tmp/strazh-cache
```

## Опции

| Опция | Значение |
| --- | --- |
| `--config <path>` | Frigate-совместимый YAML |
| `--duration <s>` | 0 = до Ctrl-C/SIGTERM |
| `--ffmpeg <path>` | путь к ffmpeg (в контейнере Frigate — `/usr/lib/ffmpeg/8.0/bin/ffmpeg`) |
| `--record-dir <dir>` | каталог сегментов; без него запись выключена |
| `--camera <name>` | повторяемый фильтр; пусто = все включённые |
| `--stats-interval <s>` | период логов статистики |
| `--stall-timeout <s>` | нет кадров N секунд → ffmpeg завершается, камера перезапускается |

## Что делает supervisor

На каждую камеру — отдельный поток (ADR-0007):

```
run_camera:
  loop:
    run_camera_once:
      spawn ffmpeg (full | keyframe)
      loop: next_frame → motion → stats
      on EOF/error → return
    if stopped → break
    sleep(backoff); backoff = min(backoff*2, 30)
    if предыдущий прогон ≥ 60 s → backoff = 1
```

- Падение/зависание одной камеры не роняет остальные.
- Backoff: 1, 2, 4, 8, 16, 30 с.
- `SIGINT`/`SIGTERM` выставляют общий `STOP`; ffmpeg-дети убиваются при
  `Drop`.
- Длительность (`--duration`) реализована отдельным потоком, который
  выставляет `STOP`.
- **Stall watchdog**: отдельный поток на каждый запуск камеры проверяет
  `last_frame` каждые 500 мс. Если кадров нет дольше `--stall-timeout`
  (по умолчанию 20 с), он шлёт `SIGTERM` ffmpeg; блокирующий `read_exact`
  возвращает EOF, supervisor перезапускает камеру. Для keyframe-only камер
  таймаут должен быть больше GOP (у GCOM ~1 с; у тестового файла 10 с).

## Выбор режима

- `detect.enabled: true` → `Full`;
- `detect.enabled: false` → `Keyframe` (`-skip_frame nokey`).

Локальные файлы читаются с `-re` (native frame rate), чтобы вести себя как
живой поток. URL (HLS/RTSP) идут в реальном времени без `-re`.

## Запись

Если `--record-dir` задан и у камеры есть записи (`record.continuous.days` /
`record.motion.days`), в тот же ffmpeg добавляется:

```
-f segment -segment_time 10 -segment_format mp4 -reset_timestamps 1 \
  -strftime 1 -c:v copy -an <dir>/<camera>@%Y%m%d%H%M%S%z.mp4
```

Видео не перекодируется. Перенос в `/media/frigate/recordings`, SQLite-индекс
и retention — M6.

## Локальная проверка

```bash
cat > /tmp/strazh-local.yml <<'YAML'
cameras:
  testcam:
    input: /tmp/strazh-test.mp4
    detect: {enabled: true, fps: 5, width: 1280, height: 720}
    record: {enabled: true, continuous: {days: 1}}
  motioncam:
    input: /tmp/strazh-test.mp4
    detect: {enabled: false, fps: 1, width: 1280, height: 720}
    record: {enabled: true, motion: {days: 1}}
YAML

strazh run --config /tmp/strazh-local.yml --duration 8 \
  --record-dir /tmp/strazh-run-rec --stats-interval 3
```

Фактический вывод:

```
capture started camera=testcam   mode=Full     fps=5 ffmpeg_pid=5266
capture started camera=motioncam mode=Keyframe fps=1 ffmpeg_pid=5265
stats camera=testcam frames=14 fps=4.44 motion_ms=1.88 boxes_total=7 calibrating=false
stats camera=testcam frames=30 fps=4.84 motion_ms=2.31 boxes_total=23 calibrating=false
source ended camera=testcam
stats camera=motioncam frames=1 fps=0.10 motion_ms=0.19 boxes_total=0 calibrating=true
```

`motioncam` получила 1 кадр за 10 с — у тестового файла GOP 250 (10 с). У
GCOM GOP короче, поэтому keyframe даёт ~1 fps (см. `docs/10`).

## Ограничения

- Нет детекции объектов, трекинга, событий, MQTT.
- Нет масок motion (M3.1) — шумные сцены дают много боксов.
- Нет SQLite/ретеншена/переноса сегментов (M6).
- Нет API (M7).
- Нет hwaccel-автодетекта (M2.6); можно передать `--hwaccel` в `strazh-bench`,
  но в runner пока не подключено.
- Нет in-process libav (M2.5).

## Следующие шаги

- M3.1: маски из конфига, чтобы убрать ложные боксы.
- M3.2: SIMD motion.
- M2.6/M2.7: hwaccel и метрики.
- M4: детектор person.
