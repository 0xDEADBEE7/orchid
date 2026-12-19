use orchid::client::{client_for, Client, ClientError, ClientEvent, ClientRequest, Message};
use orchid::config::{Connection, Credential, ResolvedConnection};
use orchid::model::Session;
use orchid::provider::{ClientProvider, Provider};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

/// Serves one HTTP response on a local port; the thread returns the request's
/// headers and body.
fn serve_once(status: &str, body: &str) -> (String, std::thread::JoinHandle<(String, String)>) {
    use std::io::{BufRead, BufReader, Read, Write};
    keep_loopback_off_proxies();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let response = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nX-Request-Id: request-test\r\nConnection: close\r\n\r\n{body}", body.len());
    let server = std::thread::spawn(move || {
        let mut stream = accept_within(&listener, std::time::Duration::from_secs(10));
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        let mut reader = BufReader::new(&stream);
        let mut headers = String::new();
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if line == "\r\n" {
                break;
            }
            headers.push_str(&line);
        }
        let size: usize = headers
            .lines()
            .find_map(|line| {
                line.to_ascii_lowercase()
                    .strip_prefix("content-length: ")
                    .map(str::to_owned)
            })
            .unwrap()
            .parse()
            .unwrap();
        let mut body = vec![0; size];
        reader.read_exact(&mut body).unwrap();
        stream.write_all(response.as_bytes()).unwrap();
        (headers, String::from_utf8(body).unwrap())
    });
    (format!("http://{address}"), server)
}

/// Proxy variables apply to 127.0.0.1 too, so a developer's proxy would take
/// the requests meant for the local test servers.
fn keep_loopback_off_proxies() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| std::env::set_var("NO_PROXY", "127.0.0.1,localhost"));
}

/// Accepts one connection, failing instead of hanging when none arrives.
fn accept_within(
    listener: &std::net::TcpListener,
    limit: std::time::Duration,
) -> std::net::TcpStream {
    listener.set_nonblocking(true).unwrap();
    let deadline = std::time::Instant::now() + limit;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false).unwrap();
                return stream;
            }
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock
                    && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(error) => panic!("no request reached the test server ({error}); is a proxy set?"),
        }
    }
}

fn codex_credential() -> Option<Credential> {
    Some(Credential::Codex {
        access_token: "test-token".into(),
        account_id: "test-account".into(),
    })
}

fn request(system_prompt: &str, messages: Vec<Message>) -> ClientRequest {
    ClientRequest {
        model: "gpt-6-astra".into(),
        system_prompt: system_prompt.into(),
        messages,
        tools: vec![],
        params: Default::default(),
    }
}

fn codex_http_response(status: &str, body: &str) -> (ClientError, String) {
    let (base_url, server) = serve_once(status, body);
    let mut config = connection("codex", codex_credential());
    config.connection.base_url = base_url;
    let error = client_for(config)
        .unwrap()
        .stream(request("smoke test", vec![]))
        .unwrap_err();
    (error, server.join().unwrap().0)
}

/// Streams a request through the real client for `interface` against a server
/// replying with `body`; returns the result and the JSON request body sent.
fn stream_via(
    interface: &str,
    body: &str,
    request: ClientRequest,
) -> (Result<Vec<ClientEvent>, ClientError>, Value) {
    let (base_url, server) = serve_once("200 OK", body);
    let mut config = connection(
        interface,
        codex_credential().filter(|_| interface == "codex"),
    );
    config.connection.base_url = base_url;
    let result = client_for(config).unwrap().stream(request);
    let (_, sent) = server.join().unwrap();
    (result, serde_json::from_str(&sent).unwrap())
}

/// Streams one reply through the real client and returns its tool calls.
fn tool_calls_via(interface: &str, events: &[Value]) -> Vec<orchid::model::ToolCall> {
    let mut body: String = events
        .iter()
        .map(|event| format!("data: {event}\n\n"))
        .collect();
    body.push_str(match interface {
        "codex" => "data: {\"type\":\"response.completed\"}\n\n",
        _ => "data: [DONE]\n\n",
    });
    let (result, _) = stream_via(interface, &body, request("", vec![]));
    let calls = result.unwrap().into_iter().filter_map(|event| match event {
        ClientEvent::ToolCall(call) => Some(call),
        _ => None,
    });
    calls.collect()
}

