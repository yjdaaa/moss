//! Bounded, independent connection workers. No tool call is retried after reconnect.
use crate::*;
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot, watch};

/// Implemented only by trusted host code. Never built from a model-supplied approval flag.
pub trait DispatchGuard: Send + Sync {
    fn authorize(&self, intent: &CallIntent, permission: Permission) -> Result<(), ClientError>;
    /// A cheap live permission fence, checked immediately before tools/call.
    fn is_valid(&self) -> bool;
    /// Called even when a caller has stopped waiting. The host persists the final outcome.
    fn completed(
        &self,
        intent: &CallIntent,
        result: &Result<Value, ClientError>,
    ) -> Result<(), ClientError>;
}

#[derive(Clone, Serialize)]
pub struct ManagedTool {
    pub name: String,
    pub original: String,
    pub description: String,
    pub parameters: Value,
    pub permission: Permission,
    pub stats: CallStats,
    pub blocked_reason: Option<String>,
}
#[derive(Clone, Serialize)]
pub struct ConnectionView {
    pub name: String,
    pub state: String,
    pub last_error: Option<String>,
    pub connections: u64,
    pub retry_seconds: Option<u64>,
    pub tools: Vec<ManagedTool>,
}
#[derive(Clone)]
pub struct PreparedCall {
    pub intent: CallIntent,
    pub permission: Permission,
    generation: Arc<AtomicBool>,
}

enum Command {
    Prepare {
        alias: String,
        arguments: Value,
        reply: oneshot::Sender<Result<(CallIntent, Permission), ClientError>>,
    },
    Execute {
        prepared: PreparedCall,
        guard: Arc<dyn DispatchGuard>,
        reply: oneshot::Sender<Result<Value, ClientError>>,
    },
}
struct Entry {
    active: Arc<AtomicBool>,
    stop: watch::Sender<bool>,
    done: watch::Receiver<bool>,
    sender: mpsc::Sender<Command>,
    view: Arc<Mutex<ConnectionView>>,
}
impl Drop for Entry {
    fn drop(&mut self) {
        self.active.store(false, Ordering::Release);
        self.stop.send_replace(true);
    }
}

/// 外部工具的全局暴露规则：已禁用、服务未连接、名称与保留名或先前工具冲突、总数超过上限的都不暴露。
/// 必须按固定顺序对每个工具各调用一次；`snapshot` 与 `visit_exposed` 共用，保证列表与调用校验一致。
struct ExposureGate {
    names: HashSet<String>,
    count: usize,
}
impl ExposureGate {
    fn new(reserved: &HashSet<String>) -> Self {
        Self {
            names: reserved.clone(),
            count: 0,
        }
    }
    fn check(&mut self, name: &str, permission: Permission, connected: bool) -> Option<String> {
        if permission == Permission::Disabled {
            Some("工具已禁用".into())
        } else if !connected {
            Some("服务未连接".into())
        } else if !self.names.insert(name.to_owned()) {
            Some("工具名称冲突".into())
        } else if self.count >= MAX_TOOLS {
            Some("外部工具总数超过 64，请禁用不需要的工具".into())
        } else {
            self.count += 1;
            None
        }
    }
}

pub struct Manager {
    runtime: tokio::runtime::Handle,
    entries: Mutex<BTreeMap<String, Entry>>,
    reserved: HashSet<String>,
    heartbeat: Duration,
}
impl Manager {
    pub fn new(runtime: tokio::runtime::Handle, reserved: HashSet<String>) -> Self {
        Self {
            runtime,
            entries: Mutex::default(),
            reserved,
            heartbeat: HEARTBEAT_INTERVAL,
        }
    }
    /// Tests inject shorter clocks; production always uses HEARTBEAT_INTERVAL.
    pub fn with_heartbeat(mut self, duration: Duration) -> Self {
        self.heartbeat = duration.max(Duration::from_millis(10));
        self
    }

