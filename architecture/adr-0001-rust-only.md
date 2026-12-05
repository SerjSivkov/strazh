# ADR-0001: Только Rust для реализации

- Status: accepted
- Date: 2026-12-05
- Deciders: Sergey Sivkov

## Context

Нужно переписать ядро Frigate, которое сейчас потребляет ~438% CPU на 6 vCPU.
Рассматривались Rust, Go, Elixir и Crystal. Основной расход — программный
H.264-декод и пиксельные операции (motion/tensor prep), то есть data plane,
а не оркестрация.

Frigate — это Python-процессы на камеру, SHM, ZMQ и numpy/OpenCV/SciPy.
Python-оверхед и копии — заметная, но не главная часть нагрузки.

## Decision

Реализовывать nvr-core **только на Rust**. Не вводить второй язык для
control plane (Elixir/Go) и не использовать Python в hot-path.

Rust выбран за:

- зрелые биндинги libav*/FFmpeg и hwaccel;
- ONNX Runtime / TFLite / OpenVINO;
- SIMD и отсутствие GC-пауз;
- предсказуемую память и latency для 24/7;
- безопасность конкурентности.

## Consequences

Плюсы:

- Один язык, один тулчейн, один бинарник.
- Возможность zero-copy и in-process декода.
- Предсказуемый CPU/RSS.

Минусы:

- Разработка медленнее, чем на Go/Elixir.
- Нужно писать больше инфраструктуры (supervisor, API) вручную.
- Кривая обучения для команды.

## Alternatives considered

- **Go**: проще и быстрее в разработке, хороший стриминговый экосистем
  (go2rtc/mediamtx), но cgo для FFmpeg/ONNX, GC и более медленные пиксели.
- **Elixir**: лучший control plane (OTP/Phoenix), но слабый data plane;
  motion/tensor всё равно уехали бы в Rust/NIF. Гибрид — два языка.
- **Crystal**: нет экосистемы для видео/ML, GC, bus factor.

См. `docs/03-language-choice.md` и `docs/09-elixir-option.md`.