/// The request body sent when replaying an earlier tool call.
fn replayed_via(interface: &str, call: orchid::model::ToolCall) -> Value {
    let body = match interface {
        "codex" => "data: {\"type\":\"response.completed\"}\n\n",
        _ => "data: [DONE]\n\n",
    };
    let message = Message {
        role: "assistant".into(),
        content: String::new(),
        tool_calls: vec![call],
        tool_call_id: None,
    };
    stream_via(interface, body, request("", vec![message])).1
}

/// `{"cmd":"pwd"}` encoded twice: a JSON string whose content is the object.
fn double_encoded() -> String {
    Value::String(json!({"cmd":"pwd"}).to_string()).to_string()
}

fn chat_call(arguments: Value) -> Value {
    json!({"choices":[{"delta":{"tool_calls":[
        {"index":0,"id":"call-1","function":{"name":"bash","arguments":arguments}}
    ]}}]})
}

/// A later chunk of the same chat tool call, carrying only arguments.
fn chat_fragment(arguments: Value) -> Value {
    json!({"choices":[{"delta":{"tool_calls":[
        {"index":0,"function":{"arguments":arguments}}
    ]}}]})
}

fn codex_call(arguments: Value) -> Value {
    json!({"type":"response.output_item.done","item":{
        "type":"function_call","call_id":"call-1","name":"bash","arguments":arguments
    }})
}

#[test]
fn codex_sends_current_headers_and_preserves_gateway_error() {
    let (error, headers) = codex_http_response(
        "400 Bad Request",
        r#"{"detail":"model requires a newer version of Codex"}"#,
    );
    let headers = headers.to_ascii_lowercase();
    assert!(headers.contains("version: 0.153.4\r\n"));
    assert!(headers.contains("user-agent: codex_cli_rs/0.153.4 (orchid)\r\n"));
    let message = error.to_string();
    assert!(message.contains("400"));
    assert!(message.contains("request-test"));
    assert!(message.contains("model requires a newer version"));
}

#[test]
fn codex_bounds_error_body_and_classifies_authentication() {
    let (error, _) = codex_http_response("401 Unauthorized", &"x".repeat(10000));
    assert_eq!(error.kind, orchid::client::ClientErrorKind::Authentication);
    assert!(error.to_string().len() < 4300);
}

fn connection(interface: &str, credential: Option<Credential>) -> ResolvedConnection {
    ResolvedConnection {
        connection: Connection {
            interface: interface.into(),
            base_url: "http://localhost".into(),
            model: "test-model".into(),
            api_key: None,
            auth: None,
            params: Default::default(),
            headers: Default::default(),
        },
        credential,
        params: Default::default(),
        headers: Default::default(),
        ca_bundle: None,
    }
}

#[test]
fn factory_selects_echo_and_returns_the_latest_message() {
    let client = client_for(connection("echo", None)).unwrap();
    let events = client
        .stream(orchid::client::ClientRequest {
            model: "ignored".into(),
            system_prompt: "ignored".into(),
            messages: vec![orchid::client::Message {
                role: "user".into(),
                content: "hello".into(),
                tool_calls: Vec::new(),
                tool_call_id: None,
            }],
            tools: Vec::new(),
            params: Default::default(),
        })
        .unwrap();
    assert_eq!(
        events,
        vec![ClientEvent::TextDelta("hello".into()), ClientEvent::Done]
    );
}
#[test]
fn factory_selects_codex_for_interface_and_oauth() {
    assert!(client_for(connection(
        "codex",
        Some(Credential::Codex {
            access_token: "token".into(),
            account_id: "account".into()
        })
    ))
    .is_ok());
    assert!(client_for(connection("openai", None)).is_ok());
    assert!(client_for(connection("local", None)).is_ok());
}

