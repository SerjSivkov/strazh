# 16. Hardware decode на сервере: проверка

## Что проверено

```bash
ls -l /dev/dri
ls -l /dev/dri/by-path
lspci | grep -iE 'vga|display|3d'
command -v vainfo && vainfo
docker inspect frigate --format '{{json .HostConfig.Devices}} {{json .HostConfig.DeviceRequests}}'
docker exec frigate ls -l /dev/dri
```

## Результат

| Проверка | Значение |
| --- | --- |
| GPU | **Cirrus Logic GD 5446** (виртуальный VGA) |
| `/dev/dri/card0` | есть, это виртуальный дисплей |
| `vainfo` | не установлен; медиа-движка нет |
| Проброс в контейнер | `Devices=null`, `DeviceRequests=null` |
| `/dev/dri` в контейнере | отсутствует |

Cirrus GD 5446 — это legacy-адаптер виртуальной машины без аппаратного
декодирования H.264/H.265. VAAPI/QSV/NVDEC на нём не заработают, даже если
пробросить `/dev/dri` в контейнер.

## Вывод

На этом сервере **аппаратный декод недоступен**. Единственный рычаг снижения
CPU на декоде — **keyframe-only** для motion-only камер (подтверждено:
5.24× на трёх камерах, `docs/15`). Для приоритетных камер остаётся full
decode, пока не появится GPU/QSV.

## Если появится подходящее железо

Варианты:

1. **Intel N100 / i3-1220P / i5-125H (QSV)** — самый дешёвый путь.
   - пробросить `/dev/dri` в контейнер;
   - `ffmpeg -hwaccel vaapi -hwaccel_device /dev/dri/renderD128 ...`
   - или `-hwaccel qsv`.
2. **NVIDIA** — `-hwaccel cuda`, `--gpus all` в compose.
3. **AMD** — VAAPI (`/dev/dri/renderD128`).

Ожидаемый эффект: декод 13×1080p уходит с CPU почти полностью; остаются
motion, tensor prep, детектор и запись. На QSV это обычно <100% CPU на
13 камер.

## Что уже есть в коде

- `strazh-capture::CaptureConfig.hwaccel: Option<String>` → добавляет
  `-hwaccel <name>` перед `-i`.
- `strazh-bench --hwaccel vaapi` уже работает для проверки.
- `strazh run` пока передаёт `None`: в конфиге Frigate `hwaccel_args` —
  это пресеты (`preset-vaapi` и т.п.), их нужно маппить в аргументы ffmpeg.
  Это M2.6b.
- Автодетект (`/dev/dri`, `nvidia-smi`) — M2.6b.

## Почему не меняем продовый compose сейчас

Проброс `/dev/dri` и смена образа/драйверов — изменение production-стека
Frigate. Это делается отдельным решением, после появления реального
медиа-движка. На текущем Cirrus GD 5446 смысла нет.

## TODO

- [x] M2.6a: проверить hwaccel на сервере — недоступен.
- [ ] M2.6b: реализовать маппинг `hwaccel_args`/автодетект для будущего
  хоста с QSV/NVDEC/VAAPI.
