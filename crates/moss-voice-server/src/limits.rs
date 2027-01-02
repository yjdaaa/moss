//! 语音服务的短连接名额。仅为正在使用的来源保留计数。
use axum::extract::{ConnectInfo, Request, State};
use axum::response::{IntoResponse, Response};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};

pub(crate) struct Limit {
    global: usize,
    per_ip: usize,
    active: Mutex<HashMap<IpAddr, usize>>,
}

pub(crate) struct Permit {
    limit: Arc<Limit>,
    ip: IpAddr,
}

impl Limit {
    pub(crate) fn new(global: usize, per_ip: usize) -> Arc<Self> {
        Arc::new(Self {
            global,
            per_ip,
            active: Mutex::default(),
        })
    }

    pub(crate) fn acquire(self: &Arc<Self>, ip: IpAddr) -> Option<Permit> {
        let ip = ip.to_canonical();
        let mut active = self.active.lock().unwrap_or_else(|e| e.into_inner());
        if active.get(&ip).copied().unwrap_or_default() >= self.per_ip
            || active.values().sum::<usize>() >= self.global
        {
            return None;
        }
        *active.entry(ip).or_default() += 1;
        Some(Permit {
            limit: self.clone(),
            ip,
        })
    }

    #[cfg(test)]
    pub(crate) fn in_use(&self) -> usize {
        self.active.lock().unwrap().values().sum()
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        let mut active = self.limit.active.lock().unwrap_or_else(|e| e.into_inner());
        let count = active.get_mut(&self.ip).expect("持有名额时来源必在表中");
        *count -= 1;
        if *count == 0 {
            active.remove(&self.ip);
        }
    }
}

pub(crate) async fn http(
    State(limit): State<Arc<Limit>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    request: Request,
    next: axum::middleware::Next,
) -> Response {
    let Some(_permit) = limit.acquire(peer.ip()) else {
        return (
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            "并发请求过多，请稍后重试",
        )
            .into_response();
    };
    next.run(request).await
}
