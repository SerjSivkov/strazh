# 18. Tensor prep (M4.2)

`strazh-detect::prepare_tensor(frame, region, spec)` превращает регион
YUV420p-кадра в тензор модели без OpenCV:

1. кроп региона с прижатием к кадру;
2. YUV420p → RGB (BT.601 limited range);
3. билинейный resize до `spec.width × spec.height`;
4. упаковка в NHWC/NCHW, `u8`/`f32`, RGB/BGR.

## InputSpec

```rust
InputSpec {
    width: 300,
    height: 300,
    layout: Layout::Nhwc,
    pixel_format: ModelPixelFormat::Bgr,
    dtype: DType::U8,
}
```

Типичные конфигурации:

| Модель | Размер | Layout | Формат | DType |
| --- | --- | --- | --- | --- |
| Frigate CPU TFLite (SSDLite) | 300×300 | NHWC | BGR | U8 |
| YOLOv8 ONNX | 640×640 | NCHW | RGB | F32Normalized |
| OpenVINO SSD | 300×300 | NCHW | BGR | U8/F32 |

## YUV → RGB

Используется BT.601 limited range (как `cv2.COLOR_YUV2RGB_I420`):

```
C = Y - 16; D = U - 128; E = V - 128
R = clamp((298*C + 409*E + 128) >> 8)
G = clamp((298*C - 100*D - 208*E + 128) >> 8)
B = clamp((298*C + 516*D + 128) >> 8)
```

Chroma берётся с шагом 2 (`x/2`, `y/2`). Регион прижимается к кадру; если
он частично вне кадра, внешняя часть отбрасывается (чёрного padding пока
нет).

## Resize

Билинейная интерполяция с `(dst + 0.5) * scale - 0.5` — стандартная
центровка. Для каждого канала отдельно, с округлением и clamp 0..255.

## Упаковка

- NHWC: `index = (y*W + x)*3 + c`, shape `[1,H,W,3]`;
- NCHW: `index = c*H*W + y*W + x`, shape `[1,3,H,W]`;
- `DType::U8` — 0..255;
- `DType::F32Normalized` — `value / 255`;
- `DType::F32` — `value` (Frigate `float_denorm`).

BGR меняет местами R и B при упаковке.

## Тесты

15 тестов в `crates/strazh-detect`:

- серый кадр остаётся серым;
- левая половина чёрная, правая белая;
- NCHW: три плоскости;
- BGR: красный становится синим;
- `f32` normalized в 0..1;
- регион за границей кадра не паникует.

## Ограничения

- Только YUV420p на входе; NV12/RGB24 — позже.
- Нет SIMD; билинейный resize — скалярный. Для 320×320 это ~100k пикселей,
  на практике <1 мс; замерим в M4.8.
- Нет padding для регионов за кадром.
- Нет YUV-входа для моделей, которые его принимают.

## Ссылки

- Frigate: `frigate/util/object.py` (`create_tensor_input`),
  `frigate/util/image.py` (`yuv_region_2_rgb`).
- `crates/strazh-detect/src/tensor.rs`.
- ADR-0005: совместимость с Frigate.
