# 41. API: preview frames (M7.4)

Два маршрута для таймлайна:

```
GET /api/preview/{camera}/start/{start}/end/{end}/frames
GET /api/preview/{camera}/{ts}.jpg
```

## Список кадров

Ответ — массив объектов:

```json
[
  {"time": 1764890000.0, "frame": "/api/preview/cam/1764890000.000.jpg"}
]
```

- кадры берутся из `list_frames(preview_dir, camera, start, end)` (M6.5);
- сортировка по времени;
- `end < start` → 400;
- API без `--preview-dir` → 503.

## Сам кадр

`/api/preview/{camera}/{ts}.jpg`:

- имя обязано заканчиваться на `.jpg`, `ts` парсится как `f64`;
- путь строится через `frame_path()` — никакой конкатенации
  пользовательской строки, path traversal невозможен;
- файл читается `tokio::fs`, ответ `image/jpeg` с
  `Cache-Control: private, max-age=60`;
- нет файла → 404.

## Отличие от Frigate

Frigate 0.18/0.19 хранит плоские `preview_<cam>-<ts>.webp` и возвращает
массив имён файлов; кадры отдаёт nginx. У нас — по дням и JPEG, поэтому
API возвращает `{time, frame}` с готовым URL. Если понадобится
совместимость с существующим UI, добавим режим «список имён» и
WebP-энкодер.

## Тесты

`preview_frames_are_listed_and_served`: запись кадра через
`PreviewWriter`, затем список по диапазону (1 кадр, корректный URL) и
загрузка самого JPEG (200, `image/jpeg`, непустое тело).

## Ссылки

- `crates/strazh-record/src/preview.rs`.
- `docs/37-preview.md`, `docs/38-api.md`.
