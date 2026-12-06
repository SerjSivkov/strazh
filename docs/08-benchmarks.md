# 08. Методика замеров

## 1. Что измеряем

| Метрика | Зачем |
| --- | --- |
| CPU % на процесс (Frigate) | найти hotspots |
| CPU % на камеру | сравнить конфиги/режимы |
| decode latency / throughput | стоимость декода |
| motion latency (avg/p50/p95) | стоимость Python vs Rust |
| detect latency | инференс + tensor prep |
| dropped/skipped fps | деградация |
| RSS | утечки/пулы |
| segment lag | здоровье записи |
| load average | оверсубскрипция |

## 2. Baseline Frigate

```bash
# per-process CPU из самого Frigate
curl -s http://127.0.0.1:5000/api/stats | jq '.processes'

# 30 секунд per-process
pidstat -p $(pgrep -f 'frigate|ffmpeg' | paste -sd, -) 1 30

# Python-профиль main и detect
py-spy record -o /tmp/main.svg --pid <main_pid> --duration 60
py-spy record -o /tmp/detect.svg --pid <detect_pid> --duration 60

# системный профиль
perf top -p <pid>
```

## 3. Изолированный декод

```bash
# обычный режим
/usr/bin/time -v ffmpeg -hide_banner -loglevel error \
  -i 'https://…/index.m3u8' -t 60 -an \
  -vf fps=5,scale=1280:720 -f null -

# keyframe-only
/usr/bin/time -v ffmpeg -hide_banner -loglevel error \
  -skip_frame nokey -i 'https://…/index.m3u8' -t 60 -an \
  -vf fps=5,scale=1280:720 -f null -

# субпоток (если есть)
/usr/bin/time -v ffmpeg -hide_banner -loglevel error \
  -i 'https://…/low/index.m3u8' -t 60 -an \
  -vf fps=5,scale=640:360 -f null -
```

Смотрите `User time`, `System time`, `Elapsed`, `Maximum resident set size`.

## 4. strazh-bench

```bash
cd /Users/serjsivkov/othersway/strazh
cargo build --release

# синтетика (только motion, без сети)
./target/release/strazh-bench --self-test

# файл (throughput)
./target/release/strazh-bench --input /tmp/strazh-test.mp4 --duration 10 --fps 5

# реальный поток
./target/release/strazh-bench --input 'https://…/index.m3u8' \
  --duration 60 --fps 5 --width 1280 --height 720

# keyframe-only
./target/release/strazh-bench --input 'https://…/index.m3u8' \
  --duration 60 --fps 5 --input-arg=-skip_frame --input-arg=nokey

# JSON для скриптов
./target/release/strazh-bench --input /tmp/strazh-test.mp4 --duration 10 --json
```

`strazh-bench` меряет:
- `decode+read` — время блокирующего чтения кадра из pipe;
- `motion` — время `MotionDetector::detect`;
- `cpu (self)` — user+sys самого Rust-процесса (без ffmpeg-ребёнка).

Для полного CPU используйте `pidstat` по PID ffmpeg (печатается в выводе) или
`/usr/bin/time -v` вокруг всей команды.

## 5. Сравнение Frigate vs strazh

1. Один и тот же поток, один и тот же хост, одна и та же detect-конфигурация.
2. Frigate: снять `/api/stats` и `pidstat` за 60 с.
3. strazh: `strazh-bench` за 60 с + `pidstat` по ffmpeg.
4. Сравнить:
   - суммарный CPU на камеру;
   - motion latency;
   - boxes (количество/площадь) на контрольных клипах;
   - dropped frames.
5. Повторить для режимов: full / keyframe / hwaccel / субпоток.

## 6. Контрольные клипы

Собрать 10–20 клипов по 30–60 с:

- пустая сцена (ночь/день);
- человек входит/выходит;
- машина;
- IR-переключение;
- дождь/снег;
- птицы/деревья;
- толпа.

Для каждого — эталонные боксы/события (вручную или из Frigate). Сравнивать
recall/precision motion и событий.

## 7. Soak-тест

- 7 дней на 13 камерах.
- Метрики: RSS, CPU, dropped, segment lag, рестарты.
- Проверка: нет роста RSS > 5%/сутки, нет пропусков > 30 с, нет рестартов
  > 1/сутки.

## 8. Ожидаемые цифры (ориентир)

| Режим | CPU на 13 камер |
| --- | ---: |
| Frigate сейчас | ~535% |
| Frigate + Phase 0 | ~250–350% |
| strazh, software decode | ~250–350% |
| strazh + keyframe-only | ~150–250% |
| strazh + hwaccel | ~50–120% |

Это не гарантия, а планка для проверки гипотез. Если strazh на software
decode не лучше Frigate — значит, узкое место не в Python, и нужно
сосредоточиться на декоде/железе, а не на языке.

## 9. Ошибки методики

- Сравнивать разные разрешения/fps/детекторы.
- Мерить «средний CPU» по хосту, а не по процессам.
- Забывать про ffmpeg-ребёнка.
- Игнорировать load average и dropped frames.
- Тестировать на пустой сцене (motion почти не работает).
- Делать выводы по 10 секундам.