#[test]
fn openai_chat_sse_maps_text_usage_tool_call_and_done() {
    let first = json!({"choices":[{"delta":{"content":"hello","tool_calls":[{"index":0,"id":"call-1","function":{"name":"bash","arguments":"{\"cmd\":"}}]}}]});
    let second = json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"pwd\"}"}}]}}],"usage":{"prompt_tokens":12,"completion_tokens":3}});
    let input = format!("data: {first}\ndata: {second}\ndata: [DONE]\n");
    let events = orchid::client::openai_chat::parse_sse(&input).unwrap();
    assert!(events.contains(&ClientEvent::TextDelta("hello".into())));
    assert!(events.contains(&ClientEvent::Usage(orchid::model::Usage {
        input: 12,
        output: 3,
        cached_input: 0,
    })));
    assert!(matches!(
        events.iter().find(|event| matches!(event, ClientEvent::ToolCall(_))),
        Some(ClientEvent::ToolCall(call)) if call.call_id == "call-1" && call.name == "bash" && call.input == json!({"cmd":"pwd"})
    ));
    assert_eq!(events.last(), Some(&ClientEvent::Done));
}

#[test]
fn chat_rejects_an_unfinished_reply_and_ignores_calls_after_done() {
    use orchid::client::openai_chat::parse_sse;
    let text = json!({"choices":[{"delta":{"content":"half"}}]});
    let call = chat_call(json!({"cmd":"pwd"}));
    let partial = format!("data: {text}\n\ndata: {call}\n\n");
    assert!(parse_sse(&partial).unwrap_err().retryable());
    let complete = format!("{partial}data: [DONE]\n\ndata: {call}\n\n");
    let events = parse_sse(&complete).unwrap();
    assert!(
        matches!(&events[..], [ClientEvent::TextDelta(_), ClientEvent::ToolCall(call), ClientEvent::Done] if call.name == "bash")
    );
    assert_eq!(
        parse_sse(&format!("data: [DONE]\n\n{partial}")).unwrap(),
        [ClientEvent::Done]
    );
}

#[test]
fn chat_rejects_truncated_choices_even_with_a_done_marker() {
    let call = chat_call(json!({"cmd":"pwd"}));
    for reason in ["length", "content_filter"] {
        let end = json!({"choices":[{"delta":{},"finish_reason":reason}]});
        let body = format!("data: {call}\n\ndata: {end}\n\ndata: [DONE]\n\n");
        let error = orchid::client::openai_chat::parse_sse(&body).unwrap_err();
        assert!(!error.retryable());
        assert!(error.to_string().contains(reason));
    }
}

#[test]
fn codex_waits_for_response_completion_after_a_text_part() {
    let text = json!({"type":"response.output_text.delta","delta":"half"});
    let part = json!({"type":"response.output_text.done","text":"half"});
    let partial = format!("data: {text}\n\ndata: {part}\n\n");
    let send = |body: &str| stream_via("codex", body, request("", vec![])).0;
    assert!(send(&partial).unwrap_err().retryable());

    let completed = json!({"type":"response.completed"});
    let body = format!("{partial}data: {completed}\n\ndata: [DONE]\n\n");
    assert_eq!(
        send(&body).unwrap(),
        [ClientEvent::TextDelta("half".into()), ClientEvent::Done]
    );

    let call = codex_call(json!({"cmd":"pwd"}));
    for last in [
        json!({"type":"response.incomplete","response":{"status":"incomplete"}}),
        json!({"type":"response.completed","response":{"status":"incomplete"}}),
        json!({"type":"response.failed"}),
        json!({"error":{"message":"request rejected"}}),
    ] {
        let body = format!("{partial}data: {call}\n\ndata: {last}\n\ndata: [DONE]\n\n");
        assert!(!send(&body).unwrap_err().retryable(), "{last}");
    }
}

