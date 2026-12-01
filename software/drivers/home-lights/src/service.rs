//! Plain-HTTP client for the home lights service (`GET /api/lamps`, `GET /api/presets`,
//! `POST /api/lamps/{lamp}`, `POST /api/lamps/{lamp}/preset/{preset}`).

use crate::home_lights_proto::{Lamp, PowerChange, Preset, SetLamp};
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::{Method, Request, StatusCode, Uri, header};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::time::Duration;

/// The service answers in ~30 ms on the home network; a lamp that is slow to reply
/// can take a few seconds.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

/// Longest error text kept from a service reply.
const MAX_ERROR_LEN: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceUrl(String);

impl ServiceUrl {
    pub fn parse(url: &str) -> Result<Self, String> {
        let url = url.trim().trim_end_matches('/');
        if url.starts_with("https://") {
            return Err(format!(
                "'{url}': https is not supported, use the service's plain http address"
            ));
        }
        if !url.starts_with("http://") || url.len() <= "http://".len() {
            return Err(format!("'{url}' must start with http://"));
        }
        let uri: Uri = format!("{url}/health")
            .parse()
            .map_err(|e| format!("'{url}' is not a valid URL: {e}"))?;
        if uri.query().is_some() || uri.path() != "/health" {
            return Err(format!(
                "'{url}' must be the service address only, without a path"
            ));
        }
        Ok(Self(url.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn join(&self, path: &str) -> Result<Uri, String> {
        format!("{}{}", self.0, path)
            .parse()
            .map_err(|e| format!("bad request URL: {e}"))
    }
}

/// Lamp and preset ids go into the URL path, so only plain ids are allowed.
pub fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with('.')
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
}

#[derive(Debug, Deserialize)]
struct LampJson {
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    room: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    ct_min: Option<u32>,
    #[serde(default)]
    ct_max: Option<u32>,
    #[serde(default)]
    online: Option<bool>,
    #[serde(default)]
    power: Option<bool>,
    #[serde(default)]
    brightness: Option<u32>,
    #[serde(default)]
    ct: Option<u32>,
    #[serde(default)]
    error: Option<Value>,
}

impl From<LampJson> for Lamp {
    fn from(lamp: LampJson) -> Self {
        Lamp {
            id: lamp.id,
            name: lamp.name.unwrap_or_default(),
            room: lamp.room.unwrap_or_default(),
            model: lamp.model.unwrap_or_default(),
            ct_min: lamp.ct_min.unwrap_or_default(),
            ct_max: lamp.ct_max.unwrap_or_default(),
            online: lamp.online.unwrap_or(false),
            power: lamp.power.unwrap_or(false),
            brightness: lamp.brightness.unwrap_or_default(),
            ct: lamp.ct.unwrap_or_default(),
            error: match lamp.error {
                None | Some(Value::Null) => String::new(),
                Some(Value::String(text)) => text,
                Some(other) => other.to_string(),
            },
        }
    }
}

#[derive(Debug, Deserialize)]
struct PresetJson {
    id: String,
    #[serde(default)]
    name: Option<String>,
    brightness: u32,
    ct: u32,
}

impl From<PresetJson> for Preset {
    fn from(preset: PresetJson) -> Self {
        Preset {
            id: preset.id,
            name: preset.name.unwrap_or_default(),
            brightness: preset.brightness,
            ct: preset.ct,
        }
    }
}

pub fn parse_lamps(body: &[u8]) -> Result<Vec<Lamp>, String> {
    let lamps: Vec<LampJson> =
        serde_json::from_slice(body).map_err(|e| format!("bad lamps reply: {e}"))?;
    Ok(lamps.into_iter().map(Lamp::from).collect())
}

pub fn parse_presets(body: &[u8]) -> Result<Vec<Preset>, String> {
    let presets: Vec<PresetJson> =
        serde_json::from_slice(body).map_err(|e| format!("bad presets reply: {e}"))?;
    Ok(presets.into_iter().map(Preset::from).collect())
}

/// The lamp's new state from a change reply, if the reply is one.
pub fn parse_lamp(body: &[u8]) -> Option<Lamp> {
    serde_json::from_slice::<LampJson>(body)
        .ok()
        .map(Lamp::from)
}

/// JSON body for `POST /api/lamps/{lamp}`; only the fields that change.
pub fn set_lamp_body(set: &SetLamp) -> Value {
    let mut body = Map::new();
    match PowerChange::try_from(set.power).unwrap_or(PowerChange::Keep) {
        PowerChange::Keep => {}
        PowerChange::On => {
            body.insert("power".into(), json!(true));
        }
        PowerChange::Off => {
            body.insert("power".into(), json!(false));
        }
        PowerChange::Toggle => {
            body.insert("power".into(), json!("toggle"));
        }
    }
    if set.brightness != 0 {
        body.insert("brightness".into(), json!(set.brightness));
    }
    if set.ct != 0 {
        body.insert("ct".into(), json!(set.ct));
    }
    Value::Object(body)
}

/// The text to show for a refused request: FastAPI's `detail` when there is one.
pub fn error_text(status: StatusCode, body: &[u8]) -> String {
    let detail = serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|value| value.get("detail").cloned())
        .map(|detail| match detail {
            Value::String(text) => text,
            Value::Array(items) => items
                .iter()
                .map(|item| {
                    item.get("msg")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .unwrap_or_else(|| item.to_string())
                })
                .collect::<Vec<_>>()
                .join("; "),
            other => other.to_string(),
        })
        .unwrap_or_else(|| String::from_utf8_lossy(body).trim().to_string());
    let mut text = format!("HTTP {}", status.as_u16());
    if !detail.is_empty() {
        text.push_str(": ");
        text.push_str(&detail);
    }
    truncate(text)
}

fn truncate(mut text: String) -> String {
    if text.len() > MAX_ERROR_LEN {
        let mut end = MAX_ERROR_LEN;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push('…');
    }
    text
}

pub struct ServiceClient {
    url: ServiceUrl,
    client: Client<HttpConnector, Full<Bytes>>,
}

impl ServiceClient {
    pub fn new(url: ServiceUrl) -> Self {
        let client = Client::builder(TokioExecutor::new()).build_http();
        Self { url, client }
    }

