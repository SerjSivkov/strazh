# 58. HTTPS через Traefik (k3s)

`https://strazh.example.com/` обслуживается так же, как
`https://nvr.example.com/`: k3s Traefik терминирует TLS, Service без
селектора указывает на контейнер Strazh на хосте.

## Схема

```
Internet :443
   │
   ▼
Traefik (k3s, svclb на 80/443)
   │  Ingress strazh (websecure, TLS strazh-tls)
   ▼
Service strazh:5001 (ClusterIP, без селектора)
   │
   ▼
Endpoints 192.0.2.29:5001
   │
   ▼
docker container strazh  (0.0.0.0:5001 → 5000)
```

- внутри контейнера API слушает **5000**;
- на хосте опубликован **5001**;
- Traefik проксирует на `192.0.2.29:5001` (внутренний IP ноды).

## Манифесты

`deploy/k8s/strazh.yaml`:

- `Service strazh` + `Endpoints` на `192.0.2.29:5001`;
- `Ingress strazh` — `websecure`, TLS-секрет `strazh-tls`;
- `Ingress strazh-acme` — `web`, путь `/.well-known/acme-challenge`.

`deploy/k8s/webroot.yaml` — busybox `httpd` с hostPath `/var/www/html`
для HTTP-01. Host-nginx на `:8880` из pod-сети недоступен, поэтому
challenge-каталог монтируется в pod.

```bash
kubectl apply -f deploy/k8s/webroot.yaml
kubectl apply -f deploy/k8s/strazh.yaml
```

## Сертификат

HTTP-01 через webroot:

```bash
mkdir -p /var/www/html/.well-known/acme-challenge
certbot certonly --webroot -w /var/www/html \
  -d strazh.example.com --cert-name strazh.example.com \
  --non-interactive --agree-tos

kubectl create secret tls strazh-tls -n default \
  --cert=/etc/letsencrypt/live/strazh.example.com/fullchain.pem \
  --key=/etc/letsencrypt/live/strazh.example.com/privkey.pem \
  --dry-run=client -o yaml | kubectl apply -f -
```

Продление — `/opt/strazh/renew_cert.sh` + cron (ежедневно 04:20):

```bash
certbot renew --cert-name strazh.example.com --non-interactive
# затем обновить secret strazh-tls
```

`certbot renew --dry-run` делает случайную задержку до ~10 минут — это
нормально для non-interactive renewal.

## Проверка

```bash
curl -s https://strazh.example.com/api/version
# {"service":"strazh","version":"0.4.50"}

curl -s https://strazh.example.com/api/stats | head -c 200
```

Сертификат: Let's Encrypt, SAN `strazh.example.com`, действует до
2027-03-06.

## Безопасность (актуально с 0.4.29)

В Strazh встроена **форма входа** (логин/пароль, HttpOnly cookie-сессия,
роли `admin`/`viewer`, CSRF-токен, rate limit, `auth_log`). Включается в
`auth.enabled: true` (или в каноническом конфиге SQLite). API для клиентов
дополнительно принимает `Authorization: Bearer <token>` и HTTP Basic.

**Не вешайте `basicAuth` middleware Traefik на ingress Strazh** — он
перехватывает запросы до формы входа и вызывает нативное окно браузера.
В шаблонном `deploy/k8s/strazh.yaml` аннотация
`traefik.ingress.kubernetes.io/router.middlewares: default-strazh-auth@kubernetescrd`
приведена только как исторический пример и на проде снята.

## Отличия от nvr

- nvr использует DNS-01 с ручным обновлением TXT в reg.ru; для strazh
  выбран HTTP-01 через webroot — продление полностью автоматическое.
- nvr дополнительно проксирует go2rtc на `:1984`; Strazh проксирует
  live-потоки через `--live-url` / `STRAZH_LIVE_URL` (HLS) и отдаёт
  `/api/live/:camera/*path`.

## Ссылки

- `deploy/k8s/strazh.yaml`, `deploy/k8s/webroot.yaml`.
- `docs/57-docker.md`, `docs/56-migration.md`.
