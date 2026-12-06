# 55. HWaccel-путь для будущего хоста (M2.6b)

На текущем сервере аппаратного декода нет (M2.6a: Cirrus VGA, нет
`/dev/dri/renderD128`). Добавлен путь для хоста с VAAPI/QSV/NVDEC.

## Выбор

```bash
nvr-core run --config … --hwaccel auto
nvr-core run --config … --hwaccel vaapi --hwaccel-device /dev/dri/renderD129
```

`--hwaccel`: `auto` (по умолчанию), `none`, `vaapi`, `qsv`, `cuda`,
`videotoolbox`.

`auto` проверяет:

1. `/dev/nvidia0` → CUDA/NVDEC;
2. `/dev/dri/renderD128` → VAAPI;
3. macOS → VideoToolbox;
4. иначе — программный декод.

## Аргументы FFmpeg

| Бэкенд | Вход | Фильтр |
| --- | --- | --- |
| VAAPI | `-hwaccel vaapi -hwaccel_device <dev> -hwaccel_output_format vaapi` | `hwdownload,format=nv12` |
| QSV | `-hwaccel qsv -hwaccel_output_format qsv` | `hwdownload,format=nv12` |
| CUDA | `-hwaccel cuda -hwaccel_output_format cuda` | `hwdownload,format=nv12` |
| VideoToolbox | `-hwaccel videotoolbox` | — (кадры уже в памяти) |

Фильтр собирается как `<prefix>,fps=…,scale=…:flags=fast_bilinear`, чтобы
`rawvideo` получил системную память. Запись (`-c:v copy`) не затрагивается.

## Проброс устройства

Вне кода: контейнеру нужен доступ к устройству.

```yaml
services:
  nvr-core:
    devices:
      - /dev/dri:/dev/dri        # VAAPI/QSV
    # или
    deploy:
      resources:
        reservations:
          devices:
            - driver: nvidia
              count: 1
              capabilities: [gpu]
```

## Тесты

- `vaapi_args_download_to_system_memory` — аргументы и `hwdownload`;
- `videotoolbox_needs_no_download`;
- `parses_names` — `none`/`vaapi`/`cuda`/неизвестное.

## Ограничения

- На реальном GPU не проверялось — оборудования нет. Путь собран и
  покрыт юнит-тестами, но не валидирован на VAAPI/NVDEC.
- QSV не детектится автоматически (нужен явный `--hwaccel qsv`).
- `hwdownload` добавляет копию GPU→CPU; выигрыш будет меньше, чем при
  полном GPU-пайплайне (декод+scale+инференс на GPU).
- Для 9 motion-only камер keyframe-only остаётся главным рычагом и без
  hwaccel.

## Ссылки

- `crates/nvr-capture/src/hwaccel.rs`.
- `docs/16-hwaccel.md`.
