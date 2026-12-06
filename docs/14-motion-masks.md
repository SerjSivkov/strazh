# 14. Маски motion

## Семантика Frigate

Полигоны маски задаются в координатах detect-кадра (например, 1280×720).
Frigate растеризует их в bitmap, ресайзит к motion-разрешению и обнуляет
замаскированные пиксели **до** сравнения с фоном:

```python
resized_mask = cv2.resize(rasterized_mask, (mw, mh))
self.mask = np.where(resized_mask == 0)
...
resized_frame[self.mask] = 0
```

То есть маска — это «здесь движение игнорировать», а не «здесь искать».

## Реализация в strazh

`strazh-motion::build_mask(entries, detect_width, detect_height, mw, mh)`:

1. координаты каждого полигона масштабируются:
   `x_m = x * mw / detect_width`, `y_m = y * mh / detect_height`;
2. полигон заливается scanline-алгоритмом с правилом even-odd;
3. несколько полигонов объединяются (union);
4. результат — `Vec<bool>` длиной `mw * mh`, где `true` = игнорировать.

`MotionDetector::set_mask_from_config` ставит маску и сбрасывает фон, чтобы
калибровка началась заново.

В цикле `detect` маска применяется один раз на кадр:

```rust
if let Some(mask) = &self.mask {
    for (i, masked) in mask.iter().enumerate() {
        if *masked {
            self.cur[i] = 0;
        }
    }
}
```

## Конфиг

```yaml
cameras:
  gcom_00000034:
    motion:
      mask:
        # строка "x,y,x,y,..."
        - "0,0,640,0,640,720,0,720"
        # или список координат
        - [640, 0, 1280, 0, 1280, 720, 640, 720]
```

Поддерживаются обе формы (`MaskEntry::String` / `MaskEntry::Coords`).
Пустой список = маски нет.

## Проверка

Юнит-тесты в `crates/strazh-motion/src/lib.rs`:

- `mask_scales_and_fills_left_half` — 1280×720 → 320×180, левая половина;
- `full_frame_mask_covers_everything`;
- `empty_mask_is_empty`;
- `set_mask_from_config_ignores_region` — движущийся квадрат в
  замаскированной области не даёт боксов.

Локально:

```bash
cargo test -p strazh-motion
```

## Ограничения

- Нет визуального редактора масок; координаты задаются в YAML.
- Маска влияет только на motion, не на фильтры объектов/зоны.
- Не поддерживаются «дырки» (отдельные внутренние контуры) как XOR;
  несколько полигонов объединяются.
- Растеризация выполняется один раз при старте/обновлении конфига, не на
  каждом кадре.
- Для камер без масок поведение не меняется.

## Зачем это нужно

На сервере камера 34 в тесте давала в среднем 15.6 motion-боксов на кадр —
это шумные зоны (дорога, деревья, отражения). Маски убирают ложные
срабатывания до того, как они попадут в регионы и детектор, и снижают
нагрузку на M4.

## Ссылки

- `docs/11-config.md` — формы `motion.mask`.
- `docs/12-frame-pipeline.md` — где маска применяется в пайплайне.
- Frigate: `frigate/motion/improved_motion.py`, `frigate/util/image.py`
  (`create_mask`).