    /// Pause immediately without losing this run's counters. Configuration save calls this before persistence.
    pub fn suspend(&self, name: &str) {
        if let Ok(entries) = self.entries.lock()
            && let Some(entry) = entries.get(name)
        {
            entry.active.store(false, Ordering::Release);
            entry.stop.send_replace(true);
            if let Ok(mut view) = entry.view.lock() {
                view.state = "disabled".into();
            }
        }
    }
    pub fn remove(&self, name: &str) {
        if let Ok(mut entries) = self.entries.lock() {
            entries.remove(name);
        }
    }
    pub fn shutdown(&self) {
        if let Ok(mut entries) = self.entries.lock() {
            entries.clear();
        }
    }

    pub fn configure(
        &self,
        config: ServerConfig,
        secrets: BTreeMap<String, String>,
    ) -> Result<(), ClientError> {
        config.validate()?;
        let mut entries = self.entries.lock().map_err(|_| ClientError::Unavailable)?;
        if !entries.contains_key(&config.name) && entries.len() >= MAX_SERVERS {
            return Err(ClientError::InvalidConfig);
        }
        if entries
            .keys()
            .any(|name| name != &config.name && name.eq_ignore_ascii_case(&config.name))
        {
            return Err(ClientError::DuplicateName);
        }
        let (previous, previous_done) = match entries.remove(&config.name) {
            Some(entry) => {
                let view = entry.view.lock().ok().map(|v| v.clone());
                let done = entry.done.clone();
                drop(entry);
                (view, Some(done))
            }
            None => (None, None),
        };
        let mut view = previous.unwrap_or_else(|| ConnectionView {
            name: config.name.clone(),
            state: String::new(),
            last_error: None,
            connections: 0,
            retry_seconds: None,
            tools: vec![],
        });
        view.state = if config.enabled {
            "connecting"
        } else {
            "disabled"
        }
        .into();
        view.last_error = None;
        for tool in &mut view.tools {
            tool.permission = config.permission(&tool.original);
        }
        let view = Arc::new(Mutex::new(view));
        let active = Arc::new(AtomicBool::new(config.enabled));
        let (stop, rx_stop) = watch::channel(false);
        let (tx_done, rx_done) = watch::channel(!config.enabled);
        let (sender, receiver) = mpsc::channel(16);
        entries.insert(
            config.name.clone(),
            Entry {
                active: active.clone(),
                stop,
                done: rx_done,
                sender,
                view: view.clone(),
            },
        );
        if config.enabled {
            self.runtime.spawn(worker(
                config,
                secrets,
                active,
                rx_stop,
                tx_done,
                previous_done,
                receiver,
                view,
                self.heartbeat,
            ));
        }
        Ok(())
    }

    pub fn snapshot(&self) -> Vec<ConnectionView> {
        let Ok(entries) = self.entries.lock() else {
            return vec![];
        };
        let mut views: Vec<_> = entries
            .values()
            .filter_map(|entry| {
                entry.view.lock().ok().map(|v| {
                    let mut view = v.clone();
                    if !entry.active.load(Ordering::Acquire) {
                        view.state = "disabled".into();
                    }
                    view
                })
            })
            .collect();
        let mut gate = ExposureGate::new(&self.reserved);
        for view in &mut views {
            let connected = view.state == "connected";
            for tool in &mut view.tools {
                tool.blocked_reason = gate.check(&tool.name, tool.permission, connected);
            }
        }
        views
    }
    pub fn tools(&self) -> Vec<ToolDefinition> {
        let mut tools = Vec::new();
        self.visit_exposed(|tool| {
            tools.push(ToolDefinition {
                name: tool.name.clone(),
                description: tool.description.clone(),
                parameters: tool.parameters.clone(),
            });
            None::<()>
        });
        tools
    }
    /// 按 `snapshot` 同一套规则（`ExposureGate`）依次访问当前对模型暴露的工具，不克隆整份视图；
    /// 回调返回 `Some` 即提前结束。`tools()` 与调用时的暴露校验共用它，规则不会漂移。
    fn visit_exposed<R>(&self, mut visit: impl FnMut(&ManagedTool) -> Option<R>) -> Option<R> {
        let entries = self.entries.lock().ok()?;
        let mut gate = ExposureGate::new(&self.reserved);
        for entry in entries.values() {
            let Ok(view) = entry.view.lock() else {
                continue;
            };
            let connected = entry.active.load(Ordering::Acquire) && view.state == "connected";
            for tool in &view.tools {
                if gate.check(&tool.name, tool.permission, connected).is_none()
                    && let Some(found) = visit(tool)
                {
                    return Some(found);
                }
            }
        }
        None
    }
    /// 用户设为“允许”（免批准、确认过只读风险）且当前可用的工具别名（n101：语音慢的时候可转后台）。
    /// 只看用户的设置，不看服务端 annotations。
    pub fn trusted_read_only_tools(&self) -> Vec<String> {
        self.snapshot()
            .into_iter()
            .flat_map(|view| view.tools)
            .filter(|tool| tool.blocked_reason.is_none() && tool.permission == Permission::Allow)
            .map(|tool| tool.name)
            .collect()
    }

