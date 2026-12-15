//! Talking to the LuckyPlans server: signing in over HTTP, and the live link,
//! a GraphQL subscription over WebSocket (the `graphql-transport-ws` protocol,
//! as the web app and the Chrome extension use it).

use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    io::ErrorKind,
    net::{TcpStream, ToSocketAddrs},
    time::{Duration, Instant},
};
use tungstenite::{
    Message, WebSocket, client::IntoClientRequest, http::HeaderValue, protocol::WebSocketConfig,
    stream::MaybeTlsStream,
};
use url::Url;

const TIMEOUT: Duration = Duration::from_secs(15);
/// How often a quiet link looks whether it should end.
const POLL: Duration = Duration::from_millis(500);
/// The server reports every 5 seconds; after this much silence the link is dead.
const MAX_SILENCE: Duration = Duration::from_secs(30);
const MAX_MESSAGE: usize = 1024 * 1024;

const SIGN_IN: &str = "mutation DesktopSignIn($email: String!, $password: String!) {
  signInWithPassword(email: $email, password: $password) { status accessToken displayName }
}";
const STATUS: &str = "subscription DesktopStatus { extensionStatus { version runState } }";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SignInAnswer {
    status: String,
    access_token: Option<String>,
    display_name: Option<String>,
}

pub struct SignedIn {
    pub access_token: String,
    pub display_name: Option<String>,
}

/// Email and password for a token. Errors are fit to show.
pub fn sign_in(server_url: &str, email: &str, password: &str) -> Result<SignedIn, String> {
    let request = json!({
        "query": SIGN_IN,
        "variables": { "email": email, "password": password },
    });
    let mut response = ureq::post(format!("{server_url}/graphql"))
        .config()
        .timeout_global(Some(TIMEOUT))
        .http_status_as_error(false)
        // The password goes to the server the person chose and nowhere else.
        .max_redirects(0)
        .build()
        .content_type("application/json")
        .send(request.to_string())
        .map_err(|err| format!("The server could not be reached: {err}"))?;
    let status = response.status().as_u16();
    let unclear = || format!("The server did not answer the sign-in (HTTP {status}).");
    let body = response.body_mut().read_to_string().map_err(|_| unclear())?;
    let body: Value = serde_json::from_str(&body).map_err(|_| unclear())?;

    if let Some(message) = first_error(&body) {
        return Err(if message == UNAUTHORIZED { refusal("") } else { message.to_owned() });
    }
    let answer: SignInAnswer = serde_json::from_value(body["data"]["signInWithPassword"].clone())
        .map_err(|_| unclear())?;
    match answer.access_token {
        Some(access_token) if answer.status == "Active" => {
            Ok(SignedIn { access_token, display_name: answer.display_name })
        }
        _ => Err(refusal(&answer.status)),
    }
}

const UNAUTHORIZED: &str = "Unauthorized";

fn first_error(answer: &Value) -> Option<&str> {
    answer["errors"][0]["message"].as_str()
}

fn refusal(status: &str) -> String {
    match status {
        "Pending" => "This account is waiting for an admin to approve it.",
        "Rejected" => "This account was not approved.",
        "Suspended" => "This account is suspended.",
        _ => "Wrong email or password.",
    }
    .to_owned()
}

/// What the server reports over the link.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ServerStatus {
    pub version: String,
    pub run_state: String,
}

/// Why a link ended.
#[derive(Debug, PartialEq, Eq)]
pub enum LinkEnd {
    /// `wanted` said no.
    Stopped,
    /// The server does not accept the token (any more).
    Refused,
    /// The server ended the stream, which it does after an hour.
    Finished,
    Lost(String),
}

/// Opens the link and reports until it ends. `wanted` is asked twice a second.
pub fn listen(
    server_url: &str,
    access_token: &str,
    wanted: &dyn Fn() -> bool,
    report: &mut dyn FnMut(ServerStatus),
) -> LinkEnd {
    match try_listen(server_url, access_token, wanted, report) {
        Ok(end) => end,
        Err(_) if !wanted() => LinkEnd::Stopped,
        Err(reason) => LinkEnd::Lost(reason),
    }
}

type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

