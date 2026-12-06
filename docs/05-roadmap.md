# 05. План переписывания

Оценки — для 1–2 разработчиков, знакомых с Rust на уровне «читаю/пишу», но без
опыта NVR. Это ориентиры, не обещания. Каждая фаза заканчивается измеримым
критерием; если критерий не достигнут — не идём дальше.

## Обзор

| Фаза | Срок | Цель | Результат |
| --- | ---: | --- | --- |
| 0. Baseline + quick wins | 1–2 нед | Понять, где CPU, и снять сливки | Замеры, конфиг, −30–50% CPU |
| 1. MVP core | 6–10 нед | 4 приоритетные камеры: decode → motion → detect → track → record → API | Работает параллельно с Frigate |
| 2. Лица + зоны + review | 4–6 нед | Паритет по «Лицам» и событиям | Приложение видит лица/события |
| 3. Миграция 13 камер | 4–8 нед | Motion-only камеры, ретеншн, VOD, отказоустойчивость | Frigate выключен |
| 4. Паритет/опции | 3–6 мес | Birdseye, LPR, аудио, PTZ, UI | По желанию |

**Итого до выключения Frigate для вашего сценария: ~4–6 месяцев.**
Полный паритет с Frigate — 12–18 месяцев.

---

## Phase 0. Baseline и быстрые победы (1–2 недели)

### Задачи

1. Снять baseline:
   - `/api/stats` по процессам;
   - `pidstat` 30–60 с;
   - `py-spy record` для main и detect;
   - отдельный замер ffmpeg для одной камеры (обычный и `-skip_frame nokey`);
   - проверить master-playlist камер на субпотоки.
2. Применить quick wins из `docs/02-cpu-hotspots.md`:
   - `birdseye.enabled: false`;
   - `-skip_frame nokey` для 9 motion-only камер;
   - субпоток для detect, если есть;
   - `-threads 1` для 1 fps камер;
   - проверить hwaccel (`/dev/dri`, `vainfo`);
   - при возможности — Coral/OpenVINO.
3. Повторить замер, сравнить.
4. Зафиксировать решение: нужен ли rewrite, в каком объёме.

### Критерии выхода

- Есть таблица «компонент → CPU до/после».
- CPU после quick wins ≤ 350% (цель), load < 12.
- Запись/детекция не деградировали (проверить 24 ч).
- Решение по rewrite задокументировано.

### Риск

Quick wins могут не дать ожидаемого: камеры могут не иметь субпотоков, GOP
может быть длинным, keyframe-only может пропускать события. Тогда —
переходить к Phase 1, но с реалистичным ожиданием: rewrite даст в основном
устранение Python-оверхеда.

---

## Phase 1. MVP core (6–10 недель)

### Scope

4 приоритетные камеры (34/40/44/92), detect person 5 fps, непрерывная запись,
снапшоты, события, минимальный API для приложения. Без лиц, зон, review,
birdseye, UI.

### Задачи

1. **Каркас** (1 нед):
   - workspace, конфиг (serde_yaml), логирование, ошибки, CI.
2. **Capture/decode** (2 нед):
   - libav* в процессе (ffmpeg-next/rsmpeg): HLS, decode, scale, hwaccel;
   - пул кадров, `Arc<Frame>`;
   - reconnect/watchdog;
   - режимы `full`/`keyframe`/`passthrough`.
3. **Motion** (1 нед):
   - перенести `strazh-motion` в пайплайн, маски, метрики;
   - сравнить боксы с Frigate на тех же записях.
4. **Detect** (2 нед):
   - регионы, tensor prep, ONNX Runtime (CPU) или TFLite;
   - модель 320×320 (ssdlite/mobilenet или ваша текущая);
   - NMS, фильтры объектов.
5. **Track** (1 нед):
   - IOU+Kalman, stationary, id.
6. **Record** (2 нед):
   - remux в fMP4-сегменты, путь Frigate, SQLite-индекс, ретеншн;
   - `mode: all` для приоритетных.
7. **Events/API** (2 нед):
   - события person, снапшоты, MQTT;
   - `/api/config`, `/api/stats`, `/api/events`,
     `/api/{cam}/recordings/summary`,
     `/api/{cam}/recordings/{ts}/snapshot.jpg`;
   - preview frames, VOD/clip — минимум для приложения.