    fn sender(&self, alias: &str) -> Result<(mpsc::Sender<Command>, Arc<AtomicBool>), ClientError> {
        // Enforce the same global budget/collision rules at invocation, not only in the model list.
        if self
            .visit_exposed(|tool| (tool.name == alias).then_some(()))
            .is_none()
        {
            return Err(ClientError::Disabled);
        }
        let (name, _) = alias.split_once("__").ok_or(ClientError::InvalidName)?;
        let entries = self.entries.lock().map_err(|_| ClientError::Unavailable)?;
        let entry = entries.get(name).ok_or(ClientError::Unavailable)?;
        if !entry.active.load(Ordering::Acquire) {
            return Err(ClientError::Disabled);
        }
        Ok((entry.sender.clone(), entry.active.clone()))
    }
    pub async fn prepare(
        &self,
        alias: &str,
        arguments: Value,
    ) -> Result<PreparedCall, ClientError> {
        let (sender, generation) = self.sender(alias)?;
        let (reply, receiver) = oneshot::channel();
        let result = tokio::time::timeout(CALL_TIMEOUT, async {
            sender
                .send(Command::Prepare {
                    alias: alias.into(),
                    arguments,
                    reply,
                })
                .await
                .map_err(|_| ClientError::Unavailable)?;
            receiver.await.map_err(|_| ClientError::Unavailable)?
        })
        .await
        .map_err(|_| ClientError::Unavailable)??;
        if !generation.load(Ordering::Acquire) {
            return Err(ClientError::Disabled);
        }
        Ok(PreparedCall {
            intent: result.0,
            permission: result.1,
            generation,
        })
    }
    pub async fn execute(
        &self,
        prepared: PreparedCall,
        guard: Arc<dyn DispatchGuard>,
    ) -> Result<Value, ClientError> {
        let alias = tool_alias(&prepared.intent.server, &prepared.intent.tool)?;
        let (sender, generation) = self.sender(&alias)?;
        if !Arc::ptr_eq(&generation, &prepared.generation) || !generation.load(Ordering::Acquire) {
            return Err(ClientError::ApprovalFailed);
        }
        let (reply, receiver) = oneshot::channel();
        tokio::time::timeout(CALL_TIMEOUT + Duration::from_secs(5), async {
            sender
                .send(Command::Execute {
                    prepared,
                    guard,
                    reply,
                })
                .await
                .map_err(|_| ClientError::Unavailable)?;
            receiver.await.map_err(|_| ClientError::OutcomeUnknown)?
        })
        .await
        .map_err(|_| ClientError::OutcomeUnknown)?
    }
}

fn publish(
    view: &Mutex<ConnectionView>,
    state: &str,
    error: Option<ClientError>,
    retry: Option<Duration>,
    client: Option<&Client>,
) {
    if let Ok(mut view) = view.lock() {
        view.state = state.into();
        view.last_error = error.map(|e| e.to_string());
        view.retry_seconds = retry.map(|d| d.as_secs());
        if let Some(client) = client {
            view.tools = client
                .catalog()
                .into_iter()
                .map(|(original, tool, permission)| ManagedTool {
                    stats: client.stats().get(&tool.name).cloned().unwrap_or_default(),
                    original,
                    name: tool.name,
                    description: tool.description,
                    parameters: tool.parameters,
                    permission,
                    blocked_reason: None,
                })
                .collect();
        }
    }
}

struct WorkerDoneGuard(watch::Sender<bool>);
impl Drop for WorkerDoneGuard {
    fn drop(&mut self) {
        let _ = self.0.send_replace(true);
    }
}

