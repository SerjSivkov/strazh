# 69. Релиз и публикация образа (M12.7)

Исходники: https://github.com/SerjSivkov/strazh
Образ: `ghcr.io/serjsivkov/strazh`

## Как пользователю запустить готовый образ

Не нужно клонировать репозиторий и собирать Rust — достаточно Docker:

```bash
mkdir -p strazh && cd strazh
mkdir -p config models media
# конфиг: возьмите config/config.example.yml из репозитория и поправьте камеры
curl -sLO https://raw.githubusercontent.com/SerjSivkov/strazh/master/config/config.example.yml
mv config.example.yml config/config.yml

docker run -d --name strazh --restart unless-stopped \
  -p 5000:5000 \
  -v "$PWD/config/config.yml:/config/config.yml:ro" \
  -v "$PWD/media:/media/frigate" \
  -v "$PWD/models:/models:ro" \
  ghcr.io/serjsivkov/strazh:latest
```

Если изображение приватное: `docker login ghcr.io -u <user>` с PAT, имеющим
право `read:packages`.

По умолчанию детектор выключен (`STRAZH_DETECTOR=none`) — motion и запись
работают без моделей. Для объектов:

```bash
curl -sLO https://raw.githubusercontent.com/SerjSivkov/strazh/master/scripts/download-models.sh
chmod +x download-models.sh && ./download-models.sh detector
# пересоздайте контейнер с -e STRAZH_DETECTOR=openvino
```

## Как мейнтейнеру выпустить версию

1. Убедиться, что `master` зелёный (CI: fmt/clippy/test/ONNX smoke/Docker build).
2. Обновить `CHANGELOG.md`: перенести пункты `[Unreleased]` в новую версию,
   добавить дату и ссылки.
3. Обновить версию в `Cargo.toml` (workspace `version`) при необходимости.
4. Создать и запушить тег:
   ```bash
   git tag -a v0.1.0 -m "Strazh 0.1.0"
   git push origin v0.1.0
   ```
5. Workflow `.github/workflows/publish.yml` соберёт и опубликует образ в GHCR
   с тегами `0.1.0`, `0.1`, `latest`.
6. Создать GitHub Release с тем же тегом и описанием из CHANGELOG.

Права: workflow использует встроенный `GITHUB_TOKEN` с `packages: write`.
Никаких дополнительных секретов для публикации образа не требуется.

## Ограничения

- Образ собирается только для `linux/amd64` (arm64 не проверен — TODO M15.2).
- Размер образа ~768 МБ (TODO M15.3 — уменьшение).
- Модели не входят в образ по соображениям размера и лицензий.
