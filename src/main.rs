use std::env;
use std::net::{Ipv4Addr, SocketAddr};

use axum::http::{header, HeaderMap, StatusCode, Uri};
use axum::response::{Html, IntoResponse, Json, Redirect, Response};
use axum::routing::get;
use axum::{extract::State, Router};
use serde_json::{json, Value};

#[derive(Clone)]
struct Config {
    token: String,
    zone: String,
    base: String,
    ttl: u32,
}

/// Pull the target IP out of a hostname like `app.10.0.0.1.pika.example.com`
/// or `app.10-0-0-1.pika.example.com`. Returns `(fqdn, ip)`.
fn parse_host(host: &str, base: &str) -> Option<(String, String)> {
    let host = host.split(':').next()?.trim().to_lowercase();
    let host = host.trim_end_matches('.');
    let suffix = format!(".{base}");
    if host == base || !host.ends_with(&suffix) {
        return None;
    }
    let sub = &host[..host.len() - suffix.len()];
    let parts: Vec<&str> = sub.split('.').collect();
    let last = parts.last()?;

    let (octets, labels): (Vec<&str>, &[&str]) = if last.contains('-') {
        (last.split('-').collect(), &parts[..parts.len() - 1])
    } else if parts.len() >= 4 {
        (parts[parts.len() - 4..].to_vec(), &parts[..parts.len() - 4])
    } else {
        return None;
    };

    if octets.len() != 4 {
        return None;
    }
    let mut ip = [0u8; 4];
    for (slot, o) in ip.iter_mut().zip(&octets) {
        if o.is_empty() || o.len() > 3 || !o.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *slot = o.parse().ok()?;
    }

    // Every label before the IP must be a valid DNS label. This also keeps the
    // returned fqdn free of characters that could break out into HTML or the
    // redirect authority, so it is safe to reflect.
    let label_ok =
        |l: &&str| !l.is_empty() && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    if !labels.iter().all(label_ok) {
        return None;
    }

    Some((host.to_string(), Ipv4Addr::from(ip).to_string()))
}

/// Create or update the A record in Cloudflare. Idempotent.
async fn upsert(cfg: &Config, name: &str, ip: &str) -> Result<&'static str, String> {
    let http = reqwest::Client::new();
    let url = format!(
        "https://api.cloudflare.com/client/v4/zones/{}/dns_records",
        cfg.zone
    );
    let body =
        json!({ "type": "A", "name": name, "content": ip, "ttl": cfg.ttl, "proxied": false });

    let existing = http
        .get(&url)
        .bearer_auth(&cfg.token)
        .query(&[("type", "A"), ("name", name)])
        .send()
        .await
        .map_err(|e| e.to_string())?
        .json::<Value>()
        .await
        .map_err(|e| e.to_string())?;

    let (req, action) = match existing["result"].as_array().and_then(|r| r.first()) {
        Some(rec) if rec["content"] == json!(ip) => return Ok("exists"),
        Some(rec) => {
            let id = rec["id"].as_str().unwrap_or_default();
            (http.put(format!("{url}/{id}")), "updated")
        }
        None => (http.post(&url), "created"),
    };

    let resp = req
        .bearer_auth(&cfg.token)
        .json(&body)
        .send()
        .await
        .map_err(|e| e.to_string())?
        .json::<Value>()
        .await
        .map_err(|e| e.to_string())?;

    if resp["success"] == json!(true) {
        Ok(action)
    } else {
        Err(format!("cloudflare rejected the write: {}", resp["errors"]))
    }
}

