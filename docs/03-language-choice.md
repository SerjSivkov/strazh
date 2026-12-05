# 03. Выбор языка: Rust / Go / Elixir / Crystal

## 1. Критерии

Для NVR-ядра важны не «язык вообще», а конкретные вещи:

1. **Декод/демуксинг/муксинг** — насколько зрелые биндинги к libav*/FFmpeg,
   есть ли hwaccel, zero-copy кадры.
2. **ML-рантаймы** — ONNX Runtime, OpenVINO, TFLite, TensorRT, Coral/Hailo.
3. **Пиксельные операции** — SIMD, отсутствие GC-пауз, скорость циклов.
4. **Конкурентность** — много камер, блокирующий декод, bounded queues.
5. **Память/latency** — 24/7, большие буферы, предсказуемость.
6. **Экосистема** — HTTP/WebSocket, MQTT, SQLite, HLS/RTSP, YAML, логи.
7. **Скорость разработки** — сколько времени до MVP.
8. **Деплой** — один бинарник, кросс-компиляция, размер образа.

## 2. Матрица

Веса — под этот проект (hot-path NVR с ML и видео).

| Критерий | Вес | Rust | Go | Elixir | Crystal |
| --- | ---: | ---: | ---: | ---: | ---: |
| Декод/FFmpeg | 20 | 9 | 7 | 4 | 3 |
| ML-рантаймы/детекторы | 15 | 9 | 7 | 6 | 2 |
| Пиксели/SIMD | 15 | 10 | 6 | 3 | 7 |
| Конкурентность/real-time | 15 | 9 | 9 | 8 | 5 |
| Память/GC/latency | 10 | 10 | 7 | 8 | 5 |
| Экосистема (HTTP/MQTT/DB/HLS) | 10 | 9 | 9 | 6 | 4 |
| Скорость разработки | 10 | 5 | 9 | 7 | 7 |
| Деплой | 5 | 8 | 10 | 7 | 7 |
| **Взвешенно** | **100** | **8.8** | **7.7** | **5.8** | **4.7** |

Оценка Elixir низкая не потому, что язык плохой, а потому что веса — под
пиксельный hot-path. Как **control plane** Elixir был бы 9–10: супервизия,
API, события, MQTT, backpressure. Подробный разбор и три архитектуры —
в [09-elixir-option.md](09-elixir-option.md).

## 3. Rust

### Плюсы

- **FFmpeg/libav***: `ffmpeg-next` / `ffmpeg-sys-next` / `rsmpeg` дают
  демуксинг, декод, фильтры, масштабирование, муксинг и hwaccel
  (VAAPI/CUDA/QSV/VideoToolbox) в одном процессе. Кадры — `AVFrame`,
  можно без копий отдавать в motion/detect.
- **ML**: `ort` (ONNX Runtime), `openvino`, `tflitec`, `tract` (pure Rust),
  `candle`, `burn`. Coral/Hailo — через C API/FFI или sidecar.
- **Пиксели**: `fast_image_resize` (SIMD), `image`, `zune-jpeg`, `ravif`,
  `webp`; циклы векторизуются LLVM, есть `std::simd`/`wide`.
- **Конкурентность**: tokio для I/O/API + выделенные потоки для блокирующего
  декода; bounded channels, `rayon` для батчей.
- **Память**: нет GC, предсказуемый RSS, `Arc<[u8]>`/пулы буферов.
- **Безопасность**: borrow checker и `Send/Sync` ловят гонки на этапе
  компиляции; меньше падений в 24/7.
- **Экосистема**: axum/actix, rumqttc, sqlx/rusqlite, serde_yaml, tracing,
  prometheus.
- **Деплой**: статический бинарник (кроме libav), маленький образ.

### Минусы

- Дольше разработка: borrow checker, lifetimes в streaming-пайплайне.
- FFI к libav* — `unsafe`; нужна аккуратность с владением `AVFrame`.
- Вендорские SDK (Hailo/DeepX/MemryX) — C/C++, биндингов может не быть.
- Меньше готовых «NVR-кубиков», чем в Go (нет аналога go2rtc/mediamtx).

### Когда выбирать Rust

- CPU/latency критичны, есть время на разработку, команда готова учиться.
- Нужен полный контроль над кадровым конвейером и памятью.
- Планируется долгая жизнь продукта (5+ лет).

## 4. Go

### Плюсы

- **Стриминг**: `go2rtc` (Go) уже в вашем стеке; `mediamtx` — зрелый
  RTSP/HLS/WebRTC сервер; `pion/webrtc`, `gortsplib`. Можно переиспользовать
  и не писать live-часть.
- **FFmpeg**: `go-astiav` (libav bindings), `go-astits` (TS demux),
  альтернатива — дочерний ffmpeg, как сейчас.
- **ML**: `onnxruntime_go` (cgo), TFLite/Coral через cgo; pure-Go варианты
  слабее.
- **Конкурентность**: горутины/каналы идеально ложатся на «одна камера —
  одна цепочка».
- **Скорость разработки**: выше, чем в Rust; проще найти разработчиков.
- **Деплой**: один статический бинарник, простая кросс-компиляция.

### Минусы

- **cgo** для FFmpeg/ONNX: сборка сложнее, вызовы дороже, статический
  бинарник уже не совсем статический.
- **GC**: паузы малы, но на больших буферах и высокой частоте кадров даёт
  jitter; нужны пулы и off-heap.
- **Пиксели**: нет удобного SIMD; циклы медленнее Rust в 1.5–2 раза
  (можно выносить в cgo/asm, но это усложняет).
