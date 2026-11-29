use std::collections::VecDeque;
use std::io::ErrorKind;
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::json;
use tungstenite::handshake::server::{Callback, ErrorResponse, Request, Response, ServerHandshake};
use tungstenite::handshake::{HandshakeError, MidHandshake};
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{Error, Message, WebSocket};

use crate::cli::LIVE_LANGUAGES;
use crate::control::{self, Command, TranslationRequest};
use crate::input_control::Request as InputRequest;

const QUEUE_CAP: usize = 128;
/// 未完成握手的本机连接最长保留时间。
const IO_TIMEOUT: Duration = Duration::from_secs(5);
/// 丢弃 final 的告警汇总间隔，避免逐条刷屏。
const WARN_EVERY: Duration = Duration::from_secs(2);

pub struct LanguageSelection(AtomicUsize);

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct LanguageState(usize);

impl LanguageState {
    pub fn index(self) -> usize {
        self.0 & 7
    }
}

impl LanguageSelection {
    pub fn new(code: &str) -> Self {
        Self(AtomicUsize::new(Self::index(code).unwrap_or(0)))
    }

    fn index(code: &str) -> Option<usize> {
        LIVE_LANGUAGES.iter().position(|&language| language == code)
    }

    pub fn get(&self) -> LanguageState {
        LanguageState(self.0.load(Ordering::Acquire))
    }

    fn select(&self, index: usize) {
        let previous = self.get();
        if previous.index() != index {
            // 把序号与语种合在一次原子更新内，切回刚才的语种也能识别旧字幕。
            let revision = (previous.0 & !7).wrapping_add(8);
            self.0.store(revision | index, Ordering::Release);
        }
    }
}

/// 一条待发送的广播
#[derive(Debug, Clone)]
pub struct Broadcast {
    pub translation: Option<serde_json::Value>,
    pub text: String,
    pub lang: Option<String>,
    pub final_: bool,
    pub emotion: Option<String>,
    pub event: Option<String>,
    pub t0: Option<i64>,
    pub dur: Option<i64>,
}

struct QueuedCaption {
    caption: Broadcast,
    language: Option<LanguageState>,
}

/// 丢弃 final 的限流计数：避免连续丢弃时逐条刷屏，按时间窗汇总成一行。
struct DropWarn {
    last: Instant,
    count: u64,
}

/// 发送端句柄。pipeline 持有它往外发。
#[derive(Clone)]
pub struct WsHandle {
    tx: SyncSender<QueuedCaption>,
    warn: Arc<Mutex<DropWarn>>,
}

impl WsHandle {
    /// 非阻塞发送：队列满时丢弃。final 丢弃累计计数，最多每 WARN_EVERY 汇总打一行。
    pub fn send(&self, caption: Broadcast, language: Option<LanguageState>) {
        let is_final = caption.final_;
        match self.tx.try_send(QueuedCaption { caption, language }) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                if is_final {
                    if let Ok(mut w) = self.warn.lock() {
                        w.count += 1;
                        if w.last.elapsed() >= WARN_EVERY {
                            eprintln!(
                                "[ws] 队列满，{:.1}s 内丢弃 {} 条 final（WS 服务端未连接或消费过慢）",
                                w.last.elapsed().as_secs_f32(),
                                w.count
                            );
                            w.last = Instant::now();
                            w.count = 0;
                        }
                    }
                }
            }
            Err(TrySendError::Disconnected(_)) => {}
        }
    }
}

fn to_json(channel: &str, b: &Broadcast) -> String {
    let mut data = serde_json::Map::new();
    data.insert("text".into(), json!(b.text));
    data.insert("final".into(), json!(b.final_));
    data.insert("lang".into(), json!(b.lang));
    if let Some(value) = &b.translation {
        data.insert("translation".into(), value.clone());
    }
    if let Some(e) = &b.emotion {
        data.insert("emotion".into(), json!(e));
    }
    if let Some(e) = &b.event {
        data.insert("event".into(), json!(e));
    }
    if let Some(t) = b.t0 {
        data.insert("t0".into(), json!(t));
    }
    if let Some(d) = b.dur {
        data.insert("dur".into(), json!(d));
    }

    let mut msg = serde_json::Map::new();
    msg.insert("type".into(), json!("caption"));
    msg.insert("channel".into(), json!(channel));
    msg.insert("data".into(), serde_json::Value::Object(data));
    if !b.final_ {
        msg.insert("transient".into(), json!(true));
    }
    serde_json::Value::Object(msg).to_string()
}

