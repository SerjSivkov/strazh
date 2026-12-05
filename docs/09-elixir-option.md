# 09. Вариант на Elixir

## 1. Короткий вердикт

Elixir/OTP — **отличный control plane** и **слабый data plane** для этой задачи.

- Проблема CPU — в data plane: декод H.264, motion по пикселям, tensor prep.
  Elixir сам по себе эти операции не ускоряет: BEAM не предназначен для
  per-pixel циклов.
- Если писать на Elixir, то hot-path всё равно уедет в NIF (Rust/C) или
  внешний процесс. То есть получится **Elixir + Rust**, а не «Elixir вместо
  Rust».
- Гибрид «Elixir-оркестрация + Rust-ядро» — жизнеспособная и красивая
  архитектура, но это два языка и два набора навыков.
- Если цель — максимально снизить CPU и иметь один язык, Rust остаётся
  основным выбором. Elixir не меняет уравнение с декодом: Phase 0
  (hwaccel/keyframe-only/субпоток) всё равно нужен.

## 2. Что Elixir/OTP даёт реально

### Сильные стороны

- **Супервизия**: `DynamicSupervisor` + `GenServer` на камеру; стратегии
  `:one_for_one`, backoff, `:restart` — ровно то, что нужно NVR 24/7.
- **Изоляция**: падение одной камеры не роняет остальные; «let it crash» —
  это философия OTP, а не лозунг.
- **Backpressure**: `GenStage`/`Flow`/`Broadway`; bounded-очереди из коробки.
- **API/UI**: Phoenix, LiveView (можно заменить React-UI меньшим кодом),
  Ecto, Oban (ретеншн, экспорт, фоновые задачи), Telemetry.
- **MQTT**: `Tortoise311`; **PubSub**: `Phoenix.PubSub`/`Registry`.
- **Бинарники**: большие бинарники (>64 байт) — refc, передаются между
  процессами без копирования. Для fan-out кадра (motion/preview/record) это
  реально удобно.
- **Горячая перезагрузка конфига/кода**, распределённые ноды, кластеризация.
- **Membrane** — зрелый Elixir-фреймворк для медиа-пайплайнов (FFmpeg,
  H.264, MP4, RTSP, WebRTC, HLS). Может закрыть ingest/restream/record.
- **Наблюдаемость**: Telemetry, `:observer`, LiveDashboard.

### Слабые стороны для этой задачи

- **Нет зрелых биндингов к libav***. Варианты:
  - внешний `ffmpeg` через Port (как в Frigate) — остаётся pipe и копия;
  - Rustler NIF к libav — вы пишете Rust;
  - Membrane-плагины — под капотом те же FFmpeg NIF/порты, фокус на
    стриминге, не на motion/ML.
- **Пиксельные циклы в Elixir медленные**. Motion на чистом Elixir — не
  вариант; нужен NIF. То же для tensor prep (кроп/конвертация/resize).
- **ML**: `Nx`/`Axon`/`Bumblebee`/`EXLA` хороши для нейросетей, но
  object detection (SSD/YOLO) и TFLite/ONNX Runtime — через `Ortex`
  (ONNX Runtime NIF) или `Evision` (OpenCV NIF). Вендорские SDK
  (Coral/Hailo/DeepX) — NIF/Port, с риском уронить VM.
- **NIF и планировщики**: долгий CPU-bound NIF блокирует scheduler, нужен
  `DirtyCpu`; падение NIF может уронить всю VM (в отличие от Rust-процесса).
- **Экосистема видео меньше**: нет аналога go2rtc/mediamtx; HLS/RTSP
  парсеры слабее. go2rtc всё равно останется sidecar'ом.
- **Люди**: Elixir-разработчиков меньше, чем Rust/Go; bus factor.

## 3. Три возможные архитектуры

### A. Pure Rust (рекомендуется)

```
Rust core: capture/decode/motion/detect/track/record/API
go2rtc sidecar
```

- Лучший CPU/latency, один язык, zero-copy.
- Супервизия — ручная (tokio tasks + supervisor), но простая.
- Минус: API/UI на Rust менее «батарейки включены», чем Phoenix.

### B. Elixir control plane + Rust data plane (гибрид)

```
Elixir/OTP:
  DynamicSupervisor per camera
  Phoenix API + LiveView + Ecto + Oban + MQTT
  GenStage/Flow backpressure
        │  framed binary / Unix socket / shared memory
Rust vision worker (per camera or per group):
  libav decode, motion, tensor prep, detector client
        │
go2rtc sidecar
```

- Лучшая отказоустойчивость и ergonomics оркестрации.
- Hot-path — Rust, CPU как в варианте A.
- Минус: два языка, IPC-контракт, больше движущихся частей.
- Важно: кадры между Elixir и Rust лучше передавать через shared memory
  (NIF/`memfd`/`shm`), иначе 1.4 МБ × 90 МБ/с превратятся в копии.

### C. Pure Elixir + NIF/Ports

