# 29. Снапшоты событий (M5.4)

JPEG-снапшот объекта при старте события. Тот же файл используется как
thumbnail.

## Что делает

1. Берёт `event.data.rect` (пиксели detect-кадра).
2. Расширяет на `margin` (10% длинной стороны) и прижимает к кадру.
3. Кроп YUV420p → RGB (тот же код, что tensor prep).
4. Кодирует JPEG (`jpeg-encoder`, quality 85).
5. Пишет в `<snapshot_dir>/<camera>-<event_id>.jpg`.

## CLI

```bash
strazh run --config /config/config.yml \
  --camera gcom_00000040 \
  --duration 60 \
  --detector openvino \
  --model /openvino-model/ssdlite_mobilenet_v2.xml \
  --model-bin /openvino-model/ssdlite_mobilenet_v2.bin \
  --snapshot-dir /media/frigate/clips
```

Без `--snapshot-dir` снапшоты не пишутся.

## Событие

```rust
Event {
    has_snapshot: true,
    snapshot_path: Some("/media/frigate/clips/cam-10.000000-cam-1.jpg"),
    ...
}
```

`EventManager::mark_snapshot(event_id, path)` выставляет `has_snapshot` и
`snapshot_path`.

## Интеграция

В runner на `EventChangeKind::Started`:

```rust
let path = save_snapshot(&frame, event.data.rect, &event.id, &camera.name, &config)?;
event_manager.mark_snapshot(&event.id, path.display().to_string());
```

Ошибки снапшота логируются и не роняют камеру.

## Тесты

2 теста:

- JPEG пишется, начинается с `FF D8` (SOI marker);
- margin у края кадра не выходит за границы.

## Ограничения

- Отдельного thumbnail (уменьшенной копии) нет — используется тот же JPEG.
- Нет retention/очистки — M6.
- Нет записи в БД/API — M6/M7.
- Снапшот делается только на старте события; «лучший кадр» (как в
  Frigate) — позже.
- Если объект стоит у края, кроп будет меньше из-за clamp.

## Ссылки

- `crates/strazh-events/src/snapshot.rs`.
- `crates/strazh-detect/src/tensor.rs` (`crop_yuv_to_rgb`).
- `docs/28-events.md`.
