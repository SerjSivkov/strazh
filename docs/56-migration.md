# 56. Runbook миграции (M9)

Пошаговая замена Frigate без простоя и с откатом. Выполнять только по
явному решению: продовый Frigate не меняется автоматически.

## Текущее состояние

- Frigate 0.18.3 в Docker, 13 камер GCOM (HLS H.264 1920×1080).
- 4 камеры с detect (5 fps), 9 motion-only (1 fps, detect disabled).
- CPU контейнера ~438–620% (зависит от нагрузки), декод — главный
  потребитель.
- Конфиг: `/opt/nvr/config.yml`, записи `/media/frigate/recordings`,
  снапшоты/лица `/media/frigate/clips`.

## Подготовка

1. Собрать релиз с нужными бэкендами:

   ```bash
   cargo build --release --features openvino,ort-dynamic
   ```

   (`ort-dynamic` нужен только для лиц; OpenVINO — для детектора.)

2. Отдельная БД, чтобы не смешивать индексы до cutover:

   ```bash
   --db-path /media/frigate/nvr-core.db
   ```

   Frigate продолжает писать в свою `frigate.db`; наш индекс — свой.
   После cutover можно оставить отдельную БД (рекомендуется).

3. Каталоги:

   ```bash
   /tmp/nvr-cache              # сегменты до переноса
   /media/frigate/recordings   # раскладка Frigate (общая)
   /media/frigate/nvr-snapshots
   /media/frigate/preview
   /media/frigate/nvr-vod
   /media/frigate/clips/faces  # обучающие фото (если лица)
   ```

4. Проверить, что порт API свободен (`5001`) и MQTT client_id не
   конфликтует с Frigate (`nvr-core`).

## M9.1 Параллельный запуск (1–2 камеры)

Frigate не трогаем: nvr-core читает те же HLS-потоки, но **без записи**.

```bash
nvr-core run --config /opt/nvr/config.yml \
  --camera gcom_00000034 --camera gcom_00000040 \
  --duration 900 \
  --detector openvino \
  --model /openvino-model/ssdlite_mobilenet_v2.xml \
  --model-bin /openvino-model/ssdlite_mobilenet_v2.bin \
  --api-addr 127.0.0.1:5001 \
  --db-path /media/frigate/nvr-core.db \
  --snapshot-dir /media/frigate/nvr-snapshots \
  --preview-dir /media/frigate/preview \
  --stats-interval 10
```

Критерии:

- нет рестартов камер (watchdog), `read_ms` стабилен;
- события/снапшоты появляются, `/api/stats` отдаёт счётчики;
- CPU nvr-core на 2 камерах заметно ниже, чем вклад этих камер в Frigate;
- ложные срабатывания не хуже Frigate (сравнить debug dump).

## M9.2 Cutover 4 detect-камер

1. В конфиге Frigate отключить эти камеры (`enabled: false`), перезапустить
   Frigate — освобождается декод.
2. Запустить nvr-core на них с записью:

   ```bash
   nvr-core run --config /opt/nvr/config.yml \
     --camera gcom_00000034 --camera gcom_00000040 \
     --camera gcom_00000092 --camera gcom_00000100 \
     --detector openvino --model … --model-bin … \
     --record-dir /tmp/nvr-cache \
     --recordings-dir /media/frigate/recordings \
     --db-path /media/frigate/nvr-core.db \
     --retain-days 3 \
     --snapshot-dir /media/frigate/nvr-snapshots \
     --preview-dir /media/frigate/preview \
     --vod-dir /media/frigate/nvr-vod \
     --api-addr 0.0.0.0:5001
   ```

3. Проверить: сегменты появляются в `recordings/YYYY-MM-DD/HH/<cam>/`,
   summary и clip.mp4 работают, retention чистит старое.

## M9.3 Cutover 9 motion-only камер

Те же флаги, без `--detector` (motion-only). Runner сам выбирает
keyframe-режим (`-skip_frame nokey`), потому что `detect.enabled=false`.
Ожидаемый эффект — 5.24× меньше CPU на декоде (M3.6b).

## M9.4 Остановка Frigate

После 2 недель стабильности:

```bash
docker stop frigate
```

Проверить: API-клиенты переключены на `:5001`, MQTT-топики те же,
записи/события доступны, бэкап БД Frigate сохранён.

## M9.5 Откат

1. `docker start frigate`.
2. Вернуть `enabled: true` для камер в конфиге Frigate.
3. Остановить nvr-core.
4. Frigate использует свою БД и записи — они не менялись (nvr-core писал
   в отдельную `nvr-core.db`; сегменты в общей раскладке совместимы).

## Риски

- **Двойной декод** на этапе параллельного запуска: кратковременно растёт
  CPU; держать окно коротким и на 1–2 камерах.
- **Общие каталоги записи**: nvr-core пишет в ту же раскладку, что
  Frigate; при откате Frigate увидит чужие сегменты — они совместимы по
  имени/пути, но в его БД их не будет. При сомнениях использовать
  отдельный `--recordings-dir` до cutover.
- **MQTT**: одинаковый `client_id` вызовет разрыв сессий; у нас `nvr-core`.
- **Лица**: ArcFace R50 тяжёл (docs/48); включать после cutover и лучше с
  лёгкой моделью.
- **API**: клиенты должны знать про порт 5001 или проксировать 5000.

## Чек-лист

- [ ] релиз собран с нужными features
- [ ] отдельная БД и каталоги созданы
- [ ] M9.1: 2 камеры, 15 минут, без рестартов
- [ ] события/снапшоты/записи проверены
- [ ] M9.2: 4 detect-камеры переключены
- [ ] M9.3: 9 motion-only камер переключены
- [ ] retention и диск в норме
- [ ] API-клиенты на :5001
- [ ] M9.4: Frigate остановлен, 2 недели стабильности
- [ ] M9.5: откат проверен на тестовой камере

## Ссылки

- `docs/10-server-baseline.md`, `docs/13-runner.md`.
- `docs/33-recordings.md`, `docs/38-api.md`.
