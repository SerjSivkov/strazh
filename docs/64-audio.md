# 64. Аудиодетекция (M11.6)

См. `architecture/adr-0016-audio-detection.md` для обоснования (почему
TFLite-модель Frigate пока не запущена в Rust).

## Конфиг

```yaml
audio:
  enabled: false
  min_volume: 500        # порог RMS (как у Frigate)
  max_not_heard: 30      # секунд до окончания события
  listen: [bark, fire_alarm, speech, yell, sound]
  # filters:
  #   bark: 0.9
  # model: /models/cpu_audio_model.onnx  # этап 2
  # labels: /models/audio-labelmap.txt
  # classifier_url: http://127.0.0.1:8090/classify  # HTTP-сайдкар классов
```

### Классификация звуков (bark/speech/yell)

TFLite-модель Frigate (`cpu_audio_model.tflite`) содержит оператор `GATHER`,
который не грузится ни tract 0.23, ни tflite2onnx. Поэтому классы звуков
выносятся в **HTTP-сайдкар** (`audio.classifier_url`):

- `POST JSON` с телом `{"waveform":[f32...], "sample_rate":16000}`;
- ответ — массив `[{"label":"bark","score":0.93}, ...]`;
- метки фильтруются по `listen` и `filters` как у Frigate;
- при недоступности сайдкара классы молча отключаются, остаётся `sound`.

Это позволяет подключить любую модель (YAMNet, PaddleAudio, кастомную), не
встраивая тяжёлый runtime в бинарь Strazh. Без `classifier_url` работает
базовая детекция активности по громкости (`sound`).

Можно переопределить на камере:

```yaml
cameras:
  cam:
    input: rtsp://...
    ffmpeg:
      inputs:
        - path: rtsp://.../camera
          roles: [detect, record, audio]   # роль audio обязательна
    audio:
      enabled: true
      min_volume: 300
```

## Как работает

1. Отдельный FFmpeg-процесс на камеру читает аудио: `-vn -f s16le -ar 16000
   -ac 1 pipe:1`, чанки по 0.975 с (31200 байт) — как у Frigate.
2. `strazh-audio::analyze_chunk` считает RMS/dBFS и отсекает тишину по
   `min_volume`.
3. `Classifier` (по умолчанию `SoundClassifier`) возвращает метки; метка
   попадает в событие, только если она в `listen` и score выше порога из
   `filters` (по умолчанию 0.8).
4. `AudioEventTracker` создаёт событие при первом появлении метки и закрывает
   его через `max_not_heard` секунд тишины. При завершении чанка/потока
   активные события закрываются принудительно.
5. События идут в общий конвейер: SQLite `events`, MQTT `<prefix>/events`,
   WebSocket `/ws`, `GET /api/events` и `/api/log`.

## API/UI

- `data.type = "audio"`, `data.rms`, `data.dbfs`, `data.score` — в JSON
  события и в `event_json()` MQTT/WS.
- В UI: бейдж «аудио» на карточке события, строка «RMS / dBFS» в деталях.
- Отдельный пункт меню не нужен: аудио-события видны в «Событиях»,
  «Таймлайне» и «Логах» с фильтром по камере/персоне.

## Ограничения

- Без совместимой модели определяется только факт звука (`sound`), не его
  класс (bark/speech/...). Для классов нужен этап 2 (ONNX-совместимая модель
  или sidecar).
- Модель Frigate `cpu_audio_model.tflite` не грузится tract 0.23 из-за
  неподдерживаемого оператора `GATHER` — см. ADR.
- Аудио-события не имеют снапшота/клипа (это звук, не видео).
- **Продовый хост (проверено 2026-12-18):** HLS-потоки камер
  `smart.10g-com.ru/hls/<id>/index.m3u8` содержат **только видео** (h264),
  аудиодорожки нет. Поэтому реальная аудиодетекция на этих камерах пока
  невозможна — нужны потоки с аудио (или отдельные аудио-входы). Нагрузочный
  тест делается на синтетическом аудио-источнике (`lavfi anullsrc`).

## Проверка нагрузки (продовый хост, 2026-12-18)

Образ собран нативно на сервере (`strazh/strazh:audio`, 767 МБ). Проверка —
параллельным контейнером `strazh-audio-check` на порту 5002, с синтетическим
источником (`lavfi anullsrc`, 16 кГц) и `--duration 30`; Frigate и рабочий
контейнер `strazh` не трогались.

- CPU audio-контейнера: **1.95%** (по `docker stats`), RSS **30 MiB**;
- CPU процесса: `cpu_total_s=0.88` за 30.5 с → **2.9% одного ядра**;
- Frigate до/во время: 10% → 66% (обычная вариация под нагрузкой камер);
- `/api/version` → `{"service":"strazh","version":"0.4.27"}`.

Проверка генерации событий: с громким источником (`sine`, `min_volume: 100`)
`GET /api/events?label=sound` вернул событие:

```json
{"id":"1797621245.868794-sound","label":"sound",
 "data":{"type":"audio","rms":2895.7,"dbfs":-21.07,"score":1.0}}
```

Итог: аудио-воркер почти не влияет на CPU (один ffmpeg без видеодекодирования,
только PCM 16 кГц) — ~2% одного ядра на камеру.
