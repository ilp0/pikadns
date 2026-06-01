# pikadns

[![ci](https://github.com/ilp0/pikadns/actions/workflows/ci.yml/badge.svg)](https://github.com/ilp0/pikadns/actions/workflows/ci.yml)
[![license: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

DNS records on the fly. Visit `app.10.0.0.1.pika.example.com` and pikadns mints an
A record for `10.0.0.1` in Cloudflare, then redirects you there. No traffic is
proxied — pikadns only creates the record.

The IP can use dots or dashes: `app.10.0.0.1...` or `app.10-0-0-1...`.

## How it works

1. A wildcard `*.pika.example.com` A record points at the pikadns server.
2. A request for any name reaches pikadns, which parses the IP from the `Host`
   header and upserts the matching A record via the Cloudflare API.
3. pikadns `302`s to the same name, which now resolves straight to the target IP.

## Run

```sh
cp .env.example .env   # fill in CF_API_TOKEN, CF_ZONE_ID, PIKA_BASE
set -a; . ./.env; set +a
cargo run
```

```sh
curl -H 'Host: app.10.0.0.1.pika.example.com' localhost:8080/?json
# {"action":"created","ip":"10.0.0.1","name":"app.10.0.0.1.pika.example.com"}
```

## Config

| Env            | Default | Purpose                       |
| -------------- | ------- | ----------------------------- |
| `CF_API_TOKEN` | —       | Cloudflare token, `DNS:Edit`  |
| `CF_ZONE_ID`   | —       | Zone ID for the base domain   |
| `PIKA_BASE`    | —       | Base domain, e.g. `pika.x.com`|
| `TTL`          | `300`   | A record TTL                  |
| `PORT`         | `8080`  | Listen port                   |

## Docker

```sh
docker run -p 8080:8080 \
  -e CF_API_TOKEN=... -e CF_ZONE_ID=... -e PIKA_BASE=pika.example.com \
  ghcr.io/ilp0/pikadns:latest
```

## Deploy (Kubernetes)

Edit the image and domains in `deploy/k8s.yaml`, then:

```sh
kubectl -n pikadns create secret generic pikadns \
  --from-literal=CF_API_TOKEN=<token> \
  --from-literal=CF_ZONE_ID=<zone-id>
kubectl apply -f deploy/k8s.yaml
```

One-time DNS setup: a wildcard `*.pika.example.com` A record pointing at the
cluster ingress (DNS-only, not proxied).

## Security

pikadns is **unauthenticated** — anyone who can reach it can mint A records in
your zone (the point of the tool). Run it on a trusted network or behind an auth
layer (e.g. Cloudflare Access). It does not restrict target IPs, so it will
happily create records pointing at private ranges; that is intended for internal
use. Don't expose it openly without rate limiting / access control.

## License

MIT