/// 构造发送句柄（客户端 / 独立服务共用）。
fn make_handle(tx: SyncSender<QueuedCaption>) -> WsHandle {
    WsHandle {
        tx,
        warn: Arc::new(Mutex::new(DropWarn {
            last: Instant::now(),
            count: 0,
        })),
    }
}

pub fn serve(
    channel: String,
    stop: Arc<AtomicBool>,
    language: Option<Arc<LanguageSelection>>,
    commands: Option<SyncSender<Command>>,
    port: u16,
) -> anyhow::Result<WsHandle> {
    let address = (std::net::Ipv4Addr::LOCALHOST, port);
    let listener = TcpListener::bind(address)
        .map_err(|error| anyhow::anyhow!("无法监听 127.0.0.1:{port}：{error}"))?;
    listener.set_nonblocking(true)?;
    eprintln!("NowSub API: ws://{}/v1/captions", listener.local_addr()?);
    let (tx, rx) = sync_channel(QUEUE_CAP);
    thread::Builder::new()
        .name("ws-standalone".into())
        .spawn(move || {
            run_standalone_server(
                listener,
                &channel,
                &rx,
                &stop,
                language.as_deref(),
                commands.as_ref(),
            )
        })?;
    Ok(make_handle(tx))
}

struct CaptionEndpoint;

impl Callback for CaptionEndpoint {
    fn on_request(self, request: &Request, response: Response) -> Result<Response, ErrorResponse> {
        if request.uri().path() != "/v1/captions" || request.headers().contains_key("origin") {
            return Err(tungstenite::http::Response::builder()
                .status(tungstenite::http::StatusCode::FORBIDDEN)
                .body(None)
                .unwrap());
        }
        Ok(response)
    }
}

type ServerSocket = WebSocket<TcpStream>;
type PendingHandshake = MidHandshake<ServerHandshake<TcpStream, CaptionEndpoint>>;

type CommandReplies = VecDeque<Receiver<serde_json::Value>>;

fn keep_socket(result: tungstenite::Result<()>) -> bool {
    result.is_ok() || matches!(result, Err(Error::Io(err)) if err.kind() == ErrorKind::WouldBlock)
}

