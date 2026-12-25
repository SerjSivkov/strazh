# 56. Runbook миграции (M9)

> **Исторический протокол миграции (M9, декабрь 2025).** Frigate остановлен и
> удалён в 2026-12; инструкции «остановка/откат Frigate» ниже не актуальны
> для текущего прда. Актуальное состояние — в [TODO.md](../TODO.md).


Пошаговая замена Frigate без простоя и с откатом. Выполнять только по
явному решению: продовый Frigate не меняется автоматически.

## Текущее состояние

- Frigate 0.18.3 в Docker, 13 HLS-камер (H.264 1920×1080).
- 4 камеры с detect (5 fps), 9 motion-only (1 fps, detect disabled).
- CPU контейнера ~438–620% (зависит от нагрузки), декод — главный
  потребитель.
- Конфиг: `/etc/strazh/config.yml`, записи `/media/frigate/recordings`,
  снапшоты/лица `/media/frigate/clips`.

## Подготовка

1. Собрать релиз с нужными бэкендами:

   ```bash
   cargo build --release --features openvino,ort-dynamic
   ```

   (`ort-dynamic` нужен только для лиц; OpenVINO — для детектора.)

2. Отдельная БД, чтобы не смешивать индексы до cutover:

   ```bash
   --db-path /media/frigate/strazh.db
   ```

   Frigate продолжает писать в свою `frigate.db`; наш индекс — свой.
   После cutover можно оставить отдельную БД (рекомендуется).

3. Каталоги:

   ```bash
   /tmp/strazh-cache              # сегменты до переноса
   /media/frigate/recordings   # раскладка Frigate (общая)
   /media/frigate/strazh-snapshots
   /media/frigate/preview
   /media/frigate/strazh-vod
   /media/frigate/clips/faces  # обучающие фото (если лица)
   ```

4. Проверить, что порт API свободен (`5001`) и MQTT client_id не
   конфликтует с Frigate (`strazh`).

## M9.1 Параллельный запуск (1–2 камеры)

Frigate не трогаем: strazh читает те же HLS-потоки, но **без записи**.

```bash
strazh run --config /etc/strazh/config.yml \
  --camera camera-1 --camera camera-2 \
  --duration 900 \
  --detector openvino \
  --model /openvino-model/ssdlite_mobilenet_v2.xml \
  --model-bin /openvino-model/ssdlite_mobilenet_v2.bin \
  --api-addr 127.0.0.1:5001 \
  --db-path /media/frigate/strazh.db \
  --snapshot-dir /media/frigate/strazh-snapshots \
  --preview-dir /media/frigate/preview \
  --stats-interval 10
```

Критерии:

- нет рестартов камер (watchdog), `read_ms` стабилен;
- события/снапшоты появляются, `/api/stats` отдаёт счётчики;
- CPU strazh на 2 камерах заметно ниже, чем вклад этих камер в Frigate;
- ложные срабатывания не хуже Frigate (сравнить debug dump).

## M9.2 Cutover 4 detect-камер

1. В конфиге Frigate отключить эти камеры (`enabled: false`), перезапустить
   Frigate — освобождается декод.
2. Запустить strazh на них с записью:

   ```bash
   strazh run --config /etc/strazh/config.yml \
     --camera camera-1 --camera camera-2 \
     --camera camera-3 --camera camera-4 \
     --detector openvino --model … --model-bin … \
     --record-dir /tmp/strazh-cache \
     --recordings-dir /media/frigate/recordings \
     --db-path /media/frigate/strazh.db \
     --retain-days 3 \
     --snapshot-dir /media/frigate/strazh-snapshots \
     --preview-dir /media/frigate/preview \
     --vod-dir /media/frigate/strazh-vod \
     --api-addr 0.0.0.0:5001
   ```

3. Проверить: сегменты появляются в `recordings/YYYY-MM-DD/HH/<cam>/`,
   summary и clip.mp4 работают, retention чистит старое.

## M9.2: выполнено (2026-12-06)

- Бэкап конфига Frigate: `/config/config.yml.bak-20261206152617`.
- В Frigate выставлено `enabled: false` для `gcom_00000034`, `gcom_00000040`,
  `gcom_00000044`, `gcom_00000092`; Frigate перезапущен.
- Копия исходного конфига для Strazh: `/opt/strazh/config.yml` (все камеры
  включены, выбор — через `STRAZH_CAMERAS`).
- Запущен контейнер `strazh` (restart unless-stopped), API на хосте
  **5001** → контейнер `5000`, медиа `/opt/nvr/media` → `/media/frigate`.
- Проверено: 4 камеры пишут сегменты в общую раскладку, `/api/stats` и
  `/api/{cam}/recordings/summary` отвечают, событие и снапшот создаются.
