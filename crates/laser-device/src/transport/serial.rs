use super::*;

// 字段按声明顺序析构。裸急停回调可能比 SerialGrbl 活得久，必须连同串口一起持有标记。
struct SerialAbort {
    port: Option<Mutex<Box<dyn serialport::SerialPort>>>,
    lifetime: Arc<()>,
}

/// 串口 GRBL 传输：与 `TcpGrbl` 对等，顺序 G-code 写入与实时单字节写入使用独立的串口句柄克隆，
/// 保证背压时 `!` / `0x18` 不会被顺序写锁排挤。
pub struct SerialGrbl {
    reader: Mutex<LineReader<Box<dyn serialport::SerialPort>>>,
    writer: Mutex<Box<dyn serialport::SerialPort>>,
    realtime_writer: Mutex<Box<dyn serialport::SerialPort>>,
    // 放在所有读写句柄之后，确保它们先关闭。
    raw_abort: Arc<SerialAbort>,
    estop_latch: Arc<SequentialEstopLatch>,
}

impl SerialGrbl {
    pub fn open(port_name: &str, baud_rate: u32) -> Result<Self, String> {
        if port_name.trim().is_empty() {
            return Err("串口名称不能为空".into());
        }
        let port = serialport::new(port_name, baud_rate)
            .dtr_on_open(false)
            .timeout(Duration::from_millis(500))
            .open()
            .map_err(|e| format!("打开串口 {port_name} 失败: {e}"))?;
        let reader = port.try_clone().map_err(|e| e.to_string())?;
        let realtime = port.try_clone().map_err(|e| e.to_string())?;
        let raw_abort = port.try_clone().ok().map(Mutex::new);
        // GRBL 上电/打开串口后会输出欢迎行，短暂等待后清空输入缓冲
        std::thread::sleep(Duration::from_millis(150));
        let _ = port.clear(serialport::ClearBuffer::Input);
        Ok(Self {
            reader: Mutex::new(LineReader::new(reader)),
            writer: Mutex::new(port),
            realtime_writer: Mutex::new(realtime),
            raw_abort: Arc::new(SerialAbort {
                port: raw_abort,
                lifetime: Arc::new(()),
            }),
            estop_latch: Arc::new(SequentialEstopLatch::default()),
        })
    }

    fn write_estop_now(&self) -> Result<(), String> {
        if let Some(raw) = self.raw_abort.port.as_ref() {
            let try_guard = match raw.try_lock() {
                Ok(guard) => Some(guard),
                Err(std::sync::TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
                Err(std::sync::TryLockError::WouldBlock) => None,
            };
            if let Some(mut guard) = try_guard
                && guard.write_all(&[0x18]).is_ok()
                && guard.flush().is_ok()
            {
                return Ok(());
            }
        }
        let mut writer = self
            .realtime_writer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        writer.write_all(&[0x18]).map_err(|e| e.to_string())?;
        writer.flush().map_err(|e| e.to_string())
    }
}

impl DeviceTransport for SerialGrbl {
    fn serial_lifetime(&self) -> std::sync::Weak<()> {
        Arc::downgrade(&self.raw_abort.lifetime)
    }

    fn write_line(&self, line: &str) -> Result<(), String> {
        if contains_realtime_byte(line) {
            return Err("实时单字节禁止混入顺序 G-code 信道".into());
        }
        let mut writer = self
            .writer
            .lock()
            .map_err(|_| "串口 writer lock poisoned".to_string())?;
        self.estop_latch.check_before_write()?;
        let res = (|| {
            writer
                .write_all(line.as_bytes())
                .map_err(|e| e.to_string())?;
            writer.write_all(b"\n").map_err(|e| e.to_string())?;
            writer.flush().map_err(|e| e.to_string())
        })();
        self.estop_latch.after_write_under_lock(|| {
            let _ = writer.write_all(&[0x18]);
            let _ = writer.flush();
        });
        res
    }

    fn write_realtime(&self, command: RealtimeCommand) -> Result<(), String> {
        if command == RealtimeCommand::EmergencyStop {
            return self.write_estop_now();
        }
        let mut writer = self
            .realtime_writer
            .lock()
            .map_err(|_| "串口 realtime writer lock poisoned".to_string())?;
        writer
            .write_all(&[command.byte()])
            .map_err(|e| e.to_string())?;
        writer.flush().map_err(|e| e.to_string())
    }

    fn send_latched_emergency_stop(&self) -> Result<(), String> {
        self.estop_latch.execute_estop(
            &self.writer,
            || self.write_estop_now(),
            write_estop_bytes_and_flush,
        )
    }

    fn read_line(&self) -> Result<Option<String>, String> {
        self.reader
            .lock()
            .map_err(|_| "串口 reader lock poisoned".to_string())?
            .read_line()
    }

    fn read_line_timeout(&self, timeout: Duration) -> Result<Option<String>, String> {
        let mut guard = self
            .reader
            .lock()
            .map_err(|_| "串口 reader lock poisoned".to_string())?;
        let effective = timeout.max(Duration::from_millis(1)).min(LINE_READ_BUDGET);
        // Windows 串口 `set_timeout` 会调用 `SetCommTimeouts` 同时改写整端口读写超时（含克隆出的实时急停写句柄），
        // 把超时缩到几毫秒可能导致横幅等待期间并发写出的第二个 `0x18` 写超时失败；因此仅在非 Windows 平台收紧底层串口读超时。
        #[cfg(not(windows))]
        let _ = guard.inner_mut().set_timeout(effective);
        let res = guard.read_line_with_budget(effective);
        #[cfg(not(windows))]
        let _ = guard.inner_mut().set_timeout(LINE_READ_BUDGET);
        res
    }

    fn raw_abort_handle(&self) -> Option<Box<dyn Fn() -> Result<(), String> + Send + Sync>> {
        self.raw_abort.port.as_ref()?;
        let raw = self.raw_abort.clone();
        let latch = self.estop_latch.clone();
        Some(Box::new(move || {
            latch
                .latched
                .store(true, std::sync::atomic::Ordering::Release);
            let mut guard = match raw
                .port
                .as_ref()
                .expect("checked before cloning")
                .try_lock()
            {
                Ok(guard) => guard,
                Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
                Err(std::sync::TryLockError::WouldBlock) => {
                    return Err("串口急停句柄忙".to_string());
                }
            };
            guard.write_all(&[0x18]).map_err(|e| e.to_string())?;
            guard.flush().map_err(|e| e.to_string())
        }))
    }

    fn default_rx_buffer_size(&self) -> usize {
        GRBL_CLASSIC_RX_WINDOW
    }

    fn is_estop_latched(&self) -> bool {
        self.estop_latch.is_latched()
    }
}