- **FFmpeg-биндинги** менее зрелые, чем Rust.
- **Детекторы**: вендорские SDK — cgo, как и в Rust.

### Когда выбирать Go

- Команда уже знает Go, важна скорость доставки.
- Основная задача — сеть/стриминг/API, а пиксели можно вынести в C/Rust.
- Нужен один бинарник и простой деплой.
- Готовы жить с cgo и GC.

**Гибрид:** Go-ядро (ingest, API, запись, live через go2rtc) + Rust-модуль
motion/tensor prep через FFI или отдельный процесс. Это разумно, но
усложняет сборку и отладку; для одного разработчика лучше один язык.

## 5. Crystal

### Плюсы

- Синтаксис в духе Ruby, компилируется в нативный код.
- Fibers для конкурентности, приятный язык.
- Скорость близка к Go/Rust на типичных задачах.

### Минусы

- **Экосистема**: нет зрелых биндингов к libav*, ONNX Runtime, OpenVINO,
  TFLite; HLS/RTSP/MQTT/SQLite — только базовые шарды.
- **GC**: Boehm, stop-the-world; для real-time видео неудобно.
- **Кадры/библиотеки**: мало готовых решений для NVR/видео.
- **Люди**: крайне мало разработчиков; bus factor.
- **Риск**: проект 24/7 с вендорскими SDK — постоянные FFI-обёртки.

### Вердикт

Crystal не подходит для этого проекта. Даже если язык нравится, стоимость
обвязки (FFmpeg + ML + детекторы) съест выигрыш.

## 6. Elixir

### Плюсы

- **OTP-супервизия**: `DynamicSupervisor` + `GenServer` на камеру, restart
  strategies, backoff, изоляция падений — идеально для NVR 24/7.
- **Backpressure**: `GenStage`/`Flow`/`Broadway`, bounded-очереди.
- **API/UI**: Phoenix, LiveView, Ecto, Oban, Telemetry, PubSub.
- **MQTT**: Tortoise311; **бинарники**: refc, без копирования между
  процессами.
- **Membrane** — зрелый фреймворк для медиа-пайплайнов (FFmpeg/H.264/MP4/
  RTSP/WebRTC/HLS).

### Минусы

- **Нет зрелых libav*-биндингов**: внешний ffmpeg (Port) или Rustler NIF.
- **Пиксельные циклы медленные**: motion/tensor prep требуют NIF; на чистом
  Elixir будет медленнее Frigate.
- **ML**: Ortex/Nx/Evision есть, но object detection и вендорские SDK
  (Coral/Hailo) — NIF/Port с риском для VM.
- **Экосистема видео** меньше, чем у Go/Rust; go2rtc всё равно нужен.
- **Два языка**, если hot-path в Rust; NIF-риски и сложность сборки.

### Вердикт

Elixir — отличный **control plane** и слабый **data plane**. Сам по себе он
не решает проблему CPU. Имеет смысл как гибрид: Elixir для супервизии/API/
событий, Rust для decode/motion/tensor. Подробно — в
[09-elixir-option.md](09-elixir-option.md).

## 7. Решение

**Rust для ядра.** Причины:

1. Главный оставшийся после Phase 0 расход — пиксели и копии; Rust даёт
   максимальный контроль и SIMD.
2. libav* в процессе — лучший путь убрать pipe/SHM/ZMQ и включить hwaccel.
3. ONNX/OpenVINO/TFLite-биндинги зрелее, чем в Go/Crystal.
4. Нет GC-пауз; предсказуемая latency для 24/7.
5. Долгосрочная стоимость владения ниже, несмотря на более долгий старт.

**Go — приемлемый fallback**, если команда Go-only и сроки важнее
максимальной эффективности. В этом случае:
- live/restream — go2rtc как есть;
- ingest/record/API — Go;
- motion/tensor prep — Rust-модуль или C/SIMD.

**Crystal — нет.**

**Elixir — только как control plane.** Если команда Elixir-first и важна
отказоустойчивость, делать гибрид: Elixir (Phoenix/OTP/события) + Rust
(vision worker/NIF). Pure Elixir для motion/tensor — не вариант: будет
медленнее Frigate.

## 8. Что не переписывать

- **go2rtc** — оставить. Это Go, зрелый, уже работает; переписывание
  live-стека не даст CPU-выигрыша.
- **FFmpeg/libav*** — использовать как библиотеку/процесс; не писать кодек.
- **SQLite** — оставить.
- **UI** — по возможности переиспользовать Frigate UI через
  API-совместимость или сделать позже.

## 9. Итоговая рекомендация

```
Rust core (nvr-core)  +  go2rtc sidecar  +  FFmpeg/libav*  +  SQLite
        │                      │
        ├─ capture/decode      └─ live HLS/WebRTC/RTSP
        ├─ motion
        ├─ detect (ONNX/TFLite/OpenVINO/Coral sidecar)
        ├─ track
        ├─ record
        └─ API/MQTT
```

Один Rust-бинарник + go2rtc + опциональные detector-sidecar'ы. Это даёт
минимум процессов, zero-copy кадры и возможность постепенной миграции.

Альтернатива для Elixir-команды:

```
Elixir/OTP (Phoenix, Ecto, Oban, MQTT, супервизия)
        │  Unix socket / shared memory
Rust vision worker (decode, motion, tensor prep)
        │
go2rtc sidecar
```

Это та же производительность hot-path, но лучше ergonomics оркестрации и
хуже — по числу языков и сложности сборки.