fn service_client(
    socket: &mut ServerSocket,
    language: Option<&LanguageSelection>,
    commands: Option<&SyncSender<Command>>,
    pending: &mut CommandReplies,
) -> bool {
    while let Some(reply) = pending.front() {
        match reply.try_recv() {
            Ok(snapshot) => {
                pending.pop_front();
                if !keep_socket(socket.write(Message::Text(snapshot.to_string()))) {
                    return false;
                }
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                pending.pop_front();
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => break,
        }
    }
    for _ in 0..8 {
        match socket.read() {
            Ok(Message::Text(text)) => {
                if language.is_some() || commands.is_some() {
                    let message: serde_json::Value = match serde_json::from_str(&text) {
                        Ok(message) => message,
                        Err(_) => continue,
                    };
                    if let Some(language) = language.filter(|_| message["type"] == "set_language") {
                        if let Some(index) =
                            message["lang"].as_str().and_then(LanguageSelection::index)
                        {
                            language.select(index);
                            let applied =
                                json!({"type": "language", "lang": LIVE_LANGUAGES[index]});
                            if !keep_socket(socket.write(Message::Text(applied.to_string()))) {
                                return false;
                            }
                        }
                    }
                    if let Some(commands) = commands {
                        let (reply, response) = sync_channel(1);
                        let (command, response_type) = match message["type"].as_str() {
                            Some("get_inputs") => (
                                Command::Input(InputRequest {
                                    selection: None,
                                    reply,
                                }),
                                "inputs",
                            ),
                            Some("set_input") => {
                                let Some(id) = message["id"].as_str() else {
                                    continue;
                                };
                                (
                                    Command::Input(InputRequest {
                                        selection: Some(id.into()),
                                        reply,
                                    }),
                                    "inputs",
                                )
                            }
                            Some("get_translation") => (
                                Command::Translation(TranslationRequest {
                                    enabled: None,
                                    reply,
                                }),
                                "translation",
                            ),
                            Some("set_translation") => {
                                let Some(enabled) = message["enabled"].as_bool() else {
                                    continue;
                                };
                                (
                                    Command::Translation(TranslationRequest {
                                        enabled: Some(enabled),
                                        reply,
                                    }),
                                    "translation",
                                )
                            }
                            _ => continue,
                        };
                        if pending.len() < control::QUEUE_CAP && commands.try_send(command).is_ok()
                        {
                            pending.push_back(response);
                        } else if !keep_socket(socket.write(Message::Text(
                            json!({
                                "type":response_type,
                                "error":if response_type == "inputs" {"Input control busy"} else {"翻译控制忙，请重试"}
                            })
                            .to_string(),
                        ))) {
                            return false;
                        }
                    }
                }
            }
            Ok(Message::Close(_)) => {
                let _ = socket.flush();
                return false;
            }
            Ok(_) => {}
            Err(Error::Io(err)) if err.kind() == ErrorKind::WouldBlock => break,
            Err(_) => return false,
        }
    }
    keep_socket(socket.flush())
}

fn run_standalone_server(
    listener: TcpListener,
    channel: &str,
    rx: &Receiver<QueuedCaption>,
    stop: &AtomicBool,
    language: Option<&LanguageSelection>,
    commands: Option<&SyncSender<Command>>,
) {
    let mut clients = Vec::new();
    let mut pending: VecDeque<(PendingHandshake, Instant)> = VecDeque::new();
    let config = WebSocketConfig {
        max_write_buffer_size: 256 * 1024,
        max_message_size: Some(4096),
        max_frame_size: Some(4096),
        ..Default::default()
    };

    while !stop.load(Ordering::SeqCst) {
        for _ in 0..16 {
            match listener.accept() {
                Ok((stream, peer)) => {
                    if clients.len() + pending.len() >= 32 || stream.set_nonblocking(true).is_err()
                    {
                        continue;
                    }
                    match tungstenite::accept_hdr_with_config(stream, CaptionEndpoint, Some(config))
                    {
                        Ok(socket) => {
                            eprintln!("[ws] standalone client connected: {peer}");
                            clients.push((socket, CommandReplies::default()));
                        }
                        Err(HandshakeError::Interrupted(handshake)) => {
                            pending.push_back((handshake, Instant::now()))
                        }
                        Err(HandshakeError::Failure(e)) => {
                            eprintln!("[ws] standalone handshake failed ({peer}): {e}")
                        }
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) => {
                    eprintln!("[ws] standalone accept failed: {e}");
                    break;
                }
            }
        }

        for _ in 0..pending.len() {
            let (handshake, started) = pending.pop_front().unwrap();
            if started.elapsed() >= IO_TIMEOUT {
                continue;
            }
            match handshake.handshake() {
                Ok(socket) => clients.push((socket, CommandReplies::default())),
                Err(HandshakeError::Interrupted(handshake)) => {
                    pending.push_back((handshake, started));
                }
                Err(HandshakeError::Failure(_)) => {}
            }
        }
        clients.retain_mut(|(socket, pending)| service_client(socket, language, commands, pending));

        match rx.recv_timeout(Duration::from_millis(15)) {
            Ok(message) if message.language == language.map(LanguageSelection::get) => {
                let payload = to_json(channel, &message.caption);
                clients.retain_mut(|(socket, _)| {
                    keep_socket(socket.send(Message::Text(payload.clone())))
                });
            }
            Ok(_) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
        }
    }

    for (socket, _) in &mut clients {
        let _ = socket.close(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caption(text: &str) -> Broadcast {
        Broadcast {
            translation: None,
            text: text.into(),
            lang: Some("zh".into()),
            final_: true,
            emotion: None,
            event: None,
            t0: Some(123),
            dur: Some(456),
        }
    }

    fn connect(addr: std::net::SocketAddr) -> ServerSocket {
        let stream = TcpStream::connect(addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let url = format!("ws://{addr}/v1/captions");
        tungstenite::client(url, stream).unwrap().0
    }

    fn receive(client: &mut ServerSocket) -> serde_json::Value {
        serde_json::from_str(&client.read().unwrap().into_text().unwrap()).unwrap()
    }

    #[test]
    fn standalone_broadcasts_recognition_json() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let (tx, rx) = sync_channel(4);
        let stop = Arc::new(AtomicBool::new(false));
        let server_stop = stop.clone();
        let server = thread::spawn(move || {
            run_standalone_server(listener, "speech", &rx, &server_stop, None, None)
        });

        let mut client = connect(addr);
        make_handle(tx).send(caption("测试语音"), None);

        let value = receive(&mut client);
        assert_eq!(value["type"], "caption");
        assert_eq!(value["channel"], "speech");
        assert_eq!(value["data"]["text"], "测试语音");
        assert_eq!(value["data"]["final"], true);
        assert_eq!(value["data"]["t0"], 123);
        assert_eq!(value["data"]["dur"], 456);

        stop.store(true, Ordering::SeqCst);
        server.join().unwrap();
    }

    #[test]
    fn language_switch_rejects_stale_captions_and_input_requests_keep_order() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let (tx, rx) = sync_channel(4);
        let (input_tx, input_rx) = sync_channel(control::QUEUE_CAP);
        let language = Arc::new(LanguageSelection::new("zh"));
        let server_language = language.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let server_stop = stop.clone();
        let server = thread::spawn(move || {
            run_standalone_server(
                listener,
                "speech",
                &rx,
                &server_stop,
                Some(&server_language),
                Some(&input_tx),
            )
        });
        let mut client = connect(addr);
        let old_language = language.get();
        for request in [
            json!({"type":"get_inputs"}),
            json!({"type":"set_input","id":"device-2"}),
            json!({"type":"set_language","lang":"ja"}),
            json!({"type":"set_language","lang":"zh"}),
        ] {
            client.send(Message::Text(request.to_string())).unwrap();
        }
        assert_eq!(receive(&mut client), json!({"type":"language","lang":"ja"}));
        assert_eq!(receive(&mut client), json!({"type":"language","lang":"zh"}));
        let timeout = Duration::from_secs(2);
        let Command::Input(first) = input_rx.recv_timeout(timeout).unwrap() else {
            panic!("expected input query");
        };
        let Command::Input(second) = input_rx.recv_timeout(timeout).unwrap() else {
            panic!("expected input selection");
        };
        assert_eq!(first.selection, None);
        assert_eq!(second.selection.as_deref(), Some("device-2"));
        first
            .reply
            .send(json!({"type":"inputs","active":"First microphone"}))
            .unwrap();
        second
            .reply
            .send(json!({"type":"inputs","active":"Second microphone"}))
            .unwrap();
        assert_eq!(receive(&mut client)["active"], "First microphone");
        assert_eq!(receive(&mut client)["active"], "Second microphone");

        let handle = make_handle(tx);
        handle.send(caption("旧字幕"), Some(old_language));
        handle.send(caption("新字幕"), Some(language.get()));
        assert_eq!(receive(&mut client)["data"]["text"], "新字幕");
        stop.store(true, Ordering::SeqCst);
        server.join().unwrap();
    }

    #[test]
    fn translation_controls_share_the_v1_socket_and_acknowledge_the_applied_state() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let (_caption_tx, captions) = sync_channel(1);
        let (command_tx, commands) = sync_channel(control::QUEUE_CAP);
        let stop = Arc::new(AtomicBool::new(false));
        let server_stop = stop.clone();
        let server = thread::spawn(move || {
            run_standalone_server(
                listener,
                "speech",
                &captions,
                &server_stop,
                None,
                Some(&command_tx),
            )
        });
        let mut client = connect(addr);
        let mut stage = None;
        for (message, expected) in [
            (json!({"type":"get_translation"}), false),
            (json!({"type":"set_translation","enabled":true}), true),
            (json!({"type":"get_translation"}), true),
            (json!({"type":"set_translation","enabled":false}), false),
        ] {
            client.send(Message::Text(message.to_string())).unwrap();
            let Command::Translation(request) =
                commands.recv_timeout(Duration::from_secs(2)).unwrap()
            else {
                panic!("expected translation request");
            };
            request.apply(&mut stage, || Ok(()));
            assert_eq!(
                receive(&mut client),
                json!({"type":"translation","enabled":expected})
            );
        }
        stop.store(true, Ordering::SeqCst);
        server.join().unwrap();
    }
}
