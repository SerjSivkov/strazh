# 73. Транскрипция аудио (M13.4)

Strazh может распознавать речь в аудиособытиях и искать по тексту разговоров
через уже существующий семантический поиск.

## Как работает

1. Во время активного аудиособытия (`speech`, `yell`, ...) накапливается PCM
   (16 kHz mono s16) — от начала события до его завершения.
2. При закрытии события накопленный PCM отправляется в HTTP-сайдкар
   транскрипции (Whisper, faster-whisper, sherpa-onnx — что угодно с HTTP API).
3. Распознанный текст сохраняется в `events.data.transcript` и виден:
   - в API: `GET /api/events/{id}` и `/api/events`;
   - в UI: в карточке события и в модальном окне.
4. Если включён `semantic_search`, текст дополнительно эмбеддится тем же
   сайдкаром и индексируется в `event_embeddings` с моделью `semantic`.
   Благодаря этому `/api/events/search?q=...` находит события по содержимому
   разговора наравне со снапшотами.

Ошибки сайдкара не блокируют событие: событие сохраняется и публикуется
даже если транскрипция недоступна.

## Конфиг

```yaml
transcription:
  enabled: true
  url: http://whisper-sidecar:8080/transcribe
  language: ru          # пусто = автоопределение
  labels: [speech]      # пусто = все аудио-события
  timeout_secs: 30

# обязательно включите аудио и хотя бы одну аудио-камеру
audio:
  enabled: true
  listen: [speech, yell]
  classifier_url: http://classifier:8080/classify   # опционально

# для поиска по тексту разговоров
semantic_search:
  enabled: true
  url: http://embed-sidecar:8080/embed
```

## Протокол сайдкара

Запрос:

```json
POST /transcribe
{
  "audio_base64": "<s16le PCM, base64>",
  "sample_rate": 16000,
  "language": "ru",
  "camera": "gcom_00000034",
  "label": "speech",
  "event_id": "1766217600.000000-speech"
}
```

Ответ (любой из двух вариантов):

```json
{"text": "привет, это тест"}
```
или
```json
{"transcript": "привет, это тест"}
```

## Пример sidecar на faster-whisper

```python
from fastapi import FastAPI
from pydantic import BaseModel
import base64, io, numpy as np, soundfile as sf
from faster_whisper import WhisperModel

model = WhisperModel("small", device="cpu", compute_type="int8")
app = FastAPI()

class Req(BaseModel):
    audio_base64: str
    sample_rate: int = 16000
    language: str = ""

@app.post("/transcribe")
def transcribe(req: Req):
    pcm = base64.b64decode(req.audio_base64)
    samples = np.frombuffer(pcm, dtype="<i2").astype("float32") / 32768.0
    buf = io.BytesIO()
    sf.write(buf, samples, 16000, format="WAV", subtype="PCM_16")
    segments, _ = model.transcribe(buf, language=req.language or None)
    return {"text": " ".join(s.text.strip() for s in segments)}
```

## Ограничения

- Транскрипция запускается только по завершении аудиособытия; для непрерывной
  речи событие должно закрываться (`audio.max_not_heard`), иначе буфер растёт.
- Большой буфер PCM (длинная речь) увеличивает тело запроса — при необходимости
  ограничьте `max_not_heard` в конфиге аудио.
- Без `semantic_search` текст сохраняется в событии, но полнотекстовый поиск
  по нему недоступен (только просмотр события).