async fn handle(State(cfg): State<Config>, headers: HeaderMap, uri: Uri) -> Response {
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");

    let Some((fqdn, ip)) = parse_host(host, &cfg.base) else {
        return Html(landing(&cfg.base)).into_response();
    };

    let action = match upsert(&cfg, &fqdn, &ip).await {
        Ok(a) => a,
        Err(e) => {
            eprintln!("upsert {fqdn} -> {ip} failed: {e}");
            return (StatusCode::BAD_GATEWAY, "dns update failed\n").into_response();
        }
    };

    let query = uri.query().unwrap_or("");
    if query.contains("json") {
        return Json(json!({ "action": action, "name": fqdn, "ip": ip })).into_response();
    }
    // Loop guard: if DNS still resolves the name to us, show a page instead of redirecting forever.
    if query.contains("_pika") {
        return Html(format!(
            "<h1>pikadns</h1><p><code>{fqdn}</code> &rarr; <code>{ip}</code> ({action})</p>"
        ))
        .into_response();
    }
    Redirect::to(&format!("//{fqdn}/?_pika=1")).into_response()
}

fn landing(base: &str) -> String {
    format!(
        "<h1>pikadns</h1><p>Visit <code>&lt;name&gt;.&lt;ip&gt;.{base}</code> to mint an A record.</p>\
         <p>e.g. <code>app.10.0.0.1.{base}</code> or <code>app.10-0-0-1.{base}</code></p>"
    )
}

#[tokio::main]
async fn main() {
    let cfg = Config {
        token: env::var("CF_API_TOKEN").expect("CF_API_TOKEN is required"),
        zone: env::var("CF_ZONE_ID").expect("CF_ZONE_ID is required"),
        base: env::var("PIKA_BASE").expect("PIKA_BASE is required (e.g. pika.example.com)"),
        ttl: env::var("TTL")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(300),
    };
    let port: u16 = env::var("PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(8080);

    let app = Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .fallback(handle)
        .with_state(cfg);

    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    let listener = tokio::net::TcpListener::bind(addr).await.unwrap();
    println!("pikadns listening on {addr}");
    axum::serve(listener, app).await.unwrap();
}

#[cfg(test)]
mod tests {
    use super::parse_host;

    const BASE: &str = "pika.example.com";

    #[test]
    fn dotted_ip_with_label() {
        let (fqdn, ip) = parse_host("app.10.0.0.1.pika.example.com", BASE).unwrap();
        assert_eq!(fqdn, "app.10.0.0.1.pika.example.com");
        assert_eq!(ip, "10.0.0.1");
    }

    #[test]
    fn dashed_ip_with_label() {
        let (_, ip) = parse_host("app.10-0-0-1.pika.example.com", BASE).unwrap();
        assert_eq!(ip, "10.0.0.1");
    }

    #[test]
    fn multi_label_prefix() {
        let (_, ip) = parse_host("a.b.10.0.0.1.pika.example.com", BASE).unwrap();
        assert_eq!(ip, "10.0.0.1");
    }

    #[test]
    fn bare_ip_no_label() {
        let (_, ip) = parse_host("10.0.0.1.pika.example.com", BASE).unwrap();
        assert_eq!(ip, "10.0.0.1");
    }

    #[test]
    fn strips_port_and_case() {
        let (_, ip) = parse_host("APP.10.0.0.1.pika.example.com:443", BASE).unwrap();
        assert_eq!(ip, "10.0.0.1");
    }

    #[test]
    fn rejects_base_and_garbage() {
        assert!(parse_host("pika.example.com", BASE).is_none());
        assert!(parse_host("app.999.0.0.1.pika.example.com", BASE).is_none());
        assert!(parse_host("app.10.0.0.pika.example.com", BASE).is_none());
        assert!(parse_host("example.com", BASE).is_none());
    }

    #[test]
    fn rejects_unsafe_label_chars() {
        // would otherwise reflect into HTML / the redirect authority
        assert!(parse_host("<script>.10.0.0.1.pika.example.com", BASE).is_none());
        assert!(parse_host("a/b.10.0.0.1.pika.example.com", BASE).is_none());
        assert!(parse_host("a@b.10.0.0.1.pika.example.com", BASE).is_none());
    }

    #[test]
    fn normalizes_octets() {
        let (_, ip) = parse_host("app.010.0.0.1.pika.example.com", BASE).unwrap();
        assert_eq!(ip, "10.0.0.1");
        assert!(parse_host("app.+1.0.0.1.pika.example.com", BASE).is_none());
    }
}
