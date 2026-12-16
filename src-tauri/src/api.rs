//! Talking to the LuckyPlans server: signing in over HTTP, and the live link,
//! a GraphQL subscription over WebSocket (the `graphql-transport-ws` protocol,
//! as the web app and the Chrome extension use it).

use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    io::ErrorKind,
    net::{TcpStream, ToSocketAddrs},
    sync::Mutex,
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
    let variables = json!({ "email": email, "password": password });
    let body = post(server_url, None, SIGN_IN, &variables).map_err(|err| err.to_string())?;
    let unclear = || Failure::Unclear(200).to_string();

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

/// A request that got no usable answer.
#[derive(Debug)]
pub enum Failure {
    /// Worth another try: nothing is known about what the server did.
    Unreachable(String),
    Unclear(u16),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreachable(reason) => write!(f, "The server could not be reached: {reason}"),
            Self::Unclear(status) => write!(f, "The server gave no clear answer (HTTP {status})."),
        }
    }
}

/// One GraphQL request: the whole answer, errors included.
fn post(
    server_url: &str,
    access_token: Option<&str>,
    query: &str,
    variables: &Value,
) -> Result<Value, Failure> {
    let mut request = ureq::post(format!("{server_url}/graphql"))
        .config()
        // Long enough to send a capture over a slow line.
        .timeout_global(Some(TIMEOUT * 3))
        .timeout_connect(Some(TIMEOUT))
        .http_status_as_error(false)
        // Passwords, tokens and captures go to the server the person chose and nowhere else.
        .max_redirects(0)
        .build()
        .content_type("application/json");
    if let Some(token) = access_token {
        request = request.header("Authorization", format!("Bearer {token}"));
    }
    let mut response = request
        .send(json!({ "query": query, "variables": variables }).to_string())
        .map_err(|err| Failure::Unreachable(err.to_string()))?;
    let status = response.status().as_u16();
    let unclear = |_| Failure::Unclear(status);
    let body = response.body_mut().read_to_string().map_err(unclear)?;
    serde_json::from_str(&body).map_err(|_| Failure::Unclear(status))
}

/// The person's conversation with the desktop agent, as the server keeps it.
#[derive(Debug, Deserialize)]
pub struct Conversation {
    pub id: String,
    /// `problem` when it cannot answer.
    pub status: String,
    pub problem: Option<String>,
    /// Oldest first.
    pub messages: Vec<Turn>,
}

#[derive(Debug, Deserialize)]
pub struct Turn {
    pub id: String,
    pub reply: Option<String>,
}

const ASK_AGENT: &str = "mutation DesktopAgentStep($input: AskRoleChatInput!) {
  askRoleChat(input: $input) { id status problem messages { id reply } }
}";
const READ_AGENT: &str = "query DesktopAgent($deviceId: String) {
  roleChat(kind: \"desktop\", deviceId: $deviceId) { id status problem messages { id reply } }
}";
const RESET_AGENT: &str = "mutation DesktopAgentReset($deviceId: String) { resetRoleChat(kind: \"desktop\", deviceId: $deviceId) }";
// For a server from before conversations per computer.
const READ_AGENT_BEFORE: &str = "query DesktopAgent {
  roleChat(kind: \"desktop\") { id status problem messages { id reply } }
}";
const RESET_AGENT_BEFORE: &str = "mutation DesktopAgentReset { resetRoleChat(kind: \"desktop\") }";

/// Servers found to be from before conversations per computer, until the app restarts.
static WITHOUT_DEVICE_IDS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// What a server from before conversations per computer says about a device id.
fn no_device_ids(message: &str) -> bool {
    message.contains("deviceId")
        && (message.starts_with("Unknown argument") || message.contains("is not defined by type"))
}

fn knows_device_ids(server_url: &str) -> bool {
    WITHOUT_DEVICE_IDS.lock().map_or(true, |old| !old.iter().any(|url| url == server_url))
}