    pub fn url(&self) -> &ServiceUrl {
        &self.url
    }

    pub async fn lamps(&self) -> Result<Vec<Lamp>, String> {
        let body = self.get("/api/lamps").await?;
        parse_lamps(&body)
    }

    pub async fn presets(&self) -> Result<Vec<Preset>, String> {
        let body = self.get("/api/presets").await?;
        parse_presets(&body)
    }

    /// Returns the lamp's new state when the reply carries it.
    pub async fn set_lamp(&self, lamp_id: &str, set: &SetLamp) -> Result<Option<Lamp>, String> {
        let body = serde_json::to_vec(&set_lamp_body(set)).map_err(|e| e.to_string())?;
        let reply = self
            .send(Method::POST, &format!("/api/lamps/{lamp_id}"), Some(body))
            .await?;
        Ok(parse_lamp(&reply))
    }

    pub async fn apply_preset(
        &self,
        lamp_id: &str,
        preset_id: &str,
    ) -> Result<Option<Lamp>, String> {
        let reply = self
            .send(
                Method::POST,
                &format!("/api/lamps/{lamp_id}/preset/{preset_id}"),
                None,
            )
            .await?;
        Ok(parse_lamp(&reply))
    }

    async fn get(&self, path: &str) -> Result<Bytes, String> {
        self.send(Method::GET, path, None).await
    }

