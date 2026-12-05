# 23. TFLite-бэкенд: проверка (M4.5)

## Модель Frigate

`/cpu_model.tflite` (4.1 МБ, в контейнере Frigate):

```
input:  normalized_input_image_tensor [1, 320, 320, 3] uint8 (NHWC)
outputs:
  TFLite_Detection_PostProcess   [1, 10, 4]  boxes (ymin, xmin, ymax, xmax)
  TFLite_Detection_PostProcess:1 [1, 10]     classes
  TFLite_Detection_PostProcess:2 [1, 10]     scores
  TFLite_Detection_PostProcess:3 [1]         count
```

Это SSD-модель с встроенным `TFLite_Detection_PostProcess`.

## Попытка tract-tflite

`tract-tflite 0.23.11` не смог загрузить модель:

```
Error: Translating proto model to model
Caused by: Translating proto-op from Tflite into tract op: Operator { ... }
  builtin_options_type: AddOptions,
  builtin_options: AddOptions { fused_activation_function: NONE,
                                pot_scale_int16: true },
```

Модель квантованная (int8), и tract-tflite не поддерживает такой вариант
`ADD` (scale/pot). Дальше загрузка не идёт.

## Что есть в контейнере

```
/usr/local/lib/python3.11/dist-packages/tflite_runtime/
  _pywrap_tensorflow_interpreter_wrapper.so   # Python-расширение
```

`libtensorflowlite_c.so` (C API) нет, поэтому Rust-крейт `tflite`
(который линкуется с C API) без дополнительной библиотеки не соберётся.

## Варианты

1. **Скачать `libtensorflowlite_c.so`** (TensorFlow releases) и
   использовать крейт `tflite` с `load-dynamic`. Плюс: тот же SSD-модель,
   лёгкая (320×320), быстрая. Минус: доп. библиотека в контейнере,
   версия/ABI.
2. **Конвертировать TFLite → ONNX** (`tflite2onnx`) и использовать tract.
   Минус: конвертер может не поддержать `TFLite_Detection_PostProcess`;
   постпроцессинг придётся делать самим (у нас уже есть `parse_ssd6`/NMS).
3. **Python sidecar** с `tflite_runtime` (M4.7): временный мост, не
   rewrite.
4. **Оставить ONNX/tract** как основной путь (YOLOv8n) — выбрано сейчас.

## Решение

Основной бэкенд — **ONNX/tract** (ADR-0008). TFLite отложен: текущая модель
не загружается tract-tflite, а C API в контейнере нет. Вернуться к TFLite
имеет смысл, если ONNX/tract окажется слишком медленным и понадобится
лёгкая SSD-модель 320×320.

## Ссылки

- `docs/21-onnx-detector.md`.
- `architecture/adr-0008-onnx-backend.md`.
- Frigate: `frigate/detectors/plugins/cpu_tfl.py`.