/// Asks with this computer's id, so it has its own conversation; a server
/// from before that is asked as before, by the person alone.
fn agent_call_for<T: serde::de::DeserializeOwned>(
    server_url: &str,
    access_token: &str,
    field: &str,
    with_id: (&str, &Value),
    without_id: (&str, &Value),
) -> Result<T, AgentError> {
    if knows_device_ids(server_url) {
        match agent_call(server_url, access_token, (with_id.0, field), with_id.1) {
            Err(AgentError::Refused(message)) if no_device_ids(&message) => {
                if let Ok(mut old) = WITHOUT_DEVICE_IDS.lock() {
                    old.push(server_url.to_owned());
                }
            }
            other => return other,
        }
    }
    agent_call(server_url, access_token, (without_id.0, field), without_id.1)
}

/// Why the agent's server part did not do what was asked.
#[derive(Debug)]
pub enum AgentError {
    Failed(Failure),
    /// In the server's words, fit to show.
    Refused(String),
}

impl std::fmt::Display for AgentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Failed(failure) => failure.fmt(f),
            Self::Refused(reason) => f.write_str(reason),
        }
    }
}

fn agent_call<T: serde::de::DeserializeOwned>(
    server_url: &str,
    access_token: &str,
    (query, field): (&str, &str),
    variables: &Value,
) -> Result<T, AgentError> {
    let mut body =
        post(server_url, Some(access_token), query, variables).map_err(AgentError::Failed)?;
    if let Some(message) = first_error(&body) {
        return Err(AgentError::Refused(match message {
            UNAUTHORIZED => "Your sign-in is not accepted any more: sign in again.".to_owned(),
            // What a server from before the desktop agent says.
            old if old.starts_with("kind is ") => {
                "This LuckyPlans server does not have the desktop agent yet.".to_owned()
            }
            other => other.to_owned(),
        }));
    }
    serde_json::from_value(body["data"][field].take())
        .map_err(|_| AgentError::Failed(Failure::Unclear(200)))
}

/// Sends one step with its capture (a `data:` URL). Its message is the last one.
pub fn ask_agent(
    server_url: &str,
    access_token: &str,
    device_id: &str,
    text: &str,
    capture: &str,
) -> Result<Conversation, AgentError> {
    let input = json!({ "kind": "desktop", "text": text, "screenshots": [capture] });
    let mut with_id = input.clone();
    with_id["deviceId"] = device_id.into();
    agent_call_for(
        server_url,
        access_token,
        "askRoleChat",
        (ASK_AGENT, &json!({ "input": with_id })),
        (ASK_AGENT, &json!({ "input": input })),
    )
}

/// None when there is no open conversation.
pub fn read_agent(
    server_url: &str,
    access_token: &str,
    device_id: &str,
) -> Result<Option<Conversation>, AgentError> {
    agent_call_for(
        server_url,
        access_token,
        "roleChat",
        (READ_AGENT, &json!({ "deviceId": device_id })),
        (READ_AGENT_BEFORE, &json!({})),
    )
}

/// Puts the conversation away: the next step starts another.
pub fn reset_agent(
    server_url: &str,
    access_token: &str,
    device_id: &str,
) -> Result<bool, AgentError> {
    agent_call_for(
        server_url,
        access_token,
        "resetRoleChat",
        (RESET_AGENT, &json!({ "deviceId": device_id })),
        (RESET_AGENT_BEFORE, &json!({})),
    )
}

// The device room (room.rs, and docs/device-room.md in the server's repository).

/// Something the room asks this computer. Data to check, like an agent's answer.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Command {
    pub id: String,
    /// task, answer, stop or pause.
    #[serde(rename = "type")]
    pub kind: String,
    pub text: Option<String>,
    /// The admin who asked, by name.
    pub by: Option<String>,
    /// How long ago it was asked, by the server's clock.
    pub age_ms: u64,
}

const COMMAND_FIELDS: &str = "id type text by ageMs";

fn publish_share_query() -> String {
    format!(
        "mutation DesktopSharePublish($input: DesktopShareInput!) {{
  publishDesktopShare(input: $input) {{ commands {{ {COMMAND_FIELDS} }} }}
}}"
    )
}

const REPORT_COMMAND: &str =
    "mutation DesktopShareReport($id: String!, $ok: Boolean!, $message: String) {
  reportDesktopShareCommand(id: $id, ok: $ok, message: $message)
}";

fn commands_query() -> String {
    format!(
        "subscription DesktopShareCommands($deviceId: String!) {{
  desktopShareCommands(deviceId: $deviceId) {{ {COMMAND_FIELDS} }}
}}"
    )
}

