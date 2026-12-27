//! 仅用于进程内回环假源和解析器测试。
pub use crate::endpoint::{LocalLanSubnet, map_reqwest_error};
pub use crate::multipart::{
    MAX_JPEG_FRAME_BYTES, MAX_PART_HEADER_BYTES, MultipartParser, decode_verify_jpeg_with_quality,
    verify_jpeg_full_decode,
};
pub use crate::stream::StreamOwner;

use image::{Rgb, RgbImage};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub fn make_solid_jpeg(width: u32, height: u32, rgb: [u8; 3]) -> Vec<u8> {
    let img = RgbImage::from_pixel(width, height, Rgb(rgb));
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Jpeg).unwrap();
    out.into_inner()
}

/// 进程内伪造局域网 MJPEG 上游服务器：记录收到的请求头并持续推送合法 multipart JPEG 帧。
pub struct MockMjpegCamera {
    pub port: u16,
    stop: Arc<AtomicBool>,
    pub received_headers: Arc<Mutex<Vec<String>>>,
    pub connections: Arc<AtomicUsize>,
}

impl MockMjpegCamera {
    pub fn start(frame_a: Vec<u8>, frame_b: Vec<u8>, interval: Duration) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let received_headers = Arc::new(Mutex::new(Vec::new()));
        let connections = Arc::new(AtomicUsize::new(0));

        let stop_bg = Arc::clone(&stop);
        let headers_bg = Arc::clone(&received_headers);
        let conns_bg = Arc::clone(&connections);
        std::thread::spawn(move || {
            let _ = listener.set_nonblocking(true);
            while !stop_bg.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut sock, _)) => {
                        conns_bg.fetch_add(1, Ordering::AcqRel);
                        let stop_conn = Arc::clone(&stop_bg);
                        let headers_conn = Arc::clone(&headers_bg);
                        let f1 = frame_a.clone();
                        let f2 = frame_b.clone();
                        std::thread::spawn(move || {
                            let _ = sock.set_nonblocking(false);
                            let _ = sock.set_read_timeout(Some(Duration::from_secs(2)));
                            let _ = sock.set_write_timeout(Some(Duration::from_secs(2)));
                            let mut raw = Vec::new();
                            let mut buf = [0u8; 4096];
                            while raw.len() < 4096 {
                                match sock.read(&mut buf) {
                                    Ok(0) => break,
                                    Ok(n) => {
                                        raw.extend_from_slice(&buf[..n]);
                                        if raw.windows(4).any(|w| w == b"\r\n\r\n") {
                                            break;
                                        }
                                    }
                                    Err(_) => break,
                                }
                            }
                            if !raw.is_empty() {
                                headers_conn
                                    .lock()
                                    .unwrap()
                                    .push(String::from_utf8_lossy(&raw).to_string());
                            }
                            let head = "HTTP/1.1 200 OK\r\nContent-Type: multipart/x-mixed-replace; boundary=mossframe\r\nConnection: close\r\n\r\n";
                            if sock.write_all(head.as_bytes()).is_err() {
                                return;
                            }
                            let mut idx = 0usize;
                            while !stop_conn.load(Ordering::Acquire) {
                                let frame = if idx.is_multiple_of(2) { &f1 } else { &f2 };
                                idx += 1;
                                let part_head = format!(
                                    "--mossframe\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                                    frame.len()
                                );
                                if sock.write_all(part_head.as_bytes()).is_err()
                                    || sock.write_all(frame).is_err()
                                    || sock.write_all(b"\r\n").is_err()
                                    || sock.flush().is_err()
                                {
                                    break;
                                }
                                std::thread::sleep(interval);
                            }
                        });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            port,
            stop,
            received_headers,
            connections,
        }
    }
}

impl Drop for MockMjpegCamera {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}