#[test]
fn both_clients_reject_broken_events_and_retry_interrupted_json() {
    for interface in ["openai", "codex"] {
        let send = |body: &str| stream_via(interface, body, request("", vec![])).0;
        assert!(send("data: {").unwrap_err().retryable());
        assert!(!send("data: {bad}\n\ndata: [DONE]\n\n")
            .unwrap_err()
            .retryable());
    }
}

struct CapturingClient(Arc<Mutex<Vec<ClientRequest>>>);

impl Client for CapturingClient {
    fn stream(&self, request: ClientRequest) -> Result<Vec<ClientEvent>, ClientError> {
        self.0.lock().unwrap().push(request);
        Ok(vec![ClientEvent::Done])
    }
}

#[test]
fn configured_provider_sends_persisted_user_message_once() {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let provider = ClientProvider {
        client: Box::new(CapturingClient(requests.clone())),
        model: "test-model".into(),
        system_prompt: "system".into(),
        tools: Vec::new(),
        params: Default::default(),
    };
    let mut session = Session::new(None, None, None);
    session.append(Session::message("user", "only once".into()));

    provider.stream(&session).unwrap();

    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].messages.len(), 1);
    assert_eq!(requests[0].messages[0].role, "user");
    assert_eq!(requests[0].messages[0].content, "only once");
}

#[test]
fn codex_sse_maps_text_tool_call_and_done() {
    let input = format!(
        "data: {}\ndata: {}\ndata: [DONE]\n",
        json!({"type":"response.output_text.delta","delta":"hello"}),
        json!({"type":"response.output_item.done","item":{"type":"function_call","call_id":"call-1","name":"bash","arguments":"{}"}})
    );
    let events = orchid::client::openai_codex::parse_sse(&input);
    assert!(events.contains(&ClientEvent::TextDelta("hello".into())));
    assert!(events.contains(&ClientEvent::Done));
    assert!(matches!(events.get(1), Some(ClientEvent::ToolCall(call)) if call.call_id == "call-1"));
}

#[test]
fn codex_sse_maps_extracted_json_payload() {
    assert_eq!(
        orchid::client::openai_codex::parse_sse(
            r#"{"type":"response.completed","response":{"usage":{"input_tokens":123,"output_tokens":45,"input_tokens_details":{"cached_tokens":100}}}}"#
        ),
        vec![
            ClientEvent::Usage(orchid::model::Usage {
                input: 123,
                output: 45,
                cached_input: 100,
            }),
            ClientEvent::Done,
        ]
    );
}

#[test]
fn oversized_usage_counts_saturate_in_both_clients() {
    let large = u64::from(u32::MAX) + 2;
    let codex = json!({"type":"response.completed","response":{"usage":{
        "input_tokens":large,"output_tokens":large,"input_tokens_details":{"cached_tokens":large}
    }}});
    let chat = json!({"choices":[],"usage":{
        "prompt_tokens":large,"completion_tokens":large,"prompt_tokens_details":{"cached_tokens":large}
    }});
    let expected = ClientEvent::Usage(orchid::model::Usage {
        input: u32::MAX,
        output: u32::MAX,
        cached_input: u32::MAX,
    });
    let events = orchid::client::openai_codex::parse_sse(&codex.to_string());
    assert!(events.contains(&expected), "{events:?}");
    let body = format!("data: {chat}\n\ndata: [DONE]\n\n");
    let events = orchid::client::openai_chat::parse_sse(&body).unwrap();
    assert!(events.contains(&expected), "{events:?}");
}

