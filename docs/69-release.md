# 69. Релиз и публикация образа (M12.7)

Исходники: https://github.com/SerjSivkov/strazh
Образы:
- Docker Hub: `serjsivkov/strazh` (рекомендуемый для пользователей)
- GHCR: `ghcr.io/serjsivkov/strazh`

Оба образа собираются для `linux/amd64` и `linux/arm64` (multiarch manifest),
поэтому `docker run` выбирает нужную архитектуру автоматически.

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
  serjsivkov/strazh:latest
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

## Настройка секретов для Docker Hub

Чтобы образ автоматически выкладывался на Docker Hub по каждому тегу, добавьте
в репозитории GitHub два секрета (Settings → Secrets and variables → Actions):

| Секрет | Значение |
| --- | --- |
| `DOCKERHUB_USERNAME` | `serjsivkov` |
| `DOCKERHUB_TOKEN` | Access Token из https://hub.docker.com/settings/security (право `Read, Write, Delete`) |

Без этих секретов workflow публикует только GHCR (шаг Docker Hub пропускается).
Секреты не попадают в логи и не коммитятся.

## Как мейнтейнеру выпустить версию

1. **Обязательное правило:** перед проставлением тега CI должен быть зелёным
   на коммите, который тегируется (`ci` и `ui-smoke`). Проверить:
   `./scripts/check-ci-green.sh`. Если workflows красные или ещё идут —
   исправить и дождаться success, тег не создавать.
2. Синхронизировать версию ассетов и проверить консистентность:
   `./scripts/sync-asset-version.sh && ./scripts/check-docs.sh`.
   `Cargo.toml`, `ui/index.html` (`?v=X.Y.Z`), `ui/sw.js` (`CACHE`) и
   примеры `/api/version` в docs должны совпадать с будущим тегом.
3. Обновить `CHANGELOG.md`: перенести пункты `[Unreleased]` в новую версию,
   добавить дату и ссылки.
4. Обновить версию в `Cargo.toml` (workspace `version`) при необходимости.
5. Создать и запушить тег:
   ```bash
   git tag -a v0.2.1 -m "Strazh 0.2.1"
   git push origin v0.2.1
   ```
6. Workflow `.github/workflows/publish.yml` соберёт multiarch-образы
   (amd64+arm64) и опубликует их в GHCR и Docker Hub с тегами версии и `latest`.
7. Создать GitHub Release с тем же тегом и описанием из CHANGELOG.

Права: workflow использует встроенный `GITHUB_TOKEN` с `packages: write`.
Никаких дополнительных секретов для публикации образа не требуется.

## Ограничения

- Образ собирается для `linux/amd64` и `linux/arm64`; arm64 пока не проверен
  на реальном железе (TODO M15.2).
- Размер образа уменьшен в M21.2 (multi-stage без Python-wheel-прослойки в runtime).
- Модели не входят в образ по соображениям размера и лицензий.