- Публичный доступ: `https://strazh.example.com/` → Traefik (k3s) →
  `192.0.2.29:5001`; сертификат Let's Encrypt, автопродление (docs/58).

CPU:

| Компонент | CPU |
| --- | ---: |
| Frigate до cutover (13 камер) | ~550% |
| Frigate после (9 камер) | ~376% |
| Strazh (4 камеры, OpenVINO) | ~187% |

Итог по сумме — примерно паритет: освобождённые 174% почти полностью
съедает OpenVINO-детектор на 5 fps. Основной выигрыш ожидается на M9.3
(9 motion-only камер в keyframe-режиме).

**Важно:** конфиг Frigate генерируется внешним рендерером. Чтобы
`enabled: false` не потерялся, обновите генератор (или добавьте эти
камеры в исключения) до следующего рендера.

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
3. Остановить strazh.
4. Frigate использует свою БД и записи — они не менялись (strazh писал
   в отдельную `strazh.db`; сегменты в общей раскладке совместимы).

## M9.3: выполнено (2026-12-20)

- Все 13 камер заведены в Strazh (Docker-образ `ghcr.io/serjsivkov/strazh:0.4.1`,
  контейнер healthy).Detect-камеры идут ~5 fps, 9 motion-only — ~1 fps
  (keyframe-режим `-skip_frame nokey`).
- Запись ведётся по 5 выбранным в UI камерам:
  `gcom_00000034/40/44/90/92`, ~700 сегментов за 2 часа на каждую.
  Срок хранения и выбор камер — из SQLite-настроек UI (приоритет над env).
- События идут по 4 detect-камерам; за последние 1000 событий:
  40 — 434, 92 — 318, 34 — 177, 44 — 71.

## M9.4: Frigate остановлен (2026-12-20)

- `docker stop frigate` (graceful, таймаут 60 с, код 137).
- Потребление после остановки: CPU хоста **43%** (было ~100% при работающем
  Frigate), load average **2.96** (baseline ~14), RAM 73.8%.
- Strazh: ~215% CPU, ~7.4 ГБ RAM. Нагрузка суммарно ниже, чем было с Frigate.
- Сайт `https://strazh.example.com/` доступен, API/записи/события работают.
- Начато наблюдение: 2 недели стабильности — критерий M9.4 ещё не выполнен
  до конца (дата контрольной проверки 2027-01-03).

## M9.5: откат подготовлен (2026-12-20)

Проверено, что ассеты Frigate сохранены и не менялись:

- `/opt/nvr/config/config.yml` + бэкапы (`config.yml.bak-20261206152617`,
  `config.yml.bak-before-record-off`); запись Frigate отключена в конфиге.
- `/opt/nvr/config/frigate.db` (113 МБ) + WAL — на месте.
- `/opt/nvr/media/recordings/2026-12-20` — архив на месте.
- Образ `ghcr.io/blakeblackshear/frigate:0.18.3` локально доступен.

Откат: `docker start frigate` → вернуть `enabled: true` в конфиге →
остановить strazh. Strazh писал в отдельную `strazh.db`, сегменты в общей
раскладке совместимы по имени/пути.

## Риски

- **Двойной декод** на этапе параллельного запуска: кратковременно растёт
  CPU; держать окно коротким и на 1–2 камерах.
- **Общие каталоги записи**: strazh пишет в ту же раскладку, что
  Frigate; при откате Frigate увидит чужие сегменты — они совместимы по
  имени/пути, но в его БД их не будет. При сомнениях использовать
  отдельный `--recordings-dir` до cutover.
- **MQTT**: одинаковый `client_id` вызовет разрыв сессий; у нас `strazh`.
- **Лица**: ArcFace R50 тяжёл (docs/48); включать после cutover и лучше с
  лёгкой моделью.
- **API**: клиенты должны знать про порт 5001 или проксировать 5000.

## Чек-лист

- [ ] релиз собран с нужными features
- [ ] отдельная БД и каталоги созданы
- [ ] M9.1: 2 камеры, 15 минут, без рестартов
- [ ] события/снапшоты/записи проверены
- [x] M9.2: 4 detect-камеры переключены
- [x] M9.3: 9 motion-only камер переключены
- [x] retention и диск в норме
- [x] API-клиенты на :5001
- [ ] M9.4: Frigate остановлен, 2 недели стабильности (до 2027-01-03)
- [x] M9.5: откат подготовлен (ассеты на месте)

## Ссылки

- `docs/10-server-baseline.md`, `docs/13-runner.md`.
- `docs/33-recordings.md`, `docs/38-api.md`.