#[test]
fn transient_statuses_and_stream_errors_are_retryable() {
    use orchid::client::base::{status_kind, ClientErrorKind::*};
    for status in [408, 429, 500, 502, 503, 504, 529] {
        assert_eq!(status_kind(status, ""), Unavailable, "{status}");
    }
    for status in [400, 404, 501, 505] {
        assert_eq!(status_kind(status, ""), Http, "{status}");
    }
    assert_eq!(status_kind(401, ""), Authentication);
    assert_eq!(status_kind(429, r#"{"type":"usage_limit_reached"}"#), Http);
    let in_band = "data: {\"error\":{\"code\":502,\"message\":\"upstream down\"}}\n";
    assert!(orchid::client::openai_chat::parse_sse(in_band)
        .unwrap_err()
        .retryable());
}

#[test]
fn chat_endpoint_accepts_v1_bases_and_full_urls() {
    use orchid::client::openai_chat::endpoint;
    assert_eq!(
        endpoint("http://h:1234").unwrap(),
        "http://h:1234/v1/chat/completions"
    );
    assert_eq!(
        endpoint("https://api.openai.com/v1/").unwrap(),
        "https://api.openai.com/v1/chat/completions"
    );
    let azure =
        "https://r.openai.azure.com/openai/deployments/d/chat/completions?api-version=2024-10-21";
    assert_eq!(endpoint(azure).unwrap(), azure);
}

#[test]
fn tool_arguments_unwrap_encoded_objects_and_keep_everything_else() {
    use orchid::client::base::tool_arguments;
    let object = json!({"cmd":"pwd"});
    let encode = |value: &Value| Value::String(value.to_string());
    let once = encode(&object);
    let twice = encode(&once);
    let thrice = encode(&twice);
    // Objects, and strings holding an object under up to three encodings.
    for arguments in [object.clone(), once, twice.clone(), thrice.clone()] {
        assert_eq!(tool_arguments(arguments), object);
    }
    // Deeper encodings keep today's single parse.
    assert_eq!(tool_arguments(encode(&thrice)), thrice);
    // Malformed input stays the raw string; other values stay as parsed once.
    for (arguments, kept) in [
        ("{bad", json!("{bad")),
        ("", json!("")),
        ("[1]", json!([1])),
        ("\"[1]\"", json!("[1]")),
        ("\"hello\"", json!("hello")),
        ("\"{bad\"", json!("{bad")),
    ] {
        assert_eq!(tool_arguments(json!(arguments)), kept, "{arguments}");
    }
    assert_eq!(tool_arguments(json!([1])), json!([1]));
    assert_eq!(tool_arguments(Value::Null), Value::Null);
}

#[test]
fn chat_client_unwraps_double_encoded_streamed_arguments_and_replays_them_once_encoded() {
    // Split mid-escape (`"{\` + `"cmd...`): only the completed arguments parse.
    let encoded = double_encoded();
    let (head, tail) = encoded.split_at(3);
    let first = chat_call(json!(head));
    let second =
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":tail}}]}}]});
    let calls = tool_calls_via("openai", &[first, second]);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].input, json!({"cmd":"pwd"}));
    let sent = replayed_via("openai", calls[0].clone());
    let arguments = &sent["messages"][0]["tool_calls"][0]["function"]["arguments"];
    assert_eq!(arguments, &json!(r#"{"cmd":"pwd"}"#));
}

#[test]
fn chat_client_accepts_object_arguments() {
    let calls = tool_calls_via("openai", &[chat_call(json!({"cmd":"pwd"}))]);
    assert_eq!(calls.len(), 1);
    assert_eq!(
        (calls[0].call_id.as_str(), calls[0].name.as_str()),
        ("call-1", "bash")
    );
    assert_eq!(calls[0].input, json!({"cmd":"pwd"}));
}

#[test]
fn chat_streamed_fragments_win_over_an_object_for_the_same_call() {
    // Some gateways send `{}` first and then stream the real arguments.
    let placeholder_first = [
        chat_call(json!({})),
        chat_fragment(json!(r#"{"cmd":"#)),
        chat_fragment(json!(r#""ls"}"#)),
    ];
    let calls = tool_calls_via("openai", &placeholder_first);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].input, json!({"cmd":"ls"}));
    let object_last = [
        chat_call(json!(r#"{"cmd":"ls"}"#)),
        chat_fragment(json!({"cmd":"pwd"})),
    ];
    assert_eq!(
        tool_calls_via("openai", &object_last)[0].input,
        json!({"cmd":"ls"})
    );
}

#[test]
fn codex_client_unwraps_double_encoded_arguments_and_replays_them_once_encoded() {
    let calls = tool_calls_via("codex", &[codex_call(json!(double_encoded()))]);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].input, json!({"cmd":"pwd"}));
    let sent = replayed_via("codex", calls[0].clone());
    assert_eq!(sent["input"][0]["arguments"], json!(r#"{"cmd":"pwd"}"#));
}

#[test]
fn codex_client_accepts_object_arguments() {
    let calls = tool_calls_via("codex", &[codex_call(json!({"cmd":"pwd"}))]);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].call_id, "call-1");
    assert_eq!(calls[0].input, json!({"cmd":"pwd"}));
}

#[test]
fn malformed_arguments_still_pass_through_as_strings() {
    // Dispatch then rejects them as a tool error the model can correct.
    let chat = tool_calls_via("openai", &[chat_call(json!("{bad"))]);
    let codex = tool_calls_via("codex", &[codex_call(json!("{bad"))]);
    assert_eq!(chat[0].input, json!("{bad"));
    assert_eq!(codex[0].input, json!("{bad"));
}

/// A throwaway self-signed CA (P-256, CN=orchid test CA) made with
/// `openssl req -x509`; its key was discarded.
const TEST_CA: &str = "-----BEGIN CERTIFICATE-----
MIIBiDCCAS+gAwIBAgIURycnzH1NLX3O2Pt4DKvAcMdTiIgwCgYIKoZIzj0EAwIw
GTEXMBUGA1UEAwwOb3JjaGlkIHRlc3QgQ0EwIBcNMjYxMTIzMDQyNzM2WhgPMjEy
NjEwMzAwNDI3MzZaMBkxFzAVBgNVBAMMDm9yY2hpZCB0ZXN0IENBMFkwEwYHKoZI
zj0CAQYIKoZIzj0DAQcDQgAEunEtd89aq+R0tmxxPzOXg2xNaq6hvbv0I8gBhRip
0D7xGXwIcFwxmlaSAPQD6kNtfrKUl0ZQsv2BiJo36fSHOaNTMFEwHQYDVR0OBBYE
FJPpXlHCRidxBKFMrXFiMkbogNz5MB8GA1UdIwQYMBaAFJPpXlHCRidxBKFMrXFi
MkbogNz5MA8GA1UdEwEB/wQFMAMBAf8wCgYIKoZIzj0EAwIDRwAwRAIgOJ7CATmz
pQMsrcoQ+oXrsNyKu4KK0pEZP4DtTPehJZ0CIEUl4g9I+XBqnm4PxbI83CQApTzx
9yyGc2gczwW5bg3e
-----END CERTIFICATE-----
";

/// A configuration root and a home directory, each with a `ca-bundle.pem`
/// where `orchid` looks for one, plus a bundle for `ORCHID_CA_BUNDLE`.
struct Bundles {
    _dir: tempfile::TempDir,
    root: std::path::PathBuf,
    home: std::path::PathBuf,
    env: std::path::PathBuf,
}

impl Bundles {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("root");
        let home = dir.path().join("home");
        let env = dir.path().join("corporate.pem");
        for bundle in [
            root.join("ca-bundle.pem"),
            home.join(".config/orchid/ca-bundle.pem"),
            env.clone(),
        ] {
            std::fs::create_dir_all(bundle.parent().unwrap()).unwrap();
            std::fs::write(bundle, TEST_CA).unwrap();
        }
        Self {
            _dir: dir,
            root,
            home,
            env,
        }
    }

    /// The path of the bundle found, with `env` as `ORCHID_CA_BUNDLE`.
    fn found(&self, env: Option<&std::path::Path>) -> Option<std::path::PathBuf> {
        let env = env.map(std::path::Path::as_os_str);
        orchid::client::http::find_ca_bundle(env, &self.root, Some(&self.home))
            .unwrap()
            .map(|bundle| bundle.path)
    }
}

#[test]
fn ca_bundle_lookup_prefers_env_then_root_then_home() {
    let bundles = Bundles::new();
    assert_eq!(bundles.found(Some(&bundles.env)), Some(bundles.env.clone()));
    // An empty ORCHID_CA_BUNDLE counts as unset.
    let in_root = bundles.root.join("ca-bundle.pem");
    let empty = std::path::Path::new("");
    assert_eq!(bundles.found(Some(empty)), Some(in_root.clone()));
    assert_eq!(bundles.found(None), Some(in_root.clone()));
    std::fs::remove_file(&in_root).unwrap();
    let in_home = bundles.home.join(".config/orchid/ca-bundle.pem");
    assert_eq!(bundles.found(None), Some(in_home.clone()));
    std::fs::remove_file(&in_home).unwrap();
    assert_eq!(bundles.found(None), None);
    let no_home = orchid::client::http::find_ca_bundle(None, &bundles.root, None).unwrap();
    assert!(no_home.is_none());
}

#[test]
fn ca_bundle_in_the_home_default_root_is_found_once() {
    let bundles = Bundles::new();
    let root = bundles.home.join(".config/orchid");
    let found = orchid::client::http::find_ca_bundle(None, &root, Some(&bundles.home)).unwrap();
    assert_eq!(found.unwrap().path, root.join("ca-bundle.pem"));
    std::fs::remove_file(root.join("ca-bundle.pem")).unwrap();
    let found = orchid::client::http::find_ca_bundle(None, &root, Some(&bundles.home)).unwrap();
    assert!(found.is_none());
}

#[test]
fn ca_bundle_from_env_must_exist() {
    use orchid::client::ClientErrorKind;
    let bundles = Bundles::new();
    let missing = bundles.root.join("missing.pem");
    let error = orchid::client::http::find_ca_bundle(
        Some(missing.as_os_str()),
        &bundles.root,
        Some(&bundles.home),
    )
    .unwrap_err();
    assert_eq!(error.kind, ClientErrorKind::Configuration);
    let message = error.to_string();
    assert!(message.contains("ORCHID_CA_BUNDLE") && message.contains(&*missing.to_string_lossy()));
}

#[test]
fn ca_bundle_without_valid_pem_certificates_is_a_configuration_error() {
    use orchid::client::{http, ClientErrorKind};
    let bundles = Bundles::new();
    let in_root = bundles.root.join("ca-bundle.pem");
    let not_base64 = "-----BEGIN CERTIFICATE-----\n!!!\n-----END CERTIFICATE-----\n";
    for content in ["not a certificate\n", "", not_base64] {
        std::fs::write(&in_root, content).unwrap();
        let error = http::find_ca_bundle(None, &bundles.root, None).unwrap_err();
        assert_eq!(error.kind, ClientErrorKind::Configuration, "{content}");
        assert!(error.to_string().contains(&*in_root.to_string_lossy()));
    }
    // Well-formed PEM that is not a certificate fails as early, not first when
    // a client is built (where a Codex token refresh would hide the cause).
    std::fs::write(
        &in_root,
        "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n",
    )
    .unwrap();
    let error = http::find_ca_bundle(None, &bundles.root, None).unwrap_err();
    assert_eq!(error.kind, ClientErrorKind::Configuration);
    assert!(error.to_string().contains(&*in_root.to_string_lossy()));
}

#[test]
fn ca_bundle_from_env_must_be_absolute() {
    // Tools and hooks inherit the variable but run in other directories.
    let bundles = Bundles::new();
    let relative = std::ffi::OsStr::new("ca-bundle.pem");
    let error = orchid::client::http::find_ca_bundle(Some(relative), &bundles.root, None);
    let error = error.unwrap_err();
    assert_eq!(error.kind, orchid::client::ClientErrorKind::Configuration);
    assert!(error.to_string().contains("must be an absolute path"));
}

#[test]
fn valid_ca_bundle_builds_a_client() {
    let bundles = Bundles::new();
    let bundle = orchid::client::http::find_ca_bundle(None, &bundles.root, None).unwrap();
    assert!(bundle.is_some());
    let builder = reqwest::blocking::Client::builder();
    assert!(orchid::client::http::client(bundle.as_ref(), builder).is_ok());
}
