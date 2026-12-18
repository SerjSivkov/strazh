# ADR-0013: Multiple detectors and camera→detector selection

## Контекст

Сейчас `nvr-core run --detector ...` создаёт **один** детектор на процесс и
использует его для всех камер. Frigate позволяет описать несколько
детекторов в `detectors:` и выбрать, какой из них использует камера через
`camera.detect.detector`. Это нужно для:

- разных моделей на разных камерах (person-детектор на подъездах,
  общий — на остальных);
- разделения нагрузки (ordinal OpenVINO + sidecar Coral);
- постепенной миграции (часть камер на старой модели).

## Решение

1. `NvrConfig.detectors` остаётся `BTreeMap<String, Value>` (как у Frigate),
   но добавляется типизированный доступ:

   ```rust
   pub struct DetectorDef {
       pub name: String,
       pub kind: String,     // cpu | openvino | ort | onnx | sidecar
       pub model: Option<String>,
       pub model_bin: Option<String>,
       pub device: Option<String>,
   }
   ```

2. `DetectConfig` получает поле `detector: Option<String>` — имя из
   `detectors:`. Если не задано — используется глобальный `--detector`.

3. В runner: `HashMap<String, Arc<DetectorShared>>` вместо одного
   `Option<DetectorShared>`. При старте строятся все детекторы, которые
   реально используются камерами; камера берёт свой по имени.

4. CLI `--detector` остаётся как **fallback** по умолчанию. Флаги модели
   (`--model`, `--model-bin`, `--onnx-lib`, `--sidecar-socket`) применяются
   к глобальному детектору, если в конфиге не заданы свои.

5. Если камера ссылается на неизвестный детектор — ошибка валидации
   конфига, а не молчаливый fallback.

## Последствия

- Несколько детекторов = несколько ONNX-сессий в одном процессе; память
  растёт (OpenVINO ~250 МБ на модель). Ограничиваем独特 имена: каждый
  и разделяется между камерами через `Arc`.
- `DetectorShared` уже содержит `Mutex<Box<dyn Detector>>`, поэтому
  разделение безопасно.
- `detect_fps` остаётся per-camera.
- Поведение по умолчанию не меняется: без `detector:` во всех камерах
  работает один глобальный детектор.

## Альтернативы

- Процесс на детектор — сложнее IPC и синхронизация событий.
- Один детектор с переключением модели на кадр — перезагрузка модели
 Rent дороже и нестабильнее.
- Выбор по `labels` — неявно и ломается при одинаковых классах.
