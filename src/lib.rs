//! Roc platform host implementation for Roc's direct-symbol host ABI.

#![allow(improper_ctypes_definitions)]

use core::ptr::NonNull;
use std::collections::HashMap;
use std::ffi::{c_char, c_void};
use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::mem::ManuallyDrop;
use std::os::fd::AsRawFd;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc, LazyLock,
};

use crossterm::{cursor, terminal, ExecutableCommand};

mod roc_platform_abi;
use crate::roc_platform_abi::*;

// ---------------------------------------------------------------------------
// Global Roc host context (needed for roc_alloc / roc_dealloc callbacks called
// by Roc-generated code without any explicit context argument).
// ---------------------------------------------------------------------------

static DEBUG_OR_EXPECT_CALLED: AtomicBool = AtomicBool::new(false);
static mut ROC_HOST: *mut RocHost = core::ptr::null_mut();

fn set_roc_host(roc_host: *mut RocHost) {
    unsafe {
        ROC_HOST = roc_host;
    }
}

fn roc_host_ptr() -> *mut RocHost {
    unsafe {
        if ROC_HOST.is_null() {
            eprintln!("roc host error: RocHost not initialized");
            std::process::exit(1);
        }
        ROC_HOST
    }
}

#[no_mangle]
pub extern "C" fn roc_alloc(length: usize, alignment: usize) -> NonNull<c_void> {
    unsafe { DefaultAllocators::roc_alloc(roc_host_ptr(), length, alignment) }
}

#[no_mangle]
pub extern "C" fn roc_dealloc(ptr: *mut c_void, alignment: usize) {
    unsafe { DefaultAllocators::roc_dealloc(roc_host_ptr(), ptr, alignment) }
}

#[no_mangle]
pub extern "C" fn roc_realloc(
    ptr: *mut c_void,
    new_length: usize,
    alignment: usize,
) -> NonNull<c_void> {
    unsafe { DefaultAllocators::roc_realloc(roc_host_ptr(), ptr, new_length, alignment) }
}

#[no_mangle]
pub extern "C" fn roc_dbg(bytes: *const u8, len: usize) {
    unsafe {
        DEBUG_OR_EXPECT_CALLED.store(true, Ordering::Release);
        DefaultHandlers::roc_dbg(roc_host_ptr(), bytes, len);
    }
}

#[no_mangle]
pub extern "C" fn roc_expect_failed(bytes: *const u8, len: usize) {
    unsafe {
        DEBUG_OR_EXPECT_CALLED.store(true, Ordering::Release);
        DefaultHandlers::roc_expect_failed(roc_host_ptr(), bytes, len);
    }
}

#[no_mangle]
pub extern "C" fn roc_crashed(bytes: *const u8, len: usize) {
    unsafe { DefaultHandlers::roc_crashed(roc_host_ptr(), bytes, len) }
}

// ---------------------------------------------------------------------------
// TCP (server + client connections)
// ---------------------------------------------------------------------------

/// Source of unique stream ids, shared by accepted and outgoing connections.
static NEXT_STREAM_ID: AtomicU64 = AtomicU64::new(1);

fn next_stream_id() -> u64 {
    NEXT_STREAM_ID.fetch_add(1, Ordering::Relaxed)
}

/// Identifies one entry of `Subscriptions.tcp_connections`. Repeated
/// `address`/`port` pairs are told apart by their occurrence index.
#[derive(Clone, PartialEq, Eq, Hash)]
struct TcpClientKey {
    address: String,
    port: u16,
    occurrence: usize,
}

/// Where a stream came from, so events can be routed to the right callbacks.
enum TcpOrigin {
    /// Accepted by the `accept_tcp_connection` listener.
    Server,
    /// Opened for a `tcp_connections` entry.
    Client(TcpClientKey),
}

/// Events produced by listener/connector/reader threads and consumed by the main loop.
enum TcpEvent {
    /// A connection was established. The `TcpStream` is a writable clone for
    /// the main thread. `accepted` is true for server-side connections.
    Connected {
        id: u64,
        writer: std::net::TcpStream,
        accepted: bool,
    },
    /// An outgoing connection attempt failed.
    ConnectFailed(u64),
    /// A connection closed or encountered a read error.
    Disconnected(u64),
    /// Bytes received on a connection.
    Data(u64, Vec<u8>),
}

/// TCP state owned exclusively by the main loop.
struct TcpState {
    event_tx: mpsc::Sender<TcpEvent>,
    event_rx: mpsc::Receiver<TcpEvent>,
    /// Read end of a Unix notification pipe — polled alongside stdin.
    notify_rx: i32,
    /// Write end of the pipe — written by TCP threads to wake the poll loop.
    /// `i32` is `Copy`, so threads capture this value directly.
    notify_tx: i32,
    /// Writable handle per open connection, keyed by the stream id.
    writers: HashMap<u64, std::net::TcpStream>,
    /// Origin of every stream that is connecting or connected. Streams that
    /// are no longer wanted are removed so their late events are ignored.
    origins: HashMap<u64, TcpOrigin>,
    /// Stream id of the connection (pending or open) for each subscribed entry.
    clients: HashMap<TcpClientKey, u64>,
}

impl Drop for TcpState {
    fn drop(&mut self) {
        unsafe {
            libc::close(self.notify_rx);
            libc::close(self.notify_tx);
        }
    }
}