    async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<Vec<u8>>,
    ) -> Result<Bytes, String> {
        let mut request = Request::builder()
            .method(method)
            .uri(self.url.join(path)?)
            .header(header::ACCEPT, "application/json");
        if body.is_some() {
            request = request.header(header::CONTENT_TYPE, "application/json");
        }
        let request = request
            .body(Full::new(Bytes::from(body.unwrap_or_default())))
            .map_err(|e| format!("bad request: {e}"))?;

        let exchange = async {
            let response = self
                .client
                .request(request)
                .await
                .map_err(|e| format!("{} unreachable: {e}", self.url.as_str()))?;
            let status = response.status();
            let body = response
                .into_body()
                .collect()
                .await
                .map_err(|e| format!("reply cut off: {e}"))?
                .to_bytes();
            if !status.is_success() {
                return Err(error_text(status, &body));
            }
            Ok(body)
        };

        tokio::time::timeout(REQUEST_TIMEOUT, exchange)
            .await
            .map_err(|_| {
                format!(
                    "{} did not answer within {} s",
                    self.url.as_str(),
                    REQUEST_TIMEOUT.as_secs()
                )
            })?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAMPS: &str = r#"[{"id":"desk","name":"Desk lamp","room":"","type":"yeelight-miio","model":"yeelink.light.lamp2","host":"192.168.0.40","ct_min":2500,"ct_max":4800,"online":true,"power":false,"brightness":10,"ct":2700,"error":null}]"#;
    const PRESETS: &str = r#"[{"id":"reading","name":"Reading","brightness":100,"ct":4800},{"id":"night","name":"Night","brightness":10,"ct":2700}]"#;

    #[test]
    fn accepts_plain_http_urls() {
        assert_eq!(
            ServiceUrl::parse("http://192.168.0.200:8012/")
                .unwrap()
                .as_str(),
            "http://192.168.0.200:8012"
        );
        assert_eq!(
            ServiceUrl::parse(" http://lights.local ").unwrap().as_str(),
            "http://lights.local"
        );
    }

    #[test]
    fn rejects_https_paths_and_garbage() {
        assert!(
            ServiceUrl::parse("https://lights.home.arpa")
                .unwrap_err()
                .contains("https")
        );
        assert!(ServiceUrl::parse("192.168.0.200:8012").is_err());
        assert!(ServiceUrl::parse("http://").is_err());
        assert!(ServiceUrl::parse("http://host/api").is_err());
        assert!(ServiceUrl::parse("http://host?x=1").is_err());
    }

    #[test]
    fn parses_the_services_lamp_list() {
        let lamps = parse_lamps(LAMPS.as_bytes()).unwrap();
        assert_eq!(
            lamps,
            vec![Lamp {
                id: "desk".into(),
                name: "Desk lamp".into(),
                room: String::new(),
                model: "yeelink.light.lamp2".into(),
                ct_min: 2500,
                ct_max: 4800,
                online: true,
                power: false,
                brightness: 10,
                ct: 2700,
                error: String::new(),
            }]
        );
    }

    #[test]
    fn offline_lamp_with_nulls_still_parses() {
        let lamps = parse_lamps(
            br#"[{"id":"desk","online":false,"power":null,"brightness":null,"ct":null,"error":"timed out"}]"#,
        )
        .unwrap();
        assert!(!lamps[0].online);
        assert_eq!(lamps[0].brightness, 0);
        assert_eq!(lamps[0].error, "timed out");
    }

    #[test]
    fn parses_presets() {
        let presets = parse_presets(PRESETS.as_bytes()).unwrap();
        assert_eq!(presets.len(), 2);
        assert_eq!(presets[0].id, "reading");
        assert_eq!(presets[1].ct, 2700);
    }

    #[test]
    fn change_reply_that_is_not_a_lamp_is_ignored() {
        assert!(parse_lamp(br#"{"ok":true}"#).is_none());
        assert_eq!(
            parse_lamp(&LAMPS.as_bytes()[1..LAMPS.len() - 1])
                .unwrap()
                .id,
            "desk"
        );
    }

    #[test]
    fn set_body_has_only_the_changed_fields() {
        let set = |power: PowerChange, brightness, ct| SetLamp {
            power: power as i32,
            brightness,
            ct,
        };
        assert_eq!(
            set_lamp_body(&set(PowerChange::On, 0, 0)),
            json!({"power": true})
        );
        assert_eq!(
            set_lamp_body(&set(PowerChange::Off, 0, 0)),
            json!({"power": false})
        );
        assert_eq!(
            set_lamp_body(&set(PowerChange::Toggle, 0, 0)),
            json!({"power": "toggle"})
        );
        assert_eq!(
            set_lamp_body(&set(PowerChange::Keep, 40, 3000)),
            json!({"brightness": 40, "ct": 3000})
        );
    }

    #[test]
    fn error_text_uses_fastapi_detail() {
        assert_eq!(
            error_text(StatusCode::NOT_FOUND, br#"{"detail":"unknown lamp 'x'"}"#),
            "HTTP 404: unknown lamp 'x'"
        );
        assert_eq!(
            error_text(
                StatusCode::UNPROCESSABLE_ENTITY,
                br#"{"detail":[{"msg":"Input should be less than or equal to 100"}]}"#
            ),
            "HTTP 422: Input should be less than or equal to 100"
        );
        assert_eq!(error_text(StatusCode::BAD_GATEWAY, b""), "HTTP 502");
        assert!(error_text(StatusCode::BAD_GATEWAY, &[b'x'; 500]).len() < 210);
    }

    #[test]
    fn ids_are_plain() {
        assert!(is_valid_id("desk"));
        assert!(is_valid_id("living-room_2"));
        assert!(!is_valid_id(""));
        assert!(!is_valid_id("../x"));
        assert!(!is_valid_id(".."));
        assert!(!is_valid_id("a b"));
        assert!(!is_valid_id("a?b"));
    }

    /// One-request-per-connection fake of the service; returns the requests it saw.
    async fn fake_service(
        replies: Vec<(&'static str, String)>,
    ) -> (ServiceClient, tokio::task::JoinHandle<Vec<String>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let mut seen = Vec::new();
            for (status, body) in replies {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                let mut buf = [0u8; 4096];
                loop {
                    let n = socket.read(&mut buf).await.unwrap();
                    request.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&request);
                    if let Some(end) = text.find("\r\n\r\n") {
                        let length = text
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length: ")
                                    .map(|v| v.trim().parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        if request.len() >= end + 4 + length {
                            break;
                        }
                    }
                    if n == 0 {
                        break;
                    }
                }
                seen.push(String::from_utf8_lossy(&request).to_string());
                let reply = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                socket.write_all(reply.as_bytes()).await.unwrap();
                socket.shutdown().await.ok();
            }
            seen
        });
        (ServiceClient::new(ServiceUrl::parse(&url).unwrap()), server)
    }

    #[tokio::test]
    async fn talks_to_the_service_over_http() {
        let reply_lamp = LAMPS[1..LAMPS.len() - 1].replace(r#""power":false"#, r#""power":true"#);
        let (client, server) = fake_service(vec![
            ("200 OK", LAMPS.to_string()),
            ("200 OK", PRESETS.to_string()),
            ("200 OK", reply_lamp),
            ("404 Not Found", r#"{"detail":"no preset 'x'"}"#.to_string()),
        ])
        .await;

        assert_eq!(client.lamps().await.unwrap()[0].id, "desk");
        assert_eq!(client.presets().await.unwrap().len(), 2);
        let set = SetLamp {
            power: PowerChange::On as i32,
            brightness: 0,
            ct: 0,
        };
        assert!(client.set_lamp("desk", &set).await.unwrap().unwrap().power);
        assert_eq!(
            client.apply_preset("desk", "x").await.unwrap_err(),
            "HTTP 404: no preset 'x'"
        );

        let seen = server.await.unwrap();
        assert!(seen[0].starts_with("GET /api/lamps HTTP/1.1"));
        assert!(seen[1].starts_with("GET /api/presets HTTP/1.1"));
        assert!(seen[2].starts_with("POST /api/lamps/desk HTTP/1.1"));
        assert!(seen[2].ends_with(r#"{"power":true}"#));
        assert!(seen[3].starts_with("POST /api/lamps/desk/preset/x HTTP/1.1"));
    }

    #[tokio::test]
    async fn unreachable_service_is_an_error() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        drop(listener);
        let client = ServiceClient::new(ServiceUrl::parse(&url).unwrap());
        assert!(client.lamps().await.unwrap_err().contains("unreachable"));
    }
}
