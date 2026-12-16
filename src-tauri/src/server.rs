//! The LuckyPlans server: its address, kept in one JSON file, and whether it answers.

use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};
use url::Url;

/// `LUCKYPLANS_SERVER_URL` at build time changes the default.
const DEFAULT_SERVER_URL: &str = match option_env!("LUCKYPLANS_SERVER_URL") {
    Some(url) => url,
    None => "https://v0.api.luckyplans.xyz",
};

/// The origin (scheme, host and port) of an address typed by the person.
/// Plain http is allowed only for localhost.
pub fn normalise_url(input: &str) -> Result<String, String> {
    let url = Url::parse(input.trim()).map_err(|_| "Not a valid URL.".to_owned())?;
    let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1"));
    if url.scheme() != "https" && !(url.scheme() == "http" && local) {
        return Err("Use https:// (http:// is allowed only for localhost).".to_owned());
    }
    Ok(url.origin().ascii_serialization())
}

/// No secrets go in this file, and neither do the switches: control and the
/// room's are off at every start.
#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Saved {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    server_url: Option<String>,
    /// This computer in the device room (see room.rs): made once, at random.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    device_id: Option<String>,
    /// What the person calls this computer there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    device_label: Option<String>,
}

pub const MAX_LABEL: usize = 60;

/// Not the computer's own name, which may say whose it is.
pub fn default_label() -> String {
    if cfg!(windows) { "Windows PC" } else { "Linux PC" }.to_owned()
}

pub struct Settings {
    pub file: PathBuf,
}

impl Settings {
    /// Empty when the file is missing or damaged.
    fn load(&self) -> Saved {
        fs::read(&self.file)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn store(&self, saved: &Saved) -> std::io::Result<()> {
        if let Some(folder) = self.file.parent() {
            fs::create_dir_all(folder)?;
        }
        let temporary = self.file.with_extension("tmp");
        fs::write(&temporary, serde_json::to_vec_pretty(saved)?)?;
        fs::rename(temporary, &self.file)
    }

    /// The saved address; the default when the file is missing or damaged.
    pub fn server_url(&self) -> String {
        self.load()
            .server_url
            .and_then(|url| normalise_url(&url).ok())
            .unwrap_or_else(|| DEFAULT_SERVER_URL.to_owned())
    }

    pub fn set_server_url(&self, input: &str) -> Result<String, String> {
        let server_url = normalise_url(input)?;
        let saved = Saved { server_url: Some(server_url.clone()), ..self.load() };
        self.store(&saved).map_err(|err| format!("The address could not be saved: {err}"))?;
        Ok(server_url)
    }

    /// This computer's id and name in the room. The id is made the first time
    /// and kept; if it cannot be kept, the room sees a new computer next start.
    pub fn device(&self) -> (String, String) {
        let mut saved = self.load();
        let id = match saved.device_id.as_deref().map(uuid::Uuid::parse_str) {
            Some(Ok(id)) => id.to_string(),
            _ => {
                let id = uuid::Uuid::new_v4().to_string();
                saved.device_id = Some(id.clone());
                if let Err(err) = self.store(&saved) {
                    eprintln!("This computer's id for the room could not be kept: {err}");
                }
                id
            }
        };
        let label = saved.device_label.filter(|label| check_label(label).is_ok());
        (id, label.unwrap_or_else(default_label))
    }

    pub fn set_device_label(&self, input: &str) -> Result<String, String> {
        let label = input.trim().to_owned();
        check_label(&label)?;
        let saved = Saved { device_label: Some(label.clone()), ..self.load() };
        self.store(&saved).map_err(|err| format!("The name could not be saved: {err}"))?;
        Ok(label)
    }
}

fn check_label(label: &str) -> Result<(), String> {
    if label.is_empty() || label.chars().count() > MAX_LABEL || label.chars().any(char::is_control)
    {
        return Err(format!("A name is 1 to {MAX_LABEL} characters, on one line."));
    }
    Ok(())
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Ping {
    ok: bool,
    status: Option<u16>,
    latency_ms: u64,
    error: Option<String>,
}

/// Any answer below 500 counts as up: an API often answers 404 at `/`, which
/// still proves it runs. 5xx (502 from the proxy while it is down) does not.
pub fn ping(server_url: &str) -> Ping {
    let started = Instant::now();
    let answer = ureq::head(server_url)
        .config()
        .timeout_global(Some(Duration::from_secs(5)))
        .http_status_as_error(false)
        .build()
        .call();
    let latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    match answer {
        Ok(response) => {
            let status = response.status().as_u16();
            Ping { ok: status < 500, status: Some(status), latency_ms, error: None }
        }
        Err(err) => Ping { ok: false, status: None, latency_ms, error: Some(err.to_string()) },
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
    };

    #[test]
    fn accepts_https_and_localhost_http_only() {
        let ok = |input| normalise_url(input).unwrap();
        assert_eq!(ok(" https://api.example.com/path "), "https://api.example.com");
        assert_eq!(ok("http://localhost:9000"), "http://localhost:9000");
        assert!(normalise_url("http://example.com").unwrap_err().contains("https://"));
        assert!(normalise_url("nope").unwrap_err().contains("valid"));
    }

    #[test]
    fn keeps_the_address_and_survives_a_damaged_file() {
        let folder = tempfile::tempdir().unwrap();
        let settings = Settings { file: folder.path().join("new/settings.json") };
        assert_eq!(settings.server_url(), DEFAULT_SERVER_URL);
        settings.set_server_url("https://api.example.com/").unwrap();
        settings.set_server_url("https://api2.example.com/").unwrap();
        assert_eq!(settings.server_url(), "https://api2.example.com");
        fs::write(&settings.file, "{").unwrap();
        assert_eq!(settings.server_url(), DEFAULT_SERVER_URL);
    }

    #[test]
    fn keeps_one_device_id_and_its_name_next_to_the_address() {
        let folder = tempfile::tempdir().unwrap();
        let settings = Settings { file: folder.path().join("settings.json") };
        let (id, label) = settings.device();
        assert_eq!(label, default_label());
        assert_eq!(settings.device().0, id);
        settings.set_server_url("https://api.example.com").unwrap();
        assert_eq!(settings.set_device_label("  Office PC ").unwrap(), "Office PC");
        assert_eq!(settings.device(), (id, "Office PC".to_owned()));
        assert_eq!(settings.server_url(), "https://api.example.com");
        assert!(settings.set_device_label("").is_err());
        assert!(settings.set_device_label("a\nb").is_err());
        assert!(settings.set_device_label(&"x".repeat(MAX_LABEL + 1)).is_err());
    }

    #[test]
    fn tells_up_from_down() {
        let answer_with = |status: &'static str| {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = stream.read(&mut [0; 1024]);
                write!(stream, "HTTP/1.1 {status}\r\nContent-Length: 0\r\n\r\n").unwrap();
            });
            ping(&url)
        };
        assert!(answer_with("404 Not Found").ok);
        let down = answer_with("502 Bad Gateway");
        assert!(!down.ok && down.status == Some(502));
        assert!(ping("http://127.0.0.1:1").error.is_some());
    }
}