```
Elixir:
  Supervisor/GenServer per camera
  FFmpeg Port (rawvideo) или Membrane
  Motion — Rustler NIF
  Tensor prep — Evision/NIF
  Detection — Ortex (ONNX Runtime) / Evision DNN
  Record — FFmpeg Port
  Phoenix API
```

- Технически возможно; CPU может быть близок к варианту A, если hot-path в
  NIF.
- Минус: вы всё равно пишете Rust NIF; NIF-риски; сборка сложнее; экосистема
  видео слабее.
- Плюс: один «основной» язык (Elixir), красивая супервизия, LiveView.

## 4. Матрица (с Elixir)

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

Оценка Elixir низкая не потому, что язык плохой, а потому что веса
поставлены под **пиксельный hot-path**. Для control plane Elixir был бы
9–10.

## 5. Что будет с CPU

| Компонент | Pure Elixir | Elixir + NIF/Ports | Rust |
| --- | --- | --- | --- |
| Декод H.264 | как Frigate (ffmpeg-порт) | как Frigate/чуть лучше | лучше (in-process, hwaccel) |
| Motion | очень медленно | ~как Rust (NIF) | ~1.3 мс/кадр 720p |
| Tensor prep | медленно | ~как Rust/OpenCV | ~как Rust |
| Детекция | Ortex/Nx | Ortex/Nx | ort/tflite |
| Оркестрация | отлично | отлично | хорошо |
| Итог | **хуже Frigate** | **~Rust** | **лучший** |

Ключевой вывод: **Elixir не уменьшает декод**. Если 60–70% CPU — декод, то
без Phase 0 (hwaccel/keyframe-only/субпоток) любой язык даст лишь
косметический выигрыш.

## 6. Когда Elixir — правильный выбор

- Команда — Elixir-first, есть сильный OTP-опыт.
- Приоритет — отказоустойчивость, супервизия, hot reload, распределённость.
- Нужен LiveView-UI и Phoenix-API без отдельного фронтенда.
- Готовы писать Rust NIF/vision-worker для hot-path.
- Готовы к двум языкам (Elixir + Rust) или к NIF-рискам.

Тогда лучший вариант — **B: Elixir control plane + Rust data plane**.

## 7. Когда Elixir — нет

- Цель — максимально снизить CPU и иметь один язык.
- Нет Elixir-экспертизы в команде.
- Нужен быстрый MVP с минимумом движущихся частей.
- Нужны экзотические детекторы (Coral/Hailo) без NIF-приключений.

## 8. Рекомендация

1. **Phase 0** (замеры + quick wins) — независимо от языка.
2. Если после Phase 0 нужен rewrite:
   - **основной путь — Rust core** (вариант A);
   - **если Elixir-экспертиза есть и важна супервизия — вариант B**:
     Elixir для API/супервизии/событий, Rust для decode/motion/tensor.
3. **Не делать pure Elixir motion/tensor** — это будет медленнее Frigate.
4. go2rtc/FFmpeg/SQLite не переписывать.

## 9. Эскиз варианта B

```elixir
# Одна камера — один GenServer под DynamicSupervisor.
defmodule Nvr.Camera do
  use GenServer

  def start_link(cfg), do: GenServer.start_link(__MODULE__, cfg, name: via(cfg.name))

  def init(cfg) do
    {:ok, worker} = Nvr.Vision.start_link(cfg)   # Rust NIF/port
    {:ok, %{cfg: cfg, worker: worker}}
  end

  def handle_info({:frame, frame}, state) do
    # frame — refc binary, без копии
    case Nvr.Vision.motion(state.worker, frame) do
      {:ok, boxes} -> Nvr.Events.motion(state.cfg.name, boxes)
      {:error, reason} -> {:stop, reason, state}
    end
  end
end

# Супервизор
children = [
  {DynamicSupervisor, strategy: :one_for_one, name: Nvr.CameraSupervisor},
  Nvr.Repo,
  {Phoenix.PubSub, name: Nvr.PubSub},
  NvrWeb.Endpoint
]
```

```rust
// Rustler NIF: motion на кадре, без копирования в Elixir.
#[rustler::nif(schedule = "DirtyCpu")]
fn motion(state: ResourceArc<MotionState>, frame: Binary) -> Vec<(u32, u32, u32, u32)> {
    state.detector.detect(frame.as_slice())
}
```

Важно: NIF должен быть `DirtyCpu`, иначе заблокирует планировщик BEAM.
Падения NIF опасны для VM — либо тщательная обработка ошибок, либо
vision-worker отдельным OS-процессом (вариант B с IPC).

## 10. Итог

Elixir — не «ещё один быстрый язык», а **другая модель отказоустойчивости**.
Он блестяще решает «50 процессов, которые надо супервизить», но не решает
«декодировать 13 H.264-потоков и считать motion по пикселям». Для CPU-цели
Rust остаётся основным; Elixir имеет смысл как control plane в гибриде.