8. **Параллельный запуск** (1 нед):
   - strazh на 1–2 камерах рядом с Frigate;
   - сравнение CPU, latency, качества.

### Критерии выхода

- 4 камеры, 5 fps, person, запись 24/7, снапшоты.
- CPU на 4 камеры ≤ 50% от Frigate на тех же камерах (без hwaccel).
- Нет пропусков сегментов > 30 с за 72 ч.
- Приложение показывает live (через go2rtc), записи, события.
- Motion boxes совпадают с Frigate в пределах разумного (ручная проверка
  на 20 клипах).

### Что можно упростить

- Только HLS (ваш случай), без RTSP/WebRTC на входе.
- Только person.
- Только ONNX/TFLite CPU.
- Без UI.
- Без лиц/зон/review.

---

## Phase 2. Лица, зоны, review (4–6 недель)

### Задачи

1. Face detection + embedding (ONNX FaceNet/ArcFace) на CPU/GPU.
2. Face library: хранение эмбеддингов, обучение, `sub_label`.
3. Зоны, фильтры, loitering, stationary — как в Frigate.
4. Review items, severity, notifications.
5. Preview-сегменты для таймлайна приложения.
6. MQTT-топики событий/лиц — для HA.
7. API: `/api/events?label=person`, `/api/sub_labels`,
   `/api/faces`, review.

### Критерии выхода

- Приложение «Лица» показывает имя, время, камеру.
- События приходят в MQTT/HA.
- Таймлайн скраббится через preview frames.
- Face latency/CPU приемлемы (замерить; при необходимости — отдельный хост).

---

## Phase 3. Миграция 13 камер (4–8 недель)

### Задачи

1. Motion-only камеры: `keyframe` decode, `mode: motion`, ретеншн 1 день.
2. VOD/HLS для архива (`/api/vod/...`), clip.mp4, export.
3. Retention/cleanup, disk guard.
4. Auth (опционально), TLS за reverse proxy.
5. Prometheus, stats, notices.
6. Отказоустойчивость: watchdog, backoff, supervisor.
7. Постепенный cutover: 4 → 8 → 13 камер.
8. 2 недели параллельной работы, затем отключение Frigate.

### Критерии выхода

- 13 камер, 24/7, без пропусков записи.
- CPU ≤ целевого (см. Phase 0).
- Приложение работает без изменений.
- Откат на Frigate проверен (каталог/БД сохранены).
- Нет рестартов > 1 раза в сутки.

---

## Phase 4. Паритет и опции (3–6 месяцев)

По необходимости:

- birdseye (если нужен);
- LPR, аудио, custom classification;
- semantic search, GenAI;
- PTZ/ONVIF autotracking;
- веб-UI (или совместимость с Frigate UI);
- дополнительные детекторы (Hailo/DeepX/MemryX) через sidecar;
- multi-instance/кластер.

Это не блокирует выключение Frigate.

---

## График (ориентир)

```
Недели:  1   2   3   4   5   6   7   8   9  10  11  12  13  14  15  16  17  18  19  20  21  22  23  24
Phase 0 ██
Phase 1     ██████████████████████████████████████
Phase 2                                         ████████████████████████
Phase 3                                                                 ██████████████████████████████████
```

## Роли

- **Rust-разработчик** (основной): capture/decode, motion, detect, track,
  record, API.
- **Интегратор/DevOps** (0.3–0.5): Docker, NAS/VM, go2rtc, nginx, MQTT,
  мониторинг, миграция.
- **QA/владелец** (0.2): проверка записей, лиц, событий, приложения.

## Decision gates

| Gate | Когда | Вопрос |
| --- | --- | --- |
| G0 | конец Phase 0 | Хватает ли quick wins? Нужен ли rewrite? |
| G1 | конец Phase 1 | MVP стабилен и экономит CPU? Продолжать? |
| G2 | конец Phase 2 | Лица/события устраивают? Мигрировать все камеры? |
| G3 | конец Phase 3 | Frigate можно выключать? |

## Что не делать

- Не начинать с UI.
- Не переписывать go2rtc/FFmpeg.
- Не поддерживать все детекторы сразу.
- Не делать «полный Frigate» до первого cutover.
- Не мигрировать все 13 камер одним шагом.