/// Write one byte to the notification pipe to unblock `poll()` in the main loop.
fn pipe_notify(fd: i32) {
    unsafe { libc::write(fd, [0u8].as_ptr() as *const _, 1) };
}

fn send_tcp_event(tx: &mpsc::Sender<TcpEvent>, notify_fd: i32, event: TcpEvent) {
    if tx.send(event).is_ok() {
        pipe_notify(notify_fd);
    }
}

/// Read from `stream` until it closes, forwarding data to the main loop.
fn run_tcp_reader(
    id: u64,
    stream: std::net::TcpStream,
    tx: mpsc::Sender<TcpEvent>,
    notify_fd: i32,
) {
    let mut buf = [0u8; 4096];
    loop {
        match (&stream).read(&mut buf) {
            Ok(0) | Err(_) => {
                send_tcp_event(&tx, notify_fd, TcpEvent::Disconnected(id));
                break;
            }
            Ok(n) => send_tcp_event(&tx, notify_fd, TcpEvent::Data(id, buf[..n].to_vec())),
        }
    }
}

/// Compute the keys for all entries of `subs.tcp_connections`, in list order.
fn tcp_client_keys(subs: &Subscriptions) -> Vec<TcpClientKey> {
    let mut seen: HashMap<(String, u16), usize> = HashMap::new();
    subs.tcp_connections
        .as_slice()
        .iter()
        .map(|entry| {
            let address = entry.address.as_str().to_owned();
            let count = seen.entry((address.clone(), entry.port)).or_insert(0);
            let occurrence = *count;
            *count += 1;
            TcpClientKey {
                address,
                port: entry.port,
                occurrence,
            }
        })
        .collect()
}

/// Element type of `Subscriptions.tcp_connections`.
type SubscriptionsTcpConnectionsEntry = AnonStruct4399ce1c7a97b829;

/// Find the `tcp_connections` entry matching `key` in the current subscriptions.
fn find_tcp_connection<'a>(
    subs: &'a Subscriptions,
    key: &TcpClientKey,
) -> Option<&'a SubscriptionsTcpConnectionsEntry> {
    tcp_client_keys(subs)
        .iter()
        .position(|k| k == key)
        .and_then(|i| subs.tcp_connections.as_slice().get(i))
}

impl TcpState {
    fn new() -> TcpState {
        let (event_tx, event_rx) = mpsc::channel::<TcpEvent>();
        let mut pipe_fds = [0i32; 2];
        unsafe { libc::pipe(pipe_fds.as_mut_ptr()) };
        TcpState {
            event_tx,
            event_rx,
            notify_rx: pipe_fds[0],
            notify_tx: pipe_fds[1],
            writers: HashMap::new(),
            origins: HashMap::new(),
            clients: HashMap::new(),
        }
    }

