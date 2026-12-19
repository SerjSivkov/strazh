# 70. Инцидент: недоступность https://strazh.cloud-basis.ru (2026-12-19)

## Симптом

Сайт не открывался: `curl https://strazh.cloud-basis.ru` → `Connection refused`
(порт 443). Контейнер `strazh` при этом был `healthy`, локально
`http://127.0.0.1:5001/api/version` отвечал 200.

## Причина

Цепочка событий на хосте:

1. Диск `/` заполнился до 96% (build cache Docker 21 GB, неиспользуемые
   образы 20 GB, логи контейнеров 3 GB, journal 4 GB).
2. kubelet k3s включил `DiskPressure` и начал evict'ить pod'ы — накопилось
   ~2880 Evicted pod'ов.
3. Среди вытесненных оказался `svclb-traefik` (klipper-lb) — именно он создаёт
   DNAT с публичных 80/443 на NodePort Traefik (31821/32586).
4. Без svclb на хосте никто не слушал 80/443 → сайт недоступен.
   Traefik pod был Running, ingress-ы на месте, сертификат валиден.

## Лечение

1. `docker builder prune -f`, `docker image prune -a -f` — освобождено ~31 GB.
2. Удалены все Evicted pod'ы (пачками, `kubectl delete pod --force`).
3. Обрезан старый 2.8 GB лог контейнера, `journalctl --vacuum-size=500M`,
   удалены старые backup'ы и образ `kubia` — до 100 GB свободно (>10%).
4. `systemctl restart k3s` — снял `DiskPressure` (True → False),
   svclb пересоздался и перешёл в Running.
5. Проверено: `https://strazh.cloud-basis.ru/` → 200, `/api/version` → JSON,
   `https://nvr.cloud-basis.ru/` → 200. Frigate и strazh-контейнеры не
   перезапускались.

## Уроки / профилактика

- **DiskPressure — главный враг k3s на общем хосте.** Нужно включить
  автоматическую уборку: cron `docker system prune` + ротацию логов.
- Evicted pod'ы не исчезают сами и продолжают давление — их нужно удалять.
-Публичные сервисы (ingress, LB) следует размещать на отдельном хосте или хотя бы
  давать k3s отдельный диск/квоту, чтобы eviction не вытеснял svclb.
- Полезная проверка при «сайт не открывается»:
  ```bash
  kubectl describe node | grep DiskPressure
  kubectl get pods -A | grep -E 'svclb|Evicted'
  ss -tlnp | grep -E ':443|:80 '
  curl -s http://127.0.0.1:5001/api/version   # сам strazh
  ```
