# 47. Библиотека лиц и sub_label (M8.2)

## Хранение

```
<faces_dir>/<name>/<image>.jpg|png|webp   # обучающие фото (как во Frigate)
<faces_dir>/faces.db                      # эмбеддинги
```

SQLite `face_embeddings`: `id, name, path UNIQUE, embedding BLOB (f32 LE),
created_at`. Путь хранится относительно `faces_dir`, поэтому каталог можно
переносить.

## Синхронизация

`sync_from_dir(library, dir, detector, embedder, config)`:

- для каждого файла в `<name>/`: если путь уже в БД — `skipped`;
- иначе декодирует изображение (`image` crate), находит лица, берёт лицо с
  максимальным score, считает эмбеддинг и пишет в БД;
- нет лица/ошибка декодирования — `failed`;
- в конце `prune_missing` удаляет записи, чьи файлы исчезли.

Запускается один раз при старте runner'а. Лог: `face library synced
added=… skipped=… failed=… removed=…`.

## Сопоставление

`FaceLibrary::classify(embedding, threshold)` — ближайший сосед по
евклидову расстоянию; совпадение, если `distance <= recognition_threshold`
(0.9 по умолчанию). `min_faces` — сколько лиц на событии должны совпасть с
одним именем.

## Runner

При `Started` события (после снапшота), если `face_recognition.enabled`:

1. берётся прямоугольник объекта с margin 10%;
2. YUV→RGB, детекция/выравнивание/эмбеддинг (`recognize_faces`);
3. каждый эмбеддинг классифицируется, выбирается имя с максимумом
   совпадений;
4. `EventManager::set_sub_label`, upsert события в SQLite, публикация
   `update` в WebSocket.

Распознавание выполняется в отдельном потоке на камеру
(`start_face_worker`): камера кладёт кроп в `sync_channel(4)` через
`try_send` (при занятости job отбрасывается) и раз в кадр забирает
результат. Даже многсекундный инференс не останавливает capture/detect.
Детектор и эмбеддер защищены `Mutex`, потому что ONNX-сессии не `Sync`.

Флаги:

```bash
strazh run --config … \
  --faces-dir /media/frigate/clips/faces \
  --face-model /models/facedet.onnx \
  --face-embedding /models/facenet.onnx \
  --face-embedding-kind facenet \
  --face-lib /usr/local/lib/python3.11/dist-packages/sherpa_onnx/lib/libonnxruntime.so
```

`--face-lib` по умолчанию берётся из `--onnx-lib`. Без сборки с
`--features ort-dynamic` флаги лиц приводят к понятной ошибке.

## API

| Маршрут | Ответ |
| --- | --- |
| `GET /api/faces` | `{"alice": ["a.jpg"], …}` |
| `GET /api/sub_labels` | отсортированные имена из событий |
| `GET /api/events?sub_label=alice` | фильтр событий |

`/api/faces` читает `faces.db`; `/api/sub_labels` — таблицу `events`.
`--faces-dir` у `serve` задаёт `face_db_path`.

## Тесты

- БД: вставка/классификация, ближайший сосед, порог, `faces()`, `names()`;
- синхронизация: добавление, повторный запуск → `skipped`, удаление файла →
  `removed`;
- события: `set_sub_label` на активном событии, фильтр `sub_label` в
  `events()`, `sub_labels()`;
- API: `/api/faces`, `/api/sub_labels`, фильтр событий.

## Ограничения

- Нет загрузки/удаления лиц через API (только файлы + рестарт).
- Одна попытка распознавания на событие; Frigate делает несколько.
- `min_faces` считается по лицам в одном кадре, а не по попыткам.
- Blur-фильтр из конфига пока не влияет на уверенность.
- `sub_label` не попадает в MQTT-событие `Started` (придёт следующим
  `update`).

## Ссылки

- `crates/strazh-face/src/library.rs`.
- `docs/46-faces.md`, `docs/42-events-api.md`.