fn try_listen(
    server_url: &str,
    access_token: &str,
    wanted: &dyn Fn() -> bool,
    report: &mut dyn FnMut(ServerStatus),
) -> Result<LinkEnd, String> {
    let mut socket = connect(server_url)?;
    send(
        &mut socket,
        &json!({
            "type": "connection_init",
            "payload": { "authorization": format!("Bearer {access_token}") },
        }),
    )?;

    let mut heard = Instant::now();
    loop {
        if !wanted() {
            let _ = socket.close(None);
            let _ = socket.flush();
            return Ok(LinkEnd::Stopped);
        }
        let text = match socket.read() {
            Ok(Message::Text(text)) => text,
            Ok(Message::Close(_)) => return Err("The server closed the link.".to_owned()),
            Ok(_) => {
                heard = Instant::now();
                continue;
            }
            Err(tungstenite::Error::Io(err))
                if matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
            {
                if heard.elapsed() > MAX_SILENCE {
                    return Err("The server went quiet.".to_owned());
                }
                continue;
            }
            Err(err) => return Err(format!("The link broke: {err}")),
        };
        heard = Instant::now();

        let message: Value = serde_json::from_str(text.as_str())
            .map_err(|_| "The server sent something unreadable.".to_owned())?;
        match message["type"].as_str() {
            Some("connection_ack") => send(
                &mut socket,
                &json!({ "id": "status", "type": "subscribe", "payload": { "query": STATUS } }),
            )?,
            Some("ping") => send(&mut socket, &json!({ "type": "pong" }))?,
            Some("next") => {
                let payload = &message["payload"];
                if let Some(reason) = first_error(payload) {
                    return rejected(reason);
                }
                let status = serde_json::from_value(payload["data"]["extensionStatus"].clone())
                    .map_err(|_| "The server sent something unreadable.".to_owned())?;
                report(status);
            }
            Some("error") => {
                return rejected(message["payload"][0]["message"].as_str().unwrap_or("unknown"));
            }
            Some("complete") => return Ok(LinkEnd::Finished),
            _ => {}
        }
    }
}

fn rejected(reason: &str) -> Result<LinkEnd, String> {
    if reason == UNAUTHORIZED {
        Ok(LinkEnd::Refused)
    } else {
        Err(format!("The server refused the link: {reason}"))
    }
}

fn send(socket: &mut Socket, message: &Value) -> Result<(), String> {
    socket.send(Message::text(message.to_string())).map_err(|err| format!("The link broke: {err}"))
}

fn connect(server_url: &str) -> Result<Socket, String> {
    let unreachable = |reason: String| format!("The server could not be reached: {reason}");
    let url = Url::parse(server_url).map_err(|err| unreachable(err.to_string()))?;
    let host = url.host_str().ok_or_else(|| unreachable("no host".into()))?;
    let port = url.port_or_known_default().unwrap_or(443);

    let mut reason = "no address found".to_owned();
    let mut stream = None;
    for address in (host, port).to_socket_addrs().map_err(|err| unreachable(err.to_string()))? {
        match TcpStream::connect_timeout(&address, TIMEOUT) {
            Ok(connected) => {
                stream = Some(connected);
                break;
            }
            Err(err) => reason = err.to_string(),
        }
    }
    let stream = stream.ok_or_else(|| unreachable(reason))?;
    // Long for the handshakes, then short, so the loop above gets its turn.
    let patience = |limit| {
        stream
            .set_read_timeout(Some(limit))
            .and_then(|()| stream.set_write_timeout(Some(TIMEOUT)))
            .and_then(|()| stream.try_clone())
            .map_err(|err| unreachable(err.to_string()))
    };
    let used = patience(TIMEOUT)?;

    let scheme = if url.scheme() == "http" { "ws" } else { "wss" };
    let mut request = format!("{scheme}://{host}:{port}/graphql")
        .into_client_request()
        .map_err(|err| unreachable(err.to_string()))?;
    request
        .headers_mut()
        .insert("Sec-WebSocket-Protocol", HeaderValue::from_static("graphql-transport-ws"));
    let limits = WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE))
        .max_frame_size(Some(MAX_MESSAGE));
    let (socket, _) = tungstenite::client_tls_with_config(request, used, Some(limits), None)
        .map_err(|err| unreachable(err.to_string()))?;
    patience(POLL)?;
    Ok(socket)
}
