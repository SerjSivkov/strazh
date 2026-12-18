# ADR-0016: Аудиодетекция (M11.6)

## Контекст

Frigate умеет детектировать звуки (bark, fire_alarm, speech, yell) через
TFLite-модель `cpu_audio_model.tflite`, читая PCM с камеры (16 kHz mono s16le,
чанки 0.975 с). Нужно добавить аудиодетекцию в Strazh.

Ограничения, выявленные на тестовом сервере 2026-12-18:

- модель `/cpu_audio_model.tflite` (4.1 МБ, 521 метка) есть внутри контейнера
  Frigate, но **tract 0.23 не может её загрузить**: оператор `GATHER` с
  `deprecated_builtin_code=36` не реализован в `tract-tflite`;
- конвертер `tflite2onnx` не установлен и не ставится стабильно;
- tflite-runtime есть только внутри Frigate-контейнера (Python), в Rust-образе
  Strazh его нет;
- тянуть Python-bridge в прод ради одной модели — нежелательно.

## Решение

Реализовать аудиодетекцию в два этапа.

### Этап 1 (этот коммит): инфраструктура + детекция активности

1. Новый crate `strazh-audio`:
   - `AudioCapture` — FFmpeg `-vn -f s16le -ar 16000 -ac 1 pipe:1`, чанки
     31200 байт (0.975 с), с автоперезапуском;
   - `analyze_chunk` — decode s16→f32, RMS/dBFS (как Frigate
     `calculate_audio_levels`), gating по `min_volume`;
   - `Classifier` — трейт; реализация по умолчанию (`SoundClassifier`)
     выдаёт метку `sound` при звуке выше порога;
   - `AudioEventTracker` — состояние по меткам: Started/Updated/Ended с
     таймаутом `max_not_heard` (аналог Frigate).
2. Конфиг `audio:` (глобальный + per-camera override `camera.audio`),
   поля: `enabled`, `min_volume`, `max_not_heard`, `listen`, `filters`,
   `num_threads`, опциональные `model`/`labels`.
3. В runner для каждой камеры с включённой аудиодетекцией запускается отдельный
   поток `run_audio`: свой FFmpeg, свой EventTracker, события идут в
   тот же SQLite/MQTT/WS, что и видео-события (`data.type = "audio"`,
   `rms`/`dbfs` в `data`).
4. UI: бейдж «аудио» на карточке, `RMS / dBFS` в деталях события.

### Этап 2 (после появления совместимой модели)

Подключить `Classifier` через ONNX Runtime (`ort-dynamic`, уже есть в образе)
к модели с поддерживаемыми операторами, либоboxylic прошитый sidecar.
Список меток — из `audio-labelmap.txt` (521 строка).

## Последствия

- Работает уже сейчас без моделей: детекция шума/активности по громкости.
- ffmpeg для аудио — отдельный процесс на камеру с `-vn`, расход CPU минимален
  (PCM 16 кГц, без видеодекодирования).
- Таймаут `max_not_heard=30` с (как у Frigate) prevents вечные события.
- Метка `sound` добавляется в `listen` по умолчанию в примере конфига;
  при желании можно оставить только `bark`/`speech` — тогда без модели
  события не создаются (gating по listen).

## Альтернативы

- Встроить tflite-runtime через FFI — нет `libtensorflowlite_c.so` в образе,
  только Python-модуль с `_pywrap_...so`.
- Конвертировать модель в ONNX — конвертер не ставится; к тому же этот op GATHER
  всё равно нужно маппить.
- Python-микросервис внутри Frigate — лишний process и IPC.
- Fork tract-tflite с регистрацией GATHER — возможно, но это лишняя
  зависимость и не проверено на квантованных моделях.
