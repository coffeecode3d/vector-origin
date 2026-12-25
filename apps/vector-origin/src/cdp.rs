//! A small blocking Chrome DevTools Protocol client over a loopback
//! WebSocket. Brave Origin speaks CDP to us; it draws the pages and keeps the
//! profile, while our window is the browser's whole interface.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::Value;

pub struct Cdp {
    writer: Arc<Mutex<TcpStream>>,
    incoming: Receiver<Value>,
    next_id: i64,
}

impl Cdp {
    /// Opens a WebSocket to `127.0.0.1:port` at `path` (the browser's
    /// `/devtools/browser/...` path from `DevToolsActivePort`).
    pub fn connect(port: u16, path: &str) -> io::Result<Self> {
        let stream = TcpStream::connect(("127.0.0.1", port))?;
        let _ = stream.set_nodelay(true);
        let mut reader = BufReader::new(stream.try_clone()?);
        let writer = Arc::new(Mutex::new(stream));

        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos() ^ (std::process::id() as u128) << 32;
        let key = STANDARD.encode(format!("{seed:032x}").as_bytes());
        {
            let mut stream = writer.lock().unwrap();
            write!(
                stream,
                "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
            )?;
            stream.flush()?;
        }

        let mut status = String::new();
        reader.read_line(&mut status)?;
        if !status.contains(" 101") {
            return Err(io::Error::other(format!(
                "DevTools refused the connection: {}",
                status.trim()
            )));
        }
        let mut line = String::new();
        loop {
            line.clear();
            if reader.read_line(&mut line)? == 0 || line == "\r\n" {
                break;
            }
        }

        let (tx, incoming) = mpsc::channel();
        let pong = Arc::clone(&writer);
        thread::Builder::new()
            .name("cdp-read".into())
            .spawn(move || {
                let _ = read_loop(reader, pong, tx);
            })?;
        Ok(Self {
            writer,
            incoming,
            next_id: 0,
        })
    }

    /// Sends a CDP command and returns its request id. The response comes back
    /// from `try_recv` with a matching `id`.
    pub fn send(&mut self, method: &str, params: Value, session: Option<&str>) -> io::Result<i64> {
        self.next_id += 1;
        let id = self.next_id;
        let mut message = serde_json::json!({
            "id": id,
            "method": method,
            "params": params,
        });
        if let Some(session) = session {
            message["sessionId"] = Value::String(session.to_owned());
        }
        self.send_raw(&message)?;
        Ok(id)
    }

    pub fn send_raw(&mut self, message: &Value) -> io::Result<()> {
        let payload = serde_json::to_vec(message)?;
        let mut stream = self.writer.lock().unwrap();
        write_frame(&mut stream, 0x1, &payload)
    }

    pub fn try_recv(&self, timeout: Duration) -> Option<Value> {
        self.incoming.recv_timeout(timeout).ok()
    }
}

fn read_exact<R: Read>(reader: &mut R, buf: &mut [u8]) -> io::Result<()> {
    reader.read_exact(buf)
}

fn read_frame(reader: &mut BufReader<TcpStream>) -> io::Result<(bool, u8, Vec<u8>)> {
    let mut head = [0u8; 2];
    read_exact(reader, &mut head)?;
    let fin = head[0] & 0x80 != 0;
    let opcode = head[0] & 0x0f;
    let masked = head[1] & 0x80 != 0;
    let mut len = (head[1] & 0x7f) as u64;
    if len == 126 {
        let mut ext = [0u8; 2];
        read_exact(reader, &mut ext)?;
        len = u16::from_be_bytes(ext) as u64;
    } else if len == 127 {
        let mut ext = [0u8; 8];
        read_exact(reader, &mut ext)?;
        len = u64::from_be_bytes(ext);
    }
    if len > 64 * 1024 * 1024 {
        return Err(io::Error::other("CDP message too large"));
    }
    let mask = if masked {
        let mut mask = [0u8; 4];
        read_exact(reader, &mut mask)?;
        Some(mask)
    } else {
        None
    };
    let mut payload = vec![0u8; len as usize];
    read_exact(reader, &mut payload)?;
    if let Some(mask) = mask {
        for (index, byte) in payload.iter_mut().enumerate() {
            *byte ^= mask[index % 4];
        }
    }
    Ok((fin, opcode, payload))
}

fn read_loop(
    mut reader: BufReader<TcpStream>,
    writer: Arc<Mutex<TcpStream>>,
    tx: Sender<Value>,
) -> io::Result<()> {
    let mut fragments = Vec::new();
    loop {
        let (fin, opcode, payload) = read_frame(&mut reader)?;
        match opcode {
            // Continuation or text.
            0x0 | 0x1 => {
                if opcode == 0x1 {
                    fragments.clear();
                }
                fragments.extend_from_slice(&payload);
                if fin {
                    if let Ok(value) = serde_json::from_slice::<Value>(&fragments) {
                        if tx.send(value).is_err() {
                            return Ok(());
                        }
                    }
                    fragments.clear();
                }
            }
            // Close.
            0x8 => return Ok(()),
            // Ping: answer with a pong.
            0x9 => {
                if let Ok(mut stream) = writer.lock() {
                    let _ = write_frame(&mut stream, 0xa, &payload);
                }
            }
            // Pong.
            0xa => {}
            _ => {}
        }
    }
}

fn write_frame(stream: &mut TcpStream, opcode: u8, payload: &[u8]) -> io::Result<()> {
    let mut header = Vec::with_capacity(14);
    header.push(0x80 | opcode);
    let len = payload.len();
    if len < 126 {
        header.push(0x80 | len as u8);
    } else if len <= u16::MAX as usize {
        header.push(0x80 | 126);
        header.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        header.push(0x80 | 127);
        header.extend_from_slice(&(len as u64).to_be_bytes());
    }
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u64;
    let mut mask = [0u8; 4];
    mask.copy_from_slice(&(now ^ n).to_le_bytes()[..4]);
    header.extend_from_slice(&mask);
    stream.write_all(&header)?;
    let mut masked = Vec::with_capacity(len);
    masked.extend(
        payload
            .iter()
            .enumerate()
            .map(|(index, byte)| byte ^ mask[index % 4]),
    );
    stream.write_all(&masked)?;
    stream.flush()
}
