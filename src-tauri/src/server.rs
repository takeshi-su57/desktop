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

/// No secrets go in this file, and neither does the control switch.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Saved {
    server_url: String,
}

pub struct Settings {
    pub file: PathBuf,
}

impl Settings {
    /// The saved address; the default when the file is missing or damaged.
    pub fn server_url(&self) -> String {
        fs::read(&self.file)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Saved>(&bytes).ok())
            .and_then(|saved| normalise_url(&saved.server_url).ok())
            .unwrap_or_else(|| DEFAULT_SERVER_URL.to_owned())
    }

    pub fn set_server_url(&self, input: &str) -> Result<String, String> {
        let saved = Saved { server_url: normalise_url(input)? };
        let save = || -> std::io::Result<()> {
            if let Some(folder) = self.file.parent() {
                fs::create_dir_all(folder)?;
            }
            let temporary = self.file.with_extension("tmp");
            fs::write(&temporary, serde_json::to_vec_pretty(&saved)?)?;
            fs::rename(temporary, &self.file)
        };
        save().map_err(|err| format!("The address could not be saved: {err}"))?;
        Ok(saved.server_url)
    }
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
