# 49. Sidecar-детектор (M4.7)

Детектор в отдельном процессе (Coral/Hailo/DeepX или любой сервис) через
Unix-сокет. См. [ADR-0011](../architecture/adr-0011-detector-sidecar.md).

## Использование

```bash
strazh run --config … --detector sidecar \
  --sidecar-socket /run/strazh/detector.sock \
  --confidence 0.4
```

Спецификация входа фиксирована: 640×640, NHWC, RGB, `u8`. Заголовок
запроса сообщает её sidecar'у, поэтому сервер может привести тензор к
своему формату.

## Протокол

```text
request:  "NVRD" | version=1 u8 | header_len u32 LE | header JSON | tensor
response: status u8 (0 ok, 1 error) | body_len u32 LE | body JSON
```

Заголовок:

```json
{"version":1,"width":640,"height":640,"layout":"nhwc",
 "pixel_format":"rgb","dtype":"u8","shape":[1,640,640,3],"bytes":1228800}
```

Ответ:

```json
{"detections":[
  {"class_id":0,"score":0.91,"ymin":0.12,"xmin":0.30,"ymax":0.80,"xmax":0.55}
]}
```

- координаты нормализованы к региону;
- `class_id` — индекс класса модели (0 = person для COCO-моделей);
- `score < confidence` отбрасывается клиентом;
- ошибка: `status=1`, тело `{"error":"…"}`.

## Минимальный сервер (Python)

```python
import json, socket, struct
from pathlib import Path

path = Path("/run/strazh/detector.sock")
path.unlink(missing_ok=True)
server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
server.bind(str(path))
server.listen(4)

while True:
    conn, _ = server.accept()
    with conn:
        assert conn.recv(4) == b"NVRD"
        version = conn.recv(1)[0]
        header_len = struct.unpack("<I", conn.recv(4))[0]
        header = json.loads(conn.recv(header_len))
        payload = b""
        while len(payload) < header["bytes"]:
            payload += conn.recv(header["bytes"] - len(payload))

        detections = run_accelerator(payload, header)  # ваш код
        body = json.dumps({"detections": detections}).encode()
        conn.sendall(b"\x00" + struct.pack("<I", len(body)) + body)
```

## Клиент

`strazh_detect::SidecarDetector`:

```rust
let spec = InputSpec { width: 640, height: 640, layout: Layout::Nhwc,
                       pixel_format: ModelPixelFormat::Rgb, dtype: DType::U8 };
let detector = SidecarDetector::new("/run/strazh/detector.sock", spec, 0.4);
```

- проверяет shape тензора до отправки;
- таймауты чтения/записи 30 с (`with_timeout` для изменения);
- соединение на запрос; ошибки сокета/JSON → `DetectorError::Inference`.

## Тесты

3 теста на `UnixListener`-моке: передача тензора и разбор детекций
(фильтр по confidence), ошибка sidecar, неверный shape без подключения.

## Ограничения

- Только Unix (cfg(unix)); Windows-пайп не реализован.
- Нет persistent connection и батчинга.
- Нет проверки версии протокола на сервере (клиент шлёт `version=1`).
- Реальные Coral/Hailo/DeepX не проверялись — нет оборудования; протокол
  покрыт мок-сервером.

## Ссылки

- `crates/strazh-detect/src/sidecar.rs`.
- `architecture/adr-0011-detector-sidecar.md`.