#[allow(clippy::too_many_arguments)]
async fn worker(
    config: ServerConfig,
    secrets: BTreeMap<String, String>,
    active: Arc<AtomicBool>,
    mut stop: watch::Receiver<bool>,
    done: watch::Sender<bool>,
    previous_done: Option<watch::Receiver<bool>>,
    mut commands: mpsc::Receiver<Command>,
    view: Arc<Mutex<ConnectionView>>,
    heartbeat: Duration,
) {
    let _done_guard = WorkerDoneGuard(done);
    if let Some(mut prev) = previous_done
        && !*prev.borrow()
    {
        tokio::select! {
            biased;
            _ = stop.changed() => return,
            _ = tokio::time::timeout(Duration::from_secs(6), prev.wait_for(|finished| *finished)) => {}
        }
    }
    let mut backoff = ReconnectBackoff::default();
    let mut stats: BTreeMap<String, CallStats> = view
        .lock()
        .map(|v| {
            v.tools
                .iter()
                .map(|t| (t.name.clone(), t.stats.clone()))
                .collect()
        })
        .unwrap_or_default();
    while active.load(Ordering::Acquire) {
        let connected = tokio::select! {
            biased;
            _ = stop.changed() => break,
            result = Client::connect(config.clone(),&secrets,Arc::new(RequireApproval)) => result,
        };
        let mut client = match connected {
            Ok(mut client) => {
                client.restore_stats(std::mem::take(&mut stats));
                if let Ok(mut v) = view.lock() {
                    v.connections = v.connections.saturating_add(1);
                }
                publish(&view, "connected", None, None, Some(&client));
                client
            }
            Err(error) => {
                let delay = backoff.next_delay();
                publish(&view, "reconnecting", Some(error), Some(delay), None);
                tokio::select! { _=stop.changed()=>break, _=tokio::time::sleep(delay)=>{} }
                continue;
            }
        };
        let mut clock =
            tokio::time::interval_at(tokio::time::Instant::now() + heartbeat, heartbeat);
        clock.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        while active.load(Ordering::Acquire) && client.is_connected() {
            tokio::select! {
                biased;
                _=stop.changed()=>break,
                command=commands.recv()=>match command {
                    Some(Command::Prepare { alias,arguments,reply }) => { if !reply.is_closed() { let _=reply.send(client.prepare(&alias,arguments)); } }
                    Some(Command::Execute { prepared,guard,reply }) => {
                        if reply.is_closed() { continue; }
                        let alias=tool_alias(&prepared.intent.server,&prepared.intent.tool).unwrap_or_default();
                        let current=client.prepare(&alias,Value::Object(prepared.intent.arguments.clone()));
                        if !active.load(Ordering::Acquire) || !guard.is_valid() || !matches!(&current,Ok((intent,permission)) if intent.digest==prepared.intent.digest && *permission==prepared.permission) {
                            let _=reply.send(Err(ClientError::ApprovalFailed)); continue;
                        }
                        let auth_guard=guard.clone(); let intent=prepared.intent.clone(); let permission=prepared.permission;
                        let authorized=tokio::task::spawn_blocking(move||auth_guard.authorize(&intent,permission)).await.unwrap_or(Err(ClientError::ApprovalFailed));
                        if let Err(error)=authorized { let _=reply.send(Err(error)); continue; }
                        let result=if !active.load(Ordering::Acquire) || !guard.is_valid() || reply.is_closed() { Err(ClientError::Disabled) } else {
                            tokio::select! { biased; _=stop.changed()=>Err(ClientError::OutcomeUnknown), result=client.execute_prepared(&prepared.intent)=>result }
                        };
                        let done_result=result.clone(); let done_intent=prepared.intent; let done_guard=guard;
                        let recorded=tokio::task::spawn_blocking(move||done_guard.completed(&done_intent,&done_result)).await;
                        let result=if matches!(recorded,Ok(Ok(()))) {result} else {Err(ClientError::OutcomeNotRecorded)};
                        publish(&view,if client.is_connected(){"connected"}else{"reconnecting"},result.as_ref().err().copied(),None,Some(&client));
                        let _=reply.send(result);
                    }
                    None=>break,
                },
                _=clock.tick()=>{
                    let health=tokio::select!{_ =stop.changed()=>break,result=async {client.heartbeat().await?; client.refresh_tools().await}=>result};
                    if let Err(error)=health { publish(&view,"reconnecting",Some(error),None,Some(&client)); break; }
                    backoff.reset_after_healthy_connection(); publish(&view,"connected",None,None,Some(&client));
                }
            }
        }
        stats = client.stats().clone();
        client.disconnect().await;
        if !active.load(Ordering::Acquire) {
            break;
        }
        let delay = backoff.next_delay();
        publish(
            &view,
            "reconnecting",
            Some(ClientError::Unavailable),
            Some(delay),
            None,
        );
        tokio::select! {_=stop.changed()=>break,_=tokio::time::sleep(delay)=>{}}
    }
    publish(&view, "disabled", None, None, None);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(name: &str, permission: Permission) -> ManagedTool {
        ManagedTool {
            name: name.into(),
            original: name.into(),
            description: String::new(),
            parameters: serde_json::json!({"type": "object"}),
            permission,
            stats: CallStats::default(),
            blocked_reason: None,
        }
    }

    fn insert(manager: &Manager, name: &str, state: &str, tools: Vec<ManagedTool>) {
        let (stop, _) = watch::channel(false);
        let (_, done) = watch::channel(true);
        let (sender, _) = mpsc::channel(1);
        let view = ConnectionView {
            name: name.into(),
            state: state.into(),
            last_error: None,
            connections: 0,
            retry_seconds: None,
            tools,
        };
        manager.entries.lock().unwrap().insert(
            name.into(),
            Entry {
                active: Arc::new(AtomicBool::new(true)),
                stop,
                done,
                sender,
                view: Arc::new(Mutex::new(view)),
            },
        );
    }

    /// 调用时的暴露校验必须与模型可见列表 `tools()` 完全一致：冲突、超预算、禁用、未连接都拒绝。
    #[tokio::test]
    async fn exposure_check_agrees_with_tools_list() {
        let reserved: HashSet<String> = ["laser__home".to_owned()].into();
        let manager = Manager::new(tokio::runtime::Handle::current(), reserved);
        // a：连接中，含与保留名冲突的、被禁用的，以及 MAX_TOOLS + 1 个正常工具（最后一个超预算）。
        let mut a_tools = vec![
            tool("laser__home", Permission::Ask),
            tool("a__off", Permission::Disabled),
        ];
        a_tools.extend((0..=MAX_TOOLS).map(|i| tool(&format!("a__t{i}"), Permission::Ask)));
        insert(&manager, "a", "connected", a_tools);
        // b：未连接；c：连接中，与 a 的工具重名（BTreeMap 顺序 a 在前，c 的重名被拒）。
        insert(
            &manager,
            "b",
            "reconnecting",
            vec![tool("b__x", Permission::Ask)],
        );
        insert(
            &manager,
            "c",
            "connected",
            vec![tool("a__t0", Permission::Ask)],
        );

        let exposed: HashSet<String> = manager.tools().into_iter().map(|t| t.name).collect();
        assert_eq!(
            exposed.len(),
            MAX_TOOLS,
            "保留名冲突不占预算，其余受 64 上限"
        );
        assert!(!exposed.contains("laser__home"));
        assert!(!exposed.contains("a__off"));
        assert!(!exposed.contains("b__x"));
        assert!(exposed.contains("a__t0"));
        assert!(
            !exposed.contains(&format!("a__t{MAX_TOOLS}")),
            "超预算的被拒"
        );

        let all_names = ["laser__home", "a__off", "b__x", "a__t0", "missing__x"]
            .map(String::from)
            .into_iter()
            .chain((0..=MAX_TOOLS).map(|i| format!("a__t{i}")));
        for alias in all_names {
            let allowed = manager.visit_exposed(|t| (t.name == alias).then_some(()));
            assert_eq!(allowed.is_some(), exposed.contains(&alias), "{alias}");
            let sender = manager.sender(&alias);
            assert_eq!(
                matches!(sender, Err(ClientError::Disabled)),
                !exposed.contains(&alias),
                "{alias}"
            );
        }
    }
}