    /// Bind a TCP listener and start accepting connections in the background.
    fn start_server(&self, host: &str, port: u16) {
        let addr = format!("{}:{}", host, port);
        let listener = match std::net::TcpListener::bind(&addr) {
            Ok(l) => l,
            Err(e) => {
                eprintln!("TCP server: bind error on {}: {}", addr, e);
                return;
            }
        };

        let tx = self.event_tx.clone();
        let notify_fd = self.notify_tx;
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let stream = match stream {
                    Ok(s) => s,
                    Err(_) => break,
                };
                let writer = match stream.try_clone() {
                    Ok(w) => w,
                    Err(_) => continue,
                };
                let id = next_stream_id();
                send_tcp_event(
                    &tx,
                    notify_fd,
                    TcpEvent::Connected {
                        id,
                        writer,
                        accepted: true,
                    },
                );
                let tx2 = tx.clone();
                std::thread::spawn(move || run_tcp_reader(id, stream, tx2, notify_fd));
            }
        });
    }

    /// Open connections for new `tcp_connections` entries and close
    /// connections whose entries were removed.
    fn sync_clients(&mut self, subs: &Subscriptions) {
        let wanted = tcp_client_keys(subs);

        let removed: Vec<TcpClientKey> = self
            .clients
            .keys()
            .filter(|key| !wanted.contains(key))
            .cloned()
            .collect();
        for key in removed {
            if let Some(id) = self.clients.remove(&key) {
                self.close(id);
            }
        }

        for key in wanted {
            if !self.clients.contains_key(&key) {
                self.connect(key);
            }
        }
    }

    /// Start connecting to `key` in the background.
    fn connect(&mut self, key: TcpClientKey) {
        let id = next_stream_id();
        let addr = format!("{}:{}", key.address, key.port);
        self.clients.insert(key.clone(), id);
        self.origins.insert(id, TcpOrigin::Client(key));

        let tx = self.event_tx.clone();
        let notify_fd = self.notify_tx;
        std::thread::spawn(move || {
            let stream = match std::net::TcpStream::connect(&addr) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("TCP client: connect error to {}: {}", addr, e);
                    send_tcp_event(&tx, notify_fd, TcpEvent::ConnectFailed(id));
                    return;
                }
            };
            let writer = match stream.try_clone() {
                Ok(w) => w,
                Err(_) => {
                    send_tcp_event(&tx, notify_fd, TcpEvent::ConnectFailed(id));
                    return;
                }
            };
            send_tcp_event(
                &tx,
                notify_fd,
                TcpEvent::Connected {
                    id,
                    writer,
                    accepted: false,
                },
            );
            run_tcp_reader(id, stream, tx, notify_fd);
        });
    }

    /// Forget stream `id` and shut its socket down. Any later events for it
    /// are ignored.
    fn close(&mut self, id: u64) {
        self.origins.remove(&id);
        if let Some(writer) = self.writers.remove(&id) {
            let _ = writer.shutdown(std::net::Shutdown::Both);
        }
    }

    /// Update bookkeeping for one TCP event and build the Roc event for it,
    /// if the app is subscribed to it.
    fn handle_event(
        &mut self,
        ev: TcpEvent,
        subs: &Subscriptions,
        roc_host: &RocHost,
    ) -> Option<*mut c_void> {
        match ev {
            TcpEvent::Connected {
                id,
                writer,
                accepted: true,
            } => {
                self.origins.insert(id, TcpOrigin::Server);
                self.writers.insert(id, writer);
                tcp_connected_roc_event(subs, &TcpOrigin::Server, id)
            }
            TcpEvent::Connected {
                id,
                writer,
                accepted: false,
            } => match self.origins.get(&id) {
                Some(origin) => {
                    let event = tcp_connected_roc_event(subs, origin, id);
                    self.writers.insert(id, writer);
                    event
                }
                None => {
                    // The entry was removed while connecting.
                    let _ = writer.shutdown(std::net::Shutdown::Both);
                    None
                }
            },
            TcpEvent::ConnectFailed(id) => {
                if let Some(TcpOrigin::Client(key)) = self.origins.remove(&id) {
                    if self.clients.get(&key) == Some(&id) {
                        self.clients.remove(&key);
                    }
                }
                None
            }
            TcpEvent::Disconnected(id) => {
                self.writers.remove(&id);
                let origin = self.origins.remove(&id)?;
                if let TcpOrigin::Client(ref key) = origin {
                    if self.clients.get(key) == Some(&id) {
                        self.clients.remove(key);
                    }
                }
                tcp_disconnected_roc_event(subs, &origin, id)
            }
            TcpEvent::Data(id, data) => {
                if self.writers.contains_key(&id) {
                    tcp_receive_roc_event(subs, id, &data, roc_host)
                } else {
                    None
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// HTTP support
// ---------------------------------------------------------------------------

/// Tokio runtime for async HTTP requests.
static TOKIO_RUNTIME: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()
        .expect("failed to build tokio runtime")
});

/// Wrapper to make `RocErasedCallable` (a raw pointer) sendable across threads.
/// Safe because:
///  - The main thread has exclusive ownership (refcount = 1) while the callback
///    is in-flight.
///  - The background thread never reads through the pointer; it just stores it
///    and sends it back over the channel.
struct SendableCallback(RocErasedCallable);
unsafe impl Send for SendableCallback {}

/// Raw (non-Roc) result of an HTTP request, produced by a background thread.
enum HttpRawResult {
    Ok {
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    },
    Err(String),
}

/// Pending HTTP response waiting to be turned into a Roc event on the main thread.
struct HttpPendingResponse {
    callback: SendableCallback,
    result: HttpRawResult,
}

/// State for outstanding HTTP requests, owned by the main loop.
struct HttpState {
    response_rx: mpsc::Receiver<HttpPendingResponse>,
    response_tx: mpsc::Sender<HttpPendingResponse>,
    /// Read end of a Unix notification pipe — polled alongside stdin.
    notify_rx: i32,
    /// Write end of the pipe — written by HTTP threads to wake the poll loop.
    notify_tx: i32,
}

impl Drop for HttpState {
    fn drop(&mut self) {
        unsafe {
            libc::close(self.notify_rx);
            libc::close(self.notify_tx);
        }
    }
}

fn create_http_state() -> HttpState {
    let (tx, rx) = mpsc::channel();
    let mut pipe_fds = [0i32; 2];
    unsafe { libc::pipe(pipe_fds.as_mut_ptr()) };
    HttpState {
        response_rx: rx,
        response_tx: tx,
        notify_rx: pipe_fds[0],
        notify_tx: pipe_fds[1],
    }
}

type HyperRequest = hyper::Request<http_body_util::Full<bytes::Bytes>>;

fn https_connector(
) -> hyper_rustls::HttpsConnector<hyper_util::client::legacy::connect::HttpConnector> {
    let mut http = hyper_util::client::legacy::connect::HttpConnector::new();
    http.enforce_http(false);
    hyper_rustls::HttpsConnectorBuilder::new()
        .with_webpki_roots()
        .https_or_http()
        .enable_http1()
        .wrap_connector(http)
}

async fn async_http_request(request: HyperRequest) -> HttpRawResult {
    use http_body_util::BodyExt;
    use hyper_util::client::legacy::Client;
    use hyper_util::rt::TokioExecutor;

    let client: Client<_, http_body_util::Full<bytes::Bytes>> =
        Client::builder(TokioExecutor::new()).build(https_connector());

    match client.request(request).await {
        Ok(response) => {
            let status = response.status().as_u16();
            let headers: Vec<(String, String)> = response
                .headers()
                .iter()
                .map(|(name, value)| {
                    (
                        name.as_str().to_owned(),
                        std::str::from_utf8(value.as_bytes())
                            .unwrap_or_default()
                            .to_owned(),
                    )
                })
                .collect();
            match response.into_body().collect().await {
                Ok(collected) => HttpRawResult::Ok {
                    status,
                    headers,
                    body: collected.to_bytes().to_vec(),
                },
                Err(e) => HttpRawResult::Err(format!("failed to read response body: {}", e)),
            }
        }
        Err(err) => HttpRawResult::Err(err.to_string()),
    }
}

fn do_http_request(
    url: &str,
    method: &str,
    headers: &[(String, String)],
    body: &[u8],
) -> HttpRawResult {
    let hyper_method = match method {
        "GET" => hyper::Method::GET,
        "POST" => hyper::Method::POST,
        "PUT" => hyper::Method::PUT,
        "DELETE" => hyper::Method::DELETE,
        "PATCH" => hyper::Method::PATCH,
        "HEAD" => hyper::Method::HEAD,
        "OPTIONS" => hyper::Method::OPTIONS,
        other => match hyper::Method::from_bytes(other.as_bytes()) {
            Ok(m) => m,
            Err(e) => return HttpRawResult::Err(format!("invalid HTTP method: {}", e)),
        },
    };

    let mut builder = hyper::Request::builder().method(hyper_method).uri(url);

    for (name, value) in headers {
        builder = builder.header(name.as_str(), value.as_str());
    }

    let body_bytes = bytes::Bytes::from(body.to_vec());
    let request = match builder.body(http_body_util::Full::new(body_bytes)) {
        Ok(r) => r,
        Err(e) => return HttpRawResult::Err(format!("failed to build HTTP request: {}", e)),
    };

    TOKIO_RUNTIME.block_on(async_http_request(request))
}

/// Allocate a Roc list of HttpHeader (`AnonStruct82a96c5d55d63488`) from Rust string pairs.
fn build_roc_header_list(
    headers: &[(String, String)],
    roc_host: &RocHost,
) -> RocListWith<AnonStruct82a96c5d55d63488, true> {
    if headers.is_empty() {
        return RocListWith::empty();
    }
    let list = unsafe {
        RocListWith::<AnonStruct82a96c5d55d63488, true>::allocate(headers.len(), roc_host)
    };
    for (i, (name, value)) in headers.iter().enumerate() {
        let header = AnonStruct82a96c5d55d63488 {
            name: RocStr::from_str(name, roc_host),
            value: RocStr::from_str(value, roc_host),
        };
        unsafe { list.elements.add(i).write(header) };
    }
    list
}

/// Convert a raw HTTP result into a Roc `NetworkErrorOrResponse` value.
fn build_roc_http_response(result: HttpRawResult, roc_host: &RocHost) -> NetworkErrorOrResponse {
    match result {
        HttpRawResult::Ok {
            status,
            headers,
            body,
        } => {
            let roc_body = unsafe { RocListWith::<u8, false>::from_slice(&body, roc_host) };
            let roc_headers = build_roc_header_list(&headers, roc_host);
            let response_payload = AnonStructA14cd3b7d5755441 {
                body: roc_body,
                headers: roc_headers,
                status,
            };
            NetworkErrorOrResponse {
                payload: NetworkErrorOrResponsePayload {
                    response: ManuallyDrop::new(response_payload),
                },
                tag: NetworkErrorOrResponseTag::Response,
            }
        }
        HttpRawResult::Err(msg) => {
            let roc_msg = RocStr::from_str(&msg, roc_host);
            NetworkErrorOrResponse {
                payload: NetworkErrorOrResponsePayload {
                    network_error: ManuallyDrop::new(roc_msg),
                },
                tag: NetworkErrorOrResponseTag::NetworkError,
            }
        }
    }
}

// ---------------------------------------------------------------------------
// File system support (ReadFile / ListFiles)
// ---------------------------------------------------------------------------

/// Raw (non-Roc) result of a file system operation, produced by a background thread.
enum FsRawResult {
    Read(Result<Vec<u8>, String>),
    List(Result<Vec<String>, String>),
}

/// Pending file system result waiting to be turned into a Roc event on the main thread.
struct FsPending {
    callback: SendableCallback,
    result: FsRawResult,
}

/// State for outstanding file system requests, owned by the main loop.
struct FsState {
    result_rx: mpsc::Receiver<FsPending>,
    result_tx: mpsc::Sender<FsPending>,
    /// Read end of a Unix notification pipe — polled alongside stdin.
    notify_rx: i32,
    /// Write end of the pipe — written by worker threads to wake the poll loop.
    notify_tx: i32,
}

impl Drop for FsState {
    fn drop(&mut self) {
        unsafe {
            libc::close(self.notify_rx);
            libc::close(self.notify_tx);
        }
    }
}

fn create_fs_state() -> FsState {
    let (tx, rx) = mpsc::channel();
    let mut pipe_fds = [0i32; 2];
    unsafe { libc::pipe(pipe_fds.as_mut_ptr()) };
    FsState {
        result_rx: rx,
        result_tx: tx,
        notify_rx: pipe_fds[0],
        notify_tx: pipe_fds[1],
    }
}

/// Read the whole file as bytes.
fn read_file(filename: &str) -> Result<Vec<u8>, String> {
    std::fs::read(filename).map_err(|e| format!("failed to read {}: {}", filename, e))
}

/// List the entries below `root`, as `root` joined with each entry name.
/// With `recursive`, directories are descended into at any depth. Symlinks are
/// listed but never followed. The result is sorted.
fn list_files(root: &str, recursive: bool) -> Result<Vec<String>, String> {
    let mut found: Vec<String> = Vec::new();
    // Explicit stack rather than recursion so deep trees cannot overflow it.
    let mut pending = vec![std::path::PathBuf::from(root)];
    while let Some(dir) = pending.pop() {
        let read_dir = std::fs::read_dir(&dir)
            .map_err(|e| format!("failed to list {}: {}", dir.display(), e))?;
        for entry in read_dir {
            let entry = entry.map_err(|e| format!("failed to list {}: {}", dir.display(), e))?;
            let path = entry.path();
            found.push(path.to_string_lossy().into_owned());
            // `DirEntry::file_type` does not follow symlinks.
            let is_real_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if recursive && is_real_dir {
                pending.push(path);
            }
        }
    }
    found.sort();
    Ok(found)
}

/// Convert a raw file system result into the Roc event for its callback.
/// Ownership of the callback is transferred to Roc.
fn fs_result_roc_event(pending: FsPending, roc_host: &RocHost) -> *mut c_void {
    match pending.result {
        FsRawResult::Read(result) => {
            let roc_result = match result {
                Ok(bytes) => {
                    let contents = unsafe { RocListWith::<u8, false>::from_slice(&bytes, roc_host) };
                    ContentsOrReadError {
                        payload: ContentsOrReadErrorPayload {
                            contents: ManuallyDrop::new(contents),
                        },
                        tag: ContentsOrReadErrorTag::Contents,
                    }
                }
                Err(msg) => ContentsOrReadError {
                    payload: ContentsOrReadErrorPayload {
                        read_error: ManuallyDrop::new(RocStr::from_str(&msg, roc_host)),
                    },
                    tag: ContentsOrReadErrorTag::ReadError,
                },
            };
            unsafe { make_event_from_read_file_result(pending.callback.0, roc_result) }
        }
        FsRawResult::List(result) => {
            let roc_result = match result {
                Ok(paths) => {
                    let list = if paths.is_empty() {
                        RocListWith::<RocStr, true>::empty()
                    } else {
                        let list =
                            unsafe { RocListWith::<RocStr, true>::allocate(paths.len(), roc_host) };
                        for (i, path) in paths.iter().enumerate() {
                            unsafe { list.elements.add(i).write(RocStr::from_str(path, roc_host)) };
                        }
                        list
                    };
                    EntriesOrListError {
                        payload: EntriesOrListErrorPayload {
                            entries: ManuallyDrop::new(list),
                        },
                        tag: EntriesOrListErrorTag::Entries,
                    }
                }
                Err(msg) => EntriesOrListError {
                    payload: EntriesOrListErrorPayload {
                        list_error: ManuallyDrop::new(RocStr::from_str(&msg, roc_host)),
                    },
                    tag: EntriesOrListErrorTag::ListError,
                },
            };
            unsafe { make_event_from_list_files_result(pending.callback.0, roc_result) }
        }
    }
}

// ---------------------------------------------------------------------------
// Utility
// ---------------------------------------------------------------------------

fn get_current_time_nanos() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u64
}

fn make_context() -> Context {
    Context {
        now_nanos: get_current_time_nanos(),
    }
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

#[no_mangle]
pub extern "C" fn main(argc: i32, argv: *const *const c_char) -> i32 {
    rust_main(argc, argv).unwrap()
}

pub fn rust_main(_argc: i32, _argv: *const *const c_char) -> std::io::Result<i32> {
    let mut roc_host = make_roc_host(core::ptr::null_mut());
    set_roc_host(&mut roc_host);

    let mut stdout = std::io::stdout();
    _ = stdout.execute(terminal::EnterAlternateScreen);
    _ = terminal::enable_raw_mode();
    _ = stdout.execute(terminal::Clear(terminal::ClearType::All));

    let (columns, rows) = terminal::size().unwrap_or((80, 24));
    let terminal_settings = TerminalSettings {
        width: columns as u64,
        height: rows as u64,
    };

    let ctx = make_context();

    let env_strings = std::env::vars().collect::<Vec<(String, String)>>();
    let env_roc_str = env_strings
        .into_iter()
        .map(|(k, v)| AnonStruct77eaba63dfee299d {
            _0: RocStr::from_str(&k, &roc_host),
            _1: RocStr::from_str(&v, &roc_host),
        })
        .collect::<Vec<AnonStruct77eaba63dfee299d>>();

    let env: RocList<AnonStruct77eaba63dfee299d> =
        unsafe { RocList::from_slice(env_roc_str.as_slice(), &roc_host) };

    let result = unsafe { roc_init(env, ctx, RocList::<RocStr>::empty()) };
    let init_effects = result.effects;
    let mut current_model = result.m;
    let mut current_subs = result.sub;

    // The TCP server is started once, based on the init subscription.
    // TODO: accept_tcp_connection changes after init are not propagated.
    let mut tcp = TcpState::new();
    if let SubscriptionsAcceptTcpConnectionResultTag::Ok = current_subs.accept_tcp_connection.tag {
        let p = unsafe {
            current_subs
                .accept_tcp_connection
                .borrow_payload_ok_unchecked()
        };
        tcp.start_server(p.host.as_str(), p.port);
    }
    tcp.sync_clients(&current_subs);

    // HTTP state is always initialized; background threads are spawned on demand.
    let http = create_http_state();
    let fs = create_fs_state();

    if let Some(code) = handle_effects(init_effects.as_slice(), &mut tcp, &http, &fs, &roc_host) {
        cleanup_terminal(&mut stdout);
        return Ok(code as i32);
    }

    loop {
        // `roc_view` calls `Box.unbox` on the model, so incref first to keep a
        // live reference for the subsequent `roc_update` call.
        unsafe { incref_box(current_model, 1) };

        let view_result = unsafe { roc_view(terminal_settings, current_model) };
        match view_result.tag {
            ViewForHostResultTag::Ok => {
                _ = stdout.execute(terminal::Clear(terminal::ClearType::All));
                _ = stdout.execute(cursor::MoveTo(0, 0));
                let rows = unsafe { view_result.payload.ok };
                for row in rows.as_slice() {
                    _ = write!(stdout, "{}", row.as_str());
                    _ = stdout.execute(cursor::MoveToNextLine(1));
                }
            }
            ViewForHostResultTag::Err => {}
        }

        let event = match wait_for_next_event(&current_subs, &mut tcp, &http, &fs, &roc_host) {
            Some(e) => e,
            None => {
                cleanup_terminal(&mut stdout);
                return Ok(2);
            }
        };

        let ctx = make_context();
        let update_result = unsafe { roc_update(ctx, current_model, event) };
        if let Some(code) = handle_effects(
            update_result.effects.as_slice(),
            &mut tcp,
            &http,
            &fs,
            &roc_host,
        ) {
            cleanup_terminal(&mut stdout);
            return Ok(code as i32);
        }
        current_model = update_result.m;
        current_subs = update_result.sub;
        tcp.sync_clients(&current_subs);
    }
}

// ---------------------------------------------------------------------------
// Event waiting — multiplexes stdin, the TCP notification pipe, and the HTTP
// notification pipe via poll()
// ---------------------------------------------------------------------------

fn wait_for_next_event(
    subs: &Subscriptions,
    tcp: &mut TcpState,
    http: &HttpState,
    fs: &FsState,
    roc_host: &RocHost,
) -> Option<*mut c_void> {
    let has_stdin = matches!(subs.stdin.tag, SubscriptionsStdinResultTag::Ok);
    let has_timer = matches!(subs.timer.tag, SubscriptionsTimerResultTag::Ok);

    let stdin = std::io::stdin();
    let stdin_fd = stdin.as_raw_fd();

    // Build the poll-fd array.
    let mut poll_fds: Vec<libc::pollfd> = Vec::new();
    if has_stdin {
        poll_fds.push(libc::pollfd {
            fd: stdin_fd,
            events: libc::POLLIN,
            revents: 0,
        });
    }
    // The TCP pipe is always polled: client connections may be pending even
    // without an active server.
    poll_fds.push(libc::pollfd {
        fd: tcp.notify_rx,
        events: libc::POLLIN,
        revents: 0,
    });
    // HTTP pipe is always polled so completed requests can be delivered even
    // when no other subscriptions are active.
    poll_fds.push(libc::pollfd {
        fd: http.notify_rx,
        events: libc::POLLIN,
        revents: 0,
    });

    // File system pipe is always polled so ReadFile/ListFiles results are
    // delivered even when no other subscriptions are active.
    poll_fds.push(libc::pollfd {
        fd: fs.notify_rx,
        events: libc::POLLIN,
        revents: 0,
    });

    let tcp_fd_idx = if has_stdin { 1 } else { 0 };
    let http_fd_idx = tcp_fd_idx + 1;
    let fs_fd_idx = http_fd_idx + 1;

    loop {
        // Check if timer has fired
        if has_timer {
            let timer_payload = unsafe { subs.timer.payload.ok };
            let fire_at = timer_payload.fire_at;
            let now = get_current_time_nanos();
            if now >= fire_at {
                return timer_fire_event(subs);
            }
        }

        // Calculate timeout for poll: if timer is active, poll with timeout
        let timeout_ms = if has_timer {
            let timer_payload = unsafe { subs.timer.payload.ok };
            let fire_at = timer_payload.fire_at;
            let now = get_current_time_nanos();
            if now >= fire_at {
                0 // Timer already fired
            } else {
                let delta_nanos = fire_at - now;
                let delta_ms = (delta_nanos / 1_000_000).min(i32::MAX as u64) as i32;
                delta_ms
            }
        } else {
            -1 // Infinite timeout
        };

        let ret = unsafe { libc::poll(poll_fds.as_mut_ptr(), poll_fds.len() as _, timeout_ms) };
        if ret < 0 {
            return None;
        }

        // --- Timer timeout ---
        if ret == 0 && has_timer {
            return timer_fire_event(subs);
        }

        // --- TCP notification pipe ---
        if poll_fds
            .get(tcp_fd_idx)
            .map_or(false, |f| f.revents & libc::POLLIN != 0)
        {
            // Drain exactly one notification byte.
            let mut byte = [0u8; 1];
            unsafe { libc::read(tcp.notify_rx, byte.as_mut_ptr() as _, 1) };

            if let Ok(ev) = tcp.event_rx.try_recv() {
                if let Some(event) = tcp.handle_event(ev, subs, roc_host) {
                    return Some(event);
                }
            }

            if let Some(f) = poll_fds.get_mut(tcp_fd_idx) {
                f.revents = 0;
            }
            continue;
        }

        // --- HTTP notification pipe ---
        if poll_fds
            .get(http_fd_idx)
            .map_or(false, |f| f.revents & libc::POLLIN != 0)
        {
            // Drain one notification byte.
            let mut byte = [0u8; 1];
            unsafe { libc::read(http.notify_rx, byte.as_mut_ptr() as _, 1) };

            if let Ok(pending) = http.response_rx.try_recv() {
                let roc_response = build_roc_http_response(pending.result, roc_host);
                // Transfer callback ownership to Roc — Roc will decref it after use.
                let event =
                    unsafe { make_event_from_http_response(pending.callback.0, roc_response) };
                return Some(event);
            }

            if let Some(f) = poll_fds.get_mut(http_fd_idx) {
                f.revents = 0;
            }
            continue;
        }

        // --- File system notification pipe ---
        if poll_fds
            .get(fs_fd_idx)
            .map_or(false, |f| f.revents & libc::POLLIN != 0)
        {
            // Drain one notification byte.
            let mut byte = [0u8; 1];
            unsafe { libc::read(fs.notify_rx, byte.as_mut_ptr() as _, 1) };

            if let Ok(pending) = fs.result_rx.try_recv() {
                return Some(fs_result_roc_event(pending, roc_host));
            }

            if let Some(f) = poll_fds.get_mut(fs_fd_idx) {
                f.revents = 0;
            }
            continue;
        }

        // --- Stdin ---
        if has_stdin && poll_fds[0].revents & libc::POLLIN != 0 {
            let closure = unsafe { core::mem::ManuallyDrop::into_inner(subs.stdin.payload.ok) };
            const BUF_SIZE: usize = 16_384;
            let mut buffer = [0u8; BUF_SIZE];
            match stdin.lock().read(&mut buffer) {
                Ok(n) if n > 0 => {
                    let data =
                        unsafe { RocListWith::<u8, false>::from_slice(&buffer[..n], roc_host) };
                    return Some(unsafe { make_event_from_list_u8(closure, data) });
                }
                _ => {}
            }
            poll_fds[0].revents = 0;
        }
    }
}

fn tcp_connected_roc_event(
    subs: &Subscriptions,
    origin: &TcpOrigin,
    id: u64,
) -> Option<*mut c_void> {
    match origin {
        TcpOrigin::Server => match subs.accept_tcp_connection.tag {
            SubscriptionsAcceptTcpConnectionResultTag::Ok => {
                let p = unsafe { subs.accept_tcp_connection.borrow_payload_ok_unchecked() };
                Some(unsafe { make_event_from_tcp_connected(p.on_connected, id) })
            }
            SubscriptionsAcceptTcpConnectionResultTag::Err => None,
        },
        TcpOrigin::Client(key) => {
            let p = find_tcp_connection(subs, key)?;
            Some(unsafe { make_event_from_tcp_connected(p.on_connected, id) })
        }
    }
}

fn tcp_disconnected_roc_event(
    subs: &Subscriptions,
    origin: &TcpOrigin,
    id: u64,
) -> Option<*mut c_void> {
    match origin {
        TcpOrigin::Server => match subs.accept_tcp_connection.tag {
            SubscriptionsAcceptTcpConnectionResultTag::Ok => {
                let p = unsafe { subs.accept_tcp_connection.borrow_payload_ok_unchecked() };
                Some(unsafe { make_event_from_tcp_disconnected(p.on_disconnected, id) })
            }
            SubscriptionsAcceptTcpConnectionResultTag::Err => None,
        },
        TcpOrigin::Client(key) => {
            let p = find_tcp_connection(subs, key)?;
            Some(unsafe { make_event_from_tcp_disconnected(p.on_disconnected, id) })
        }
    }
}

fn tcp_receive_roc_event(
    subs: &Subscriptions,
    id: u64,
    data: &[u8],
    roc_host: &RocHost,
) -> Option<*mut c_void> {
    match subs.tcp_receive.tag {
        SubscriptionsTcpReceiveResultTag::Ok => {
            let closure = unsafe { subs.tcp_receive.borrow_payload_ok_unchecked() };
            // Ownership of roc_data is transferred to Roc — no decref needed here.
            let roc_data = unsafe { RocListWith::<u8, false>::from_slice(data, roc_host) };
            Some(unsafe { make_event_from_tcp_receive(closure.clone(), id, roc_data) })
        }
        SubscriptionsTcpReceiveResultTag::Err => None,
    }
}

fn timer_fire_event(subs: &Subscriptions) -> Option<*mut c_void> {
    match subs.timer.tag {
        SubscriptionsTimerResultTag::Ok => {
            let timer_payload = unsafe { subs.timer.payload.ok };
            Some(timer_payload.on_fire)
        }
        SubscriptionsTimerResultTag::Err => None,
    }
}

// ---------------------------------------------------------------------------
// Effect handling
// ---------------------------------------------------------------------------

fn cleanup_terminal(stdout: &mut std::io::Stdout) {
    let _ = terminal::disable_raw_mode();
    let _ = stdout.execute(terminal::LeaveAlternateScreen);
}

/// Write `content` to `filename`, creating the file if needed.
fn write_to_file(filename: &str, content: &[u8], mode: AppendOrTruncate) -> std::io::Result<()> {
    let mut options = OpenOptions::new();
    options.create(true);
    match mode {
        AppendOrTruncate::Append => options.append(true),
        AppendOrTruncate::Truncate => options.write(true).truncate(true),
    };
    options.open(filename)?.write_all(content)
}

/// Process effects. Returns `Some(exit_code)` if an `Exit` effect was encountered.
fn handle_effects(
    effects: &[Effect],
    tcp: &mut TcpState,
    http: &HttpState,
    fs: &FsState,
    roc_host: &RocHost,
) -> Option<u16> {
    for effect in effects {
        match effect.tag {
            EffectTag::Exit => {
                return Some(unsafe { *effect.payload.exit });
            }
            EffectTag::Print => {
                let text = unsafe { *effect.payload.print };
                println!("Print: {}", text.as_str());
            }
            EffectTag::WriteToFile => {
                let p = unsafe { effect.borrow_payload_write_to_file_unchecked() };
                let filename = p.filename.as_str();
                if let Err(e) = write_to_file(filename, p.content.as_slice(), p.mode) {
                    eprintln!("WriteToFile: error writing {}: {}", filename, e);
                }
            }
            EffectTag::ReadFile => {
                let mut effect_copy = *effect;
                let payload = unsafe { effect_copy.take_payload_read_file_unchecked() };

                let filename = payload.filename.as_str().to_owned();
                // The callback is not released here; it travels with the
                // result and is handed to Roc when the event is built.
                unsafe { payload.filename.decref(roc_host) };
                let callback = SendableCallback(payload.on_result);

                let tx = fs.result_tx.clone();
                let notify_fd = fs.notify_tx;
                std::thread::spawn(move || {
                    let result = FsRawResult::Read(read_file(&filename));
                    let _ = tx.send(FsPending { callback, result });
                    pipe_notify(notify_fd);
                });
            }
            EffectTag::ListFiles => {
                let mut effect_copy = *effect;
                let payload = unsafe { effect_copy.take_payload_list_files_unchecked() };

                let path = payload.path.as_str().to_owned();
                let recursive = matches!(payload.mode, RecursiveOrShallow::Recursive);
                unsafe { payload.path.decref(roc_host) };
                let callback = SendableCallback(payload.on_result);

                let tx = fs.result_tx.clone();
                let notify_fd = fs.notify_tx;
                std::thread::spawn(move || {
                    let result = FsRawResult::List(list_files(&path, recursive));
                    let _ = tx.send(FsPending { callback, result });
                    pipe_notify(notify_fd);
                });
            }
            EffectTag::TcpSend => {
                let payload = unsafe { effect.borrow_payload_tcp_send_unchecked() };
                let stream_id = payload.stream.id;

                if let Some(writer) = tcp.writers.get_mut(&stream_id) {
                    if let Err(e) = writer.write_all(payload.data.as_slice()) {
                        eprintln!("TCP: send error (id={}): {}", stream_id, e);
                        // The reader thread will also send a Disconnected event,
                        // but remove here too to stop further failed writes.
                        tcp.writers.remove(&stream_id);
                    }
                }

                // payload_tcp_send() used ManuallyDrop::into_inner, so we own this
                // copy and must decrement both fields (stream.id is a no-op, data
                // is a heap-allocated Roc list).
                unsafe { payload.decref(roc_host) };
            }
            EffectTag::HttpSend => {
                // Copy the Effect (it is Copy) then take ownership of the payload
                // so we can split it: the callback stays alive until the response
                // arrives; the request is released immediately after extracting
                // Rust-owned copies of its fields.
                let mut effect_copy = *effect;
                let payload = unsafe { effect_copy.take_payload_http_send_unchecked() };

                // Extract all request fields as Rust-owned values before releasing
                // the Roc allocations.
                let url = payload.request.url.as_str().to_owned();
                let method = payload.request.method.as_str().to_owned();
                let headers: Vec<(String, String)> = payload
                    .request
                    .headers
                    .as_slice()
                    .iter()
                    .map(|h| (h.name.as_str().to_owned(), h.value.as_str().to_owned()))
                    .collect();
                let body = payload.request.body.as_slice().to_vec();

                // Release all Roc memory in the request (strings, lists).
                // The callback (`on_response`) is NOT released here — we transfer
                // it to the background thread and eventually to Roc when the
                // response arrives.
                unsafe { payload.request.decref(roc_host) };

                // Wrap the callback so it can be sent to a background thread.
                let callback = SendableCallback(payload.on_response);

                // Clone the channel sender for the background thread.
                let tx = http.response_tx.clone();
                let notify_fd = http.notify_tx;

                std::thread::spawn(move || {
                    let result = do_http_request(&url, &method, &headers, &body);
                    let _ = tx.send(HttpPendingResponse { callback, result });
                    pipe_notify(notify_fd);
                });
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    #[test]
    fn placeholder() {
        assert!(1 == 1);
    }
}