/// Why the room did not take what this computer sent.
#[derive(Debug, PartialEq, Eq)]
pub enum RoomRefusal {
    /// A server from before the room.
    Unsupported,
    SignedOut,
    /// In the server's words, or why it could not be reached.
    Other(String),
}

/// What a server from before a field says about it.
fn unknown_field(message: &str) -> bool {
    message.starts_with("Cannot query field") || message.starts_with("Unknown type")
}

/// Sends this computer's share; answers with the commands waiting for it.
pub fn publish_share(
    server_url: &str,
    access_token: &str,
    share: &Value,
) -> Result<Vec<Command>, RoomRefusal> {
    let mut body =
        post(server_url, Some(access_token), &publish_share_query(), &json!({ "input": share }))
            .map_err(|err| RoomRefusal::Other(err.to_string()))?;
    match first_error(&body) {
        Some(UNAUTHORIZED) => return Err(RoomRefusal::SignedOut),
        Some(message) if unknown_field(message) => return Err(RoomRefusal::Unsupported),
        Some(message) => return Err(RoomRefusal::Other(message.to_owned())),
        None => {}
    }
    serde_json::from_value(body["data"]["publishDesktopShare"]["commands"].take())
        .map_err(|_| RoomRefusal::Other(Failure::Unclear(200).to_string()))
}

/// Tells the room what came of a command. Best effort: it gives up after 30 s.
pub fn report_command(
    server_url: &str,
    access_token: &str,
    id: &str,
    ok: bool,
    message: &str,
) -> Result<(), String> {
    let variables = json!({ "id": id, "ok": ok, "message": message });
    let body = post(server_url, Some(access_token), REPORT_COMMAND, &variables)
        .map_err(|err| err.to_string())?;
    first_error(&body).map_or(Ok(()), |message| Err(message.to_owned()))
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

/// Where commands from the device room go: this computer's id, and who takes them.
pub type Commands<'a> = Option<(&'a str, &'a dyn Fn(Command))>;

/// Opens the link and reports until it ends. `wanted` is asked twice a second.
/// With `commands`, it also listens for the device room's commands to this
/// computer; a server without the room just sends none.
pub fn listen(
    server_url: &str,
    access_token: &str,
    wanted: &dyn Fn() -> bool,
    report: &mut dyn FnMut(ServerStatus),
    commands: Commands<'_>,
) -> LinkEnd {
    match try_listen(server_url, access_token, wanted, report, commands) {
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
    commands: Commands<'_>,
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
        let for_commands = message["id"] == "commands";
        match message["type"].as_str() {
            Some("connection_ack") => {
                send(
                    &mut socket,
                    &json!({ "id": "status", "type": "subscribe", "payload": { "query": STATUS } }),
                )?;
                if let Some((device_id, _)) = commands {
                    let payload = json!({ "query": commands_query(), "variables": { "deviceId": device_id } });
                    send(
                        &mut socket,
                        &json!({ "id": "commands", "type": "subscribe", "payload": payload }),
                    )?;
                }
            }
            Some("ping") => send(&mut socket, &json!({ "type": "pong" }))?,
            // Commands have their own stream; a server without the room refuses
            // it, and the status goes on.
            Some("next") if for_commands => {
                let command = serde_json::from_value::<Command>(
                    message["payload"]["data"]["desktopShareCommands"].clone(),
                );
                if let (Some((_, take)), Ok(command)) = (commands, command) {
                    take(command);
                }
            }
            Some("error" | "complete") if for_commands => {}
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_without_device_ids_is_known_by_its_words() {
        // graphql-js, for an argument and for an input field it does not have.
        assert!(no_device_ids("Unknown argument \"deviceId\" on field \"Query.roleChat\"."));
        assert!(no_device_ids(
            "Variable \"$input\" got invalid value { kind: \"desktop\", deviceId: \"a\" }; Field \"deviceId\" is not defined by type \"AskRoleChatInput\"."
        ));
        assert!(!no_device_ids("deviceId is 1 to 64 letters, digits and dashes"));
        assert!(!no_device_ids("Unknown argument \"kind\" on field \"Query.roleChat\"."));
    }
}
