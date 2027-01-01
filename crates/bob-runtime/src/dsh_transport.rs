//! Authenticated native DSH protocol; never forwards arbitrary methods.
use serde_json::{json, Value};
use std::{io::{Read, Write}, time::{Duration, Instant}, net::{TcpStream, ToSocketAddrs}};
use tungstenite::{client::IntoClientRequest, Message, stream::MaybeTlsStream};
use crate::dsh_session::{History, SessionAddress, project_history};
pub fn normalize_dsh_permission_mode(raw: &str) -> Option<(&'static str, &'static str)> {
 match raw.trim() {
  "read_only" | "read-only" => Some(("read_only", "read-only")),
  "workspace_auto" | "interactive" | "workspace-write" | "auto" | "custom" => {
   Some(("workspace_auto", "workspace-write"))
  }
  "full_auto" | "danger-full-access" => Some(("full_auto", "danger-full-access")),
  _ => None,
 }
}
fn synced_dsh_permissions() -> &'static std::sync::Mutex<std::collections::HashMap<(String, String), String>> {
 static CACHE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<(String, String), String>>> =
  std::sync::OnceLock::new();
 CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}
fn remember_synced_dsh_permission(scope: &str, session: &str, bob_mode: &str) {
 if let Ok(mut guard) = synced_dsh_permissions().lock() {
  if guard.len() >= 256 && !guard.contains_key(&(scope.to_owned(), session.to_owned())) {
   if let Some(first_key) = guard.keys().next().cloned() {
    guard.remove(&first_key);
   }
  }
  guard.insert((scope.to_owned(), session.to_owned()), bob_mode.to_owned());
 }
}
fn is_synced_dsh_permission(scope: &str, session: &str, bob_mode: &str) -> bool {
 synced_dsh_permissions()
  .lock()
  .ok()
  .and_then(|guard| guard.get(&(scope.to_owned(), session.to_owned())).cloned())
  .is_some_and(|cur| cur == bob_mode)
}
const LIMIT: u64 = 4 * 1024 * 1024;
// History snapshots include tool records as well as visible messages. Keep a separate,
// bounded budget; a size rejection must not masquerade as an offline node.
const HISTORY_LIMIT: usize = 16 * 1024 * 1024;
fn rpc_transport_error(method:&str, timeout:bool)-> &'static str {
 if method=="session/prompt" {"DSH_RECEIPT_UNKNOWN"}
 else if method=="session/cancel" {"DSH_CANCEL_UNCONFIRMED"}
 else if matches!(method,"session/create" | "session/rename") {"DSH_CREATE_UNCONFIRMED"}
 else if method.starts_with("workspaceFiles/") {if timeout {"DSH_FILE_TIMEOUT"}else{"DSH_FILE_UNAVAILABLE"}}
 else {if timeout {"DSH_HISTORY_TIMEOUT"}else{"DSH_HISTORY_UNAVAILABLE"}}
}
fn history_read_error(error: tungstenite::Error) -> &'static str {
 match error {
  tungstenite::Error::Capacity(_) => "DSH_HISTORY_TOO_LARGE",
  tungstenite::Error::Io(e) if matches!(e.kind(),std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock) => "DSH_HISTORY_TIMEOUT",
  _ => "DSH_HISTORY_UNAVAILABLE",
 }
}
// Only server-read history can authorize a preview. Scope includes credential identity;
// pages are bounded and volatile, never client-supplied grants or persistent history copies.
struct PreviewReference { scope: String, session: String, root: String, text: String, contexts: Vec<(String, String, i64)>, at: Instant }
#[derive(Default)]
struct PreviewReferences { entries: std::collections::VecDeque<PreviewReference>, bytes: usize }
impl PreviewReferences {
 fn remember(&mut self, scope: &str, h: &History) {
  let Some(root)=h.workspace.as_ref() else {return};
  let text=h.messages.iter().filter(|m|m.role=="assistant").map(|m|m.text.as_str()).collect::<Vec<_>>().join("\n");
  if text.is_empty() || text.len()>1024*1024 {return;}
  self.entries.retain(|e|e.at.elapsed()<Duration::from_secs(600) && !(e.scope==scope && e.session==h.address.session_id && (e.root!=*root || e.text==text)));
  self.bytes=self.entries.iter().map(|e|e.text.len()).sum();
  while self.entries.len()>=64 || self.bytes+text.len()>8*1024*1024 {if let Some(e)=self.entries.pop_front(){self.bytes-=e.text.len()}else{break}}
  self.bytes+=text.len();
  self.entries.push_back(PreviewReference{scope:scope.into(),session:h.address.session_id.clone(),root:root.clone(),text,contexts:Vec::new(),at:Instant::now()});
 }
 fn remember_snapshot(&mut self, scope:&str, h:&History, snapshot:&Value) {
  self.remember(scope,h);
  let Some(entry)=self.entries.back_mut().filter(|e|e.scope==scope && e.session==h.address.session_id) else{return};
  entry.contexts=crate::dsh_file_context::message_contexts(h,snapshot);
 }
 #[cfg(test)]
 fn resolved_path(&self,scope:&str,session:&str,path:&str)->Result<String,&'static str>{self.resolved_message_path(scope,session,path,None)}
 #[cfg(test)]
 fn resolved_message_path(&self,scope:&str,session:&str,path:&str,sequence:Option<i64>)->Result<String,&'static str>{
  let paths=self.message_paths(scope,session,path,sequence)?;
  if paths.len()!=1{return Err("DSH_FILE_CONTEXT_AMBIGUOUS");} Ok(paths[0].clone())
 }
 fn message_paths(&self,scope:&str,session:&str,path:&str,sequence:Option<i64>)->Result<Vec<String>,&'static str>{
  let entries:Vec<_>=self.entries.iter().filter(|e|e.scope==scope && e.session==session && e.at.elapsed()<Duration::from_secs(600) && e.text.contains(path)).collect();
  // An actual Markdown target is stronger evidence than a later prose mention
  // of the same filename. Multiple real targets still fail closed.
  let target=format!("]({path})");
  let has_link=entries.iter().any(|e|e.contexts.iter().any(|(text,_,seq)|sequence.is_none_or(|s|s==*seq) && text.contains(&target)));
  let mut candidates=std::collections::BTreeSet::new();
  for e in entries {
   for (text,base,seq) in &e.contexts {
    if sequence.is_some_and(|s|s!=*seq){continue;}
    if !text.contains(path) || (has_link && !text.contains(&target)){continue;}
    if base=="!ambiguous" {return Err("DSH_FILE_CONTEXT_AMBIGUOUS");}
    candidates.insert(if base.is_empty() || path.starts_with(&format!("{base}/")) {path.to_owned()} else {format!("{base}/{path}")});
   }
  }
  if sequence.is_some() && candidates.is_empty(){return Err("DSH_FILE_NOT_REFERENCED");}
  if candidates.len()>8 {return Err("DSH_FILE_CONTEXT_AMBIGUOUS");}
  if candidates.is_empty(){candidates.insert(path.to_owned());}
  Ok(candidates.into_iter().collect())
 }
 fn session_root(&self,scope:&str,session:&str)->Option<String>{self.entries.iter().rev().find(|e|e.scope==scope && e.session==session).map(|e|e.root.clone())}
 fn root(&self,scope:&str,session:&str,path:&str)->Option<String>{
  self.entries.iter().rev().find(|e|e.scope==scope && e.session==session && e.at.elapsed()<Duration::from_secs(600) && e.text.contains(path)).map(|e|e.root.clone())
 }
}
fn preview_references()-> &'static std::sync::Mutex<PreviewReferences>{
 static CACHE:std::sync::OnceLock<std::sync::Mutex<PreviewReferences>>=std::sync::OnceLock::new();
 CACHE.get_or_init(||std::sync::Mutex::new(PreviewReferences::default()))
}
fn shared_http_client() -> Result<reqwest::blocking::Client, &'static str> {
 static HTTP: std::sync::OnceLock<reqwest::blocking::Client> = std::sync::OnceLock::new();
 if let Some(c) = HTTP.get() {
  return Ok(c.clone());
 }
 let built = reqwest::blocking::Client::builder()
  .user_agent("Bob/1.0.1")
  .redirect(reqwest::redirect::Policy::none())
  .local_address(std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED))
  .connect_timeout(Duration::from_secs(10))
  .timeout(Duration::from_secs(20))
  .build()
  .map_err(|_| "DSH_UNAVAILABLE")?;
 let _ = HTTP.set(built.clone());
 Ok(built)
}
// Plain HTTP is permitted only for a literal loopback service on this host.
// Remote devices must use TLS; DNS names cannot opt into this exception.
fn trusted_endpoint(base: &reqwest::Url) -> bool {
 let loopback = base.host_str().and_then(|h|h.trim_matches(['[',']']).parse::<std::net::IpAddr>().ok()).is_some_and(|ip|ip.is_loopback());
 (base.scheme()=="https" || (base.scheme()=="http" && loopback)) && base.username().is_empty() && base.password().is_none() && base.query().is_none() && base.fragment().is_none() && base.path()=="/"
}
#[derive(Clone)]
pub struct DshClient { base: reqwest::Url, cookie: String, http: reqwest::blocking::Client, scope: String }
impl DshClient {
 pub fn connect(endpoint: &str, token: &str) -> Result<Self, &'static str> {
  let mut base=reqwest::Url::parse(endpoint).map_err(|_|"DSH_ADDRESS_INVALID")?;
  if !trusted_endpoint(&base) { return Err("DSH_HTTPS_REQUIRED"); }
  let http=shared_http_client()?;
  base.query_pairs_mut().append_pair("token",token);
  let response=http.get(base.clone()).send().map_err(|_|"DSH_UNAVAILABLE")?;
  base.set_query(None);
  if response.status().as_u16()!=303 {return Err("DSH_AUTH_REJECTED");}
  let location=response.headers().get("location").and_then(|v|v.to_str().ok()).ok_or("DSH_PROTOCOL")?;
  if base.join(location).map_err(|_|"DSH_PROTOCOL")?!=base{return Err("DSH_PROTOCOL");}
  let cookies:Vec<_>=response.headers().get_all("set-cookie").iter().filter_map(|v|v.to_str().ok()).filter_map(|s|s.split(';').next()).filter(|s|s.starts_with("dsh-auth-")).collect();
  if cookies.len()!=1 || cookies[0].len()>8192{return Err("DSH_PROTOCOL");}
  use sha2::{Digest,Sha256};
  let cookie: String = cookies[0].into();
  let scope=format!("{:x}",Sha256::digest(format!("{}\0{}",base,cookie).as_bytes()));
  Ok(Self{base,cookie,http,scope})
 }
 pub fn from_cookie(endpoint: &str, cookie: &str) -> Result<Self, &'static str> {
  let base=reqwest::Url::parse(endpoint).map_err(|_|"DSH_ADDRESS_INVALID")?;
  if !trusted_endpoint(&base) { return Err("DSH_HTTPS_REQUIRED"); }
  if !cookie.starts_with("dsh-auth-") || cookie.len()>8192 || cookie.contains(';') || cookie.chars().any(char::is_control) { return Err("DSH_PROTOCOL"); }
  let http=shared_http_client()?;
  use sha2::{Digest,Sha256};
  let scope=format!("{:x}",Sha256::digest(format!("{}\0{}",base,cookie).as_bytes()));
  Ok(Self{base,cookie:cookie.into(),http,scope})
 }
 pub fn cookie(&self) -> &str { &self.cookie }
 pub fn check_auth(&self) -> Result<(), &'static str> {
  let _ = self.rpc("session/list", json!({"_request":{}}))?;
  Ok(())
 }
 pub fn connect_or_recover(
  endpoint: &str,
  configured_token: Option<&str>,
  cache_dir: &std::path::Path,
  log_source: Option<&std::path::Path>,
 ) -> Result<Self, &'static str> {
  if let Some(saved_cookie) = load_cached_cookie(cache_dir, endpoint) {
   if let Ok(client) = Self::from_cookie(endpoint, &saved_cookie) {
    if cached_cookie_recently_verified(cache_dir, endpoint, 300_000) {
     return Ok(client);
    }
    match client.check_auth() {
     Ok(()) => {
      let _ = save_cached_cookie_atomic(cache_dir, endpoint, &saved_cookie);
      return Ok(client);
     }
     Err(e @ ("DSH_HISTORY_TIMEOUT" | "DSH_HISTORY_UNAVAILABLE" | "DSH_UNAVAILABLE")) => {
      // Network unreachable: keep cached session credential untouched and do not re-exchange token.
      return Err(e);
     }
     Err(_) => {}
    }
   }
  }
  let mut last_err = "DSH_AUTH_REJECTED";
  if let Some(tok) = configured_token.map(str::trim).filter(|s| !s.is_empty()) {
   match Self::connect(endpoint, tok) {
    Ok(client) => {
     let _ = save_cached_cookie_atomic(cache_dir, endpoint, &client.cookie);
     return Ok(client);
    }
    Err(e @ ("DSH_UNAVAILABLE" | "DSH_HISTORY_TIMEOUT" | "DSH_HISTORY_UNAVAILABLE")) => return Err(e),
    Err(e) => last_err = e,
   }
  }
  if let Some(log_path) = log_source {
   let fresh_token = extract_startup_token_from_log_tail(log_path, 64 * 1024)?;
   let client = Self::connect(endpoint, &fresh_token)?;
   let _ = save_cached_cookie_atomic(cache_dir, endpoint, &client.cookie);
   return Ok(client);
  }
  Err(last_err)
 }
 fn rpc(&self, method:&str,args:Value)->Result<Value,&'static str>{
  self.rpc_with_code(method, args).map_err(|(err, _)| err)
 }
 fn rpc_with_code(&self, method:&str,args:Value)->Result<Value,(&'static str, Option<String>)>{
  let id=format!("bob-{}-{}",std::process::id(),crate::now_millis());
  let url=self.base.join(&format!("api/{method}")).map_err(|_|("DSH_PROTOCOL",None))?;
  let response=self.http.post(url).header("Cookie",&self.cookie).header("Origin",self.base.origin().ascii_serialization()).json(&json!({"type":"client-request","rpcId":id,"method":method,"payload":{"args":args}})).send().map_err(|e|(rpc_transport_error(method,e.is_timeout()),None))?;
  if !response.status().is_success(){return Err(("DSH_REJECTED",None));}
  let limit=if method=="session/page" {HISTORY_LIMIT as u64}else{LIMIT};
  let mut bytes=Vec::new();response.take(limit+1).read_to_end(&mut bytes).map_err(|e|(rpc_transport_error(method,matches!(e.kind(),std::io::ErrorKind::TimedOut|std::io::ErrorKind::WouldBlock)),None))?;
  if bytes.len() as u64>limit{return Err(("DSH_PROTOCOL",None));}
  let value:Value=serde_json::from_slice(&bytes).map_err(|_|("DSH_PROTOCOL",None))?;
  if value["type"]!="server-response" || value["rpcId"]!=id {return Err(("DSH_PROTOCOL",None));}
  if value["result"]["ok"]!=true {
   let raw_code=value["result"]["error"]["code"].as_str().map(str::to_owned);
   let err_msg=value["result"]["error"]["message"].as_str().unwrap_or("");
   let norm_code=match raw_code.as_deref() {
    Some("gateway/internal") if err_msg.contains("already queued for this question") => Some("REPLY_QUEUED".to_owned()),
    Some("gateway/internal") if err_msg.contains("must name each of its") => Some("BAD_ANSWER".to_owned()),
    Some("gateway/input-invalid" | "gateway/arguments-invalid") => Some("BAD_ANSWER".to_owned()),
    _ => raw_code,
   };
   if method.starts_with("workspaceFiles/") {
    return Err((match norm_code.as_deref().unwrap_or("") {
     "workspace-file/not-found"=>"DSH_FILE_NOT_FOUND",
     _=>"DSH_FILE_UNAVAILABLE",
    }, norm_code));
   }
   return Err(("DSH_REJECTED", norm_code));
  }
  Ok(value["result"]["value"].clone())
 }
 pub fn list(&self)->Result<Value,&'static str>{
  let value=self.rpc("session/list",json!({"_request":{}}))?;
  let items=value["items"].as_array().ok_or("DSH_PROTOCOL")?;
  if items.len()>5000{return Err("DSH_PROTOCOL");}
  let archived = if items.is_empty() { None } else { self.archived_session_ids() };
  let mut output=Vec::new();
  for s in items.iter().filter(|s|s["origin"]!="subagent") {
   let id=s["sessionId"].as_str().ok_or("DSH_PROTOCOL")?;
   if archived.as_ref().is_some_and(|ids| ids.contains(id)) { continue; }
   let running=s["running"].as_bool().ok_or("DSH_PROTOCOL")?;
   let workspace=s["projections"]["values"].get("workingDirectory").filter(|v|!v.is_null()).or_else(||s.get("cwd").filter(|v|!v.is_null())).cloned().unwrap_or(Value::Null);
   output.push(json!({"id":id,"title":s["projections"]["values"]["title"].as_str().unwrap_or(id),"updated_at":s["updatedAt"],"running":running,"workspace":workspace,"source_kind":"dsh_native"}));
  }
  output.sort_by_key(|s|std::cmp::Reverse(s["updated_at"].as_i64().unwrap_or(0)));
  Ok(json!(output))
 }
 pub fn history(&self,address:SessionAddress)->Result<History,&'static str>{
  let snapshot=self.snapshot(&address,200)?;
  let h=project_history(address.clone(),&snapshot)?;
  preview_references().lock().map_err(|_|"DSH_UNAVAILABLE")?.remember_snapshot(&self.scope,&h,&snapshot);
  Ok(h)
 }
 pub fn live(&self,address:SessionAddress)->Result<Value,&'static str>{
  crate::dsh_live::view(self.clone(),self.scope.clone(),address)
 }
 pub(crate) fn question_source(&self) -> Option<&str> {
  // Only browser-reachable, credential-free HTTPS origins are linkable.
  (self.base.scheme() == "https" && !self.base.host_str().is_some_and(|host|
   host.eq_ignore_ascii_case("localhost") || host.trim_matches(['[', ']']).parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
  )).then_some(self.base.as_str())
 }
 pub(crate) fn follow_socket(&self,session:&str)->Result<(tungstenite::WebSocket<MaybeTlsStream<TcpStream>>,String),&'static str>{
  let args=json!({"request":{"address":{"kind":"session","sessionId":session},"maxMessages":1,"assistantStream":true}});
  self.open_stream("session/follow", args, Duration::from_secs(10))
 }
 fn open_stream(&self,endpoint:&str,args:Value,timeout:Duration)->Result<(tungstenite::WebSocket<MaybeTlsStream<TcpStream>>,String),&'static str>{
  let mut url=self.base.join("api/remote.mux").map_err(|_|"DSH_PROTOCOL")?;url.set_scheme(if self.base.scheme()=="http" {"ws"} else {"wss"}).map_err(|_|"DSH_PROTOCOL")?;
  let mut req=url.as_str().into_client_request().map_err(|_|"DSH_PROTOCOL")?;
  req.headers_mut().insert("Cookie",self.cookie.parse().map_err(|_|"DSH_PROTOCOL")?);
  req.headers_mut().insert("Origin",self.base.origin().ascii_serialization().parse().map_err(|_|"DSH_PROTOCOL")?);
  req.headers_mut().insert("User-Agent","Bob/1.0.1".parse().unwrap());
  let host=self.base.host_str().ok_or("DSH_ADDRESS_INVALID")?;
  let addresses=(host,self.base.port_or_known_default().ok_or("DSH_ADDRESS_INVALID")?).to_socket_addrs().map_err(|_|"DSH_UNAVAILABLE")?;
  let mut socket=None;
  for address in addresses.take(4) { if let Ok(s)=TcpStream::connect_timeout(&address,timeout.min(Duration::from_secs(3))){socket=Some(s);break;} }
  let socket=socket.ok_or("DSH_UNAVAILABLE")?;
  socket.set_read_timeout(Some(timeout)).map_err(|_|"DSH_UNAVAILABLE")?;
  socket.set_write_timeout(Some(timeout)).map_err(|_|"DSH_UNAVAILABLE")?;
  let config=tungstenite::protocol::WebSocketConfig::default().max_message_size(Some(HISTORY_LIMIT)).max_frame_size(Some(HISTORY_LIMIT));
  let (mut ws,_)=tungstenite::client_tls_with_config(req,socket,Some(config),None).map_err(|_|"DSH_UNAVAILABLE")?;
  match ws.get_mut(){MaybeTlsStream::Rustls(s)=>{s.sock.set_read_timeout(Some(Duration::from_secs(1))).map_err(|_|"DSH_UNAVAILABLE")?;s.sock.set_write_timeout(Some(Duration::from_secs(1))).map_err(|_|"DSH_UNAVAILABLE")?;},MaybeTlsStream::Plain(s) if self.base.scheme()=="http" && trusted_endpoint(&self.base)=>{s.set_read_timeout(Some(Duration::from_secs(1))).map_err(|_|"DSH_UNAVAILABLE")?;s.set_write_timeout(Some(Duration::from_secs(1))).map_err(|_|"DSH_UNAVAILABLE")?;},_=>return Err("DSH_TLS_REQUIRED")}
  let stream=format!("bob-stream-{}",crate::now_millis());
  ws.send(Message::Text(json!({"type":"open","streamId":stream,"endpoint":endpoint,"payload":{"args":args}}).to_string().into())).map_err(|_|"DSH_UNAVAILABLE")?;
  Ok((ws,stream))
 }
 // Older DSH versions can lack the workspace feed. Keep their native catalog readable.
 fn archived_session_ids(&self) -> Option<std::collections::HashSet<String>> {
  let (mut ws, stream) = self.open_stream("workspace/follow", json!({}), Duration::from_secs(2)).ok()?;
  let deadline = Instant::now() + Duration::from_secs(2);
  while Instant::now() < deadline {
   let Message::Text(text) = ws.read().ok()? else { continue };
   let frame: Value = serde_json::from_str(&text).ok()?;
   if frame["streamId"] != stream { continue; }
   if matches!(frame["type"].as_str(), Some("error" | "end" | "close")) { return None; }
   if frame["type"] == "item" && frame["value"]["type"] == "baseline" {
    let ids = frame["value"]["value"]["archivedSessionIds"].as_array()?.iter()
     .map(|id| id.as_str().map(str::to_owned)).collect();
    let _ = ws.close(None);
    return ids;
   }
  }
  None
 }
 fn snapshot(&self,address:&SessionAddress,max_messages:usize)->Result<Value,&'static str>{
  let mut url=self.base.join("api/remote.mux").map_err(|_|"DSH_PROTOCOL")?;url.set_scheme(if self.base.scheme()=="http" {"ws"} else {"wss"}).map_err(|_|"DSH_PROTOCOL")?;
  let mut req=url.as_str().into_client_request().map_err(|_|"DSH_PROTOCOL")?;
  req.headers_mut().insert("Cookie",self.cookie.parse().map_err(|_|"DSH_PROTOCOL")?);
  req.headers_mut().insert("Origin",self.base.origin().ascii_serialization().parse().map_err(|_|"DSH_PROTOCOL")?);
  req.headers_mut().insert("User-Agent","Bob/1.0.1".parse().unwrap());
  let host=self.base.host_str().ok_or("DSH_ADDRESS_INVALID")?;
  let addresses=(host,self.base.port_or_known_default().ok_or("DSH_ADDRESS_INVALID")?).to_socket_addrs().map_err(|_|"DSH_UNAVAILABLE")?;
  let mut socket=None;
  for address in addresses.take(4) { if let Ok(s)=TcpStream::connect_timeout(&address,Duration::from_secs(3)){socket=Some(s);break;} }
  let socket=socket.ok_or("DSH_UNAVAILABLE")?;
  socket.set_read_timeout(Some(Duration::from_secs(10))).map_err(|_|"DSH_UNAVAILABLE")?;
  socket.set_write_timeout(Some(Duration::from_secs(10))).map_err(|_|"DSH_UNAVAILABLE")?;
  let config=tungstenite::protocol::WebSocketConfig::default().max_message_size(Some(HISTORY_LIMIT)).max_frame_size(Some(HISTORY_LIMIT));
  let (mut ws,_)=tungstenite::client_tls_with_config(req,socket,Some(config),None).map_err(|_|"DSH_UNAVAILABLE")?;
  match ws.get_mut(){MaybeTlsStream::Rustls(s)=>{s.sock.set_read_timeout(Some(Duration::from_secs(15))).map_err(|_|"DSH_UNAVAILABLE")?;s.sock.set_write_timeout(Some(Duration::from_secs(15))).map_err(|_|"DSH_UNAVAILABLE")?;},MaybeTlsStream::Plain(s) if self.base.scheme()=="http" && trusted_endpoint(&self.base)=>{s.set_read_timeout(Some(Duration::from_secs(15))).map_err(|_|"DSH_UNAVAILABLE")?;s.set_write_timeout(Some(Duration::from_secs(15))).map_err(|_|"DSH_UNAVAILABLE")?;},_=>return Err("DSH_TLS_REQUIRED")}
  let stream=format!("bob-{}",crate::now_millis());
  ws.send(Message::Text(json!({"type":"open","streamId":stream,"endpoint":"session/follow","payload":{"args":{"request":{"address":{"kind":"session","sessionId":address.session_id},"maxMessages":max_messages}}}}).to_string().into())).map_err(|_|"DSH_UNAVAILABLE")?;
  let mut size=0; let started=Instant::now();
  for _ in 0..100 {
   if started.elapsed()>Duration::from_secs(20){return Err("DSH_HISTORY_TIMEOUT");}
   let item=ws.read().map_err(history_read_error)?;
   if let Message::Text(text)=item {
    size+=text.len();if size>HISTORY_LIMIT{return Err("DSH_HISTORY_TOO_LARGE");}
    let value:Value=serde_json::from_str(&text).map_err(|_|"DSH_PROTOCOL")?;
    if value["streamId"]==stream && value["type"]=="item" && value["value"]["type"]=="snapshot"{
     let result=Ok(value["value"].clone());
     let _=ws.send(Message::Text(json!({"type":"cancel","streamId":stream}).to_string().into()));
     let _=ws.close(None);return result;
    }
   }
  }Err("DSH_HISTORY_UNAVAILABLE")
 }
 /// Native bounded history paging; cursor is an inclusive immutable log cut.
 pub fn history_page(&self,address:SessionAddress,before:Option<i64>,through:Option<i64>,after:Option<i64>)->Result<Value,&'static str>{
  if before.is_some_and(|n|n<0) || through.is_some_and(|n|n< -1) || before.is_some()!=through.is_some(){return Err("DSH_PAGE_CURSOR_INVALID");}
  if after.is_some_and(|n|n< -1) || after.is_some() && before.is_some(){return Err("DSH_PAGE_CURSOR_INVALID");}
  // Obtain the log cut without subscribing to a multi-megabyte follow snapshot.
  // For older v3 sessions where `session/projections` returns `kind == "migration-required"`,
  // fall back to the cached projection cut (`asOfSeq` + `cwd`) from `session/list`.
  let raw_projection=self.rpc("session/projections",json!({"request":{"sessionId":address.session_id}}))?;
  let (projection,header_cwd)=if raw_projection["kind"]=="sequenced" {
   (raw_projection,Value::Null)
  } else {
   let list_val=self.rpc("session/list",json!({"_request":{}}))?;
   let item=list_val["items"].as_array().and_then(|arr|arr.iter().find(|s|s["sessionId"].as_str()==Some(address.session_id.as_str()))).ok_or("DSH_PROTOCOL")?;
   let item_proj=&item["projections"];
   if item_proj["kind"]!="sequenced" && item_proj["kind"]!="cached" {return Err("DSH_PROTOCOL");}
   (item_proj.clone(),item.get("cwd").cloned().unwrap_or(Value::Null))
  };
  let current=projection["asOfSeq"].as_i64().filter(|n|*n>= -1).ok_or("DSH_PROTOCOL")?;
  if after==Some(current){return Ok(json!({"address":address,"cursor":current,"not_modified":true,"messages":[],"before":0,"source_requests":1,"source_bytes":serde_json::to_vec(&projection).map_err(|_|"DSH_PROTOCOL")?.len()}));}
  let started=Instant::now();
  let cursor=through.unwrap_or(current);
  if cursor>current {return Err("DSH_PAGE_CURSOR_INVALID");}
  let page=self.rpc("session/page",json!({"request":{"address":{"kind":"session","sessionId":address.session_id},"throughSeq":cursor,"beforeSeq":before.unwrap_or(cursor.checked_add(1).ok_or("DSH_PAGE_CURSOR_INVALID")?),"maxMessages":64}}))?;
  let mut snapshot=json!({"type":"snapshot","header":{"id":address.session_id,"cwd":header_cwd},"projections":projection,"cursor":cursor,"records":page["records"],"hasMore":page["hasMore"]});
  let mut requests=2;
  let mut bytes=serde_json::to_vec(&snapshot).map_err(|_|"DSH_PROTOCOL")?.len();
  loop {
   let h=project_history(address.clone(),&snapshot)?;
   let records=snapshot["records"].as_array().ok_or("DSH_PROTOCOL")?;
   let first=records.first().map(|v|v["event"]["seq"].as_i64().ok_or("DSH_PROTOCOL")).transpose()?.unwrap_or(0);
   if records.iter().any(|v|v["event"]["seq"].as_i64().is_none_or(|n|n<0||n>cursor||before.is_some_and(|b|n>=b))) {return Err("DSH_PAGE_CURSOR_INVALID");}
   if h.messages.len()>=10 || !h.partial || first==0 || requests>=32 || started.elapsed()>Duration::from_secs(20) {
    preview_references().lock().map_err(|_|"DSH_UNAVAILABLE")?.remember_snapshot(&self.scope,&h,&snapshot);
    let mut output=serde_json::to_value(&h).map_err(|_|"DSH_PROTOCOL")?;
    let skip=h.messages.len().saturating_sub(10);
    output["messages"]=json!(&h.messages[skip..]);
    if before.is_none() {
     output["pending_questions"]=json!(crate::dsh_session::pending_questions(&snapshot));
     output["question_source"]=json!(self.question_source());
     if let Some(raw_preset) = snapshot["projections"]["values"]["permissions"]["currentValue"]
      .as_str()
      .or_else(|| snapshot["projections"]["values"]["sandboxMode"].as_str())
     {
      output["permission_preset"] = json!(raw_preset);
      if let Some((bob_mode, _)) = normalize_dsh_permission_mode(raw_preset) {
       output["approval_mode"] = json!(bob_mode);
       remember_synced_dsh_permission(&self.scope, &address.session_id, bob_mode);
      }
     }
    }
    output["cursor"]=json!(cursor);
    output["before"]=json!(if skip>0 {h.messages[skip].sequence} else {first});
    output["has_more"]=json!(h.partial || skip>0);
    output["source_requests"]=json!(requests);
    output["source_bytes"]=json!(bytes);
    output["replacements"]=json!(records.iter().filter_map(|v|{let op=&v["event"]["surfaceOp"];if op.is_object(){Some(op.clone())}else{None}}).collect::<Vec<_>>());
    return Ok(output);
   }
   let page=self.rpc("session/page",json!({"request":{"address":{"kind":"session","sessionId":address.session_id},"throughSeq":cursor,"beforeSeq":first,"maxMessages":64}}))?;
   bytes+=serde_json::to_vec(&page).map_err(|_|"DSH_PROTOCOL")?.len();requests+=1;
   if bytes>HISTORY_LIMIT{return Err("DSH_HISTORY_TOO_LARGE");}
   let mut older=page["records"].as_array().ok_or("DSH_PROTOCOL")?.clone();
   if older.is_empty() && page["hasMore"]==true {return Err("DSH_PAGE_NO_PROGRESS");}
   if older.iter().any(|v|v["event"]["seq"].as_i64().is_none_or(|n|n<0||n>=first)){return Err("DSH_PAGE_CURSOR_INVALID");}
   older.extend(records.clone());snapshot["records"]=json!(older);snapshot["hasMore"]=page["hasMore"].clone();
  }
 }
 pub fn preview(&self,address:SessionAddress,path:&str)->Result<Value,&'static str>{self.preview_if_changed(address,path,None)}
 pub fn preview_if_changed(&self,address:SessionAddress,path:&str,known:Option<&Value>)->Result<Value,&'static str>{self.preview_message(address,path,known,None)}
 pub fn preview_message(&self,address:SessionAddress,path:&str,known:Option<&Value>,sequence:Option<i64>)->Result<Value,&'static str>{
  if sequence.is_some_and(|s|s<0 || s==i64::MAX){return Err("DSH_PAGE_CURSOR_INVALID");}
  // Rehydrate a bounded page around the selected reply, including its tool context.
  // A sequence is only a selector: history read with this credential authorizes it.
  if let Some(seq)=sequence {
   let present=preview_references().lock().map_err(|_|"DSH_UNAVAILABLE")?.entries.iter().any(|e|e.scope==self.scope && e.session==address.session_id && e.at.elapsed()<Duration::from_secs(600) && e.contexts.iter().any(|(text,_,s)|*s==seq && text.contains(path)));
   if !present {self.history_page(address.clone(),Some(seq+1),Some(seq),None)?;}
  }
  let ext=preview_extension(path)?;
  let cached=preview_references().lock().map_err(|_|"DSH_UNAVAILABLE")?.root(&self.scope,&address.session_id,path);
  let root=match cached {
   Some(root)=>root,
   None=>{
    self.history_page(address.clone(),None,None,None)?;
    preview_references().lock().map_err(|_|"DSH_UNAVAILABLE")?.root(&self.scope,&address.session_id,path).ok_or("DSH_FILE_NOT_REFERENCED")?
   }
  };
  let paths=preview_references().lock().map_err(|_|"DSH_UNAVAILABLE")?.message_paths(&self.scope,&address.session_id,path,sequence)?;
  // Only exact paths in this reply's observed directories. No filesystem search,
  // no guessed parent traversal, and never choose the first of two real files.
  let mut found=None;
  for candidate in paths {
   preview_extension(&candidate)?;
   let expected=format!("{}/{}",root.trim_end_matches('/'),candidate);
   let args=json!({"workspaceFileScopeId":address.session_id,"path":candidate});
   match self.rpc("workspaceFiles/stat",args) {
    Ok(stat)=>{
     if stat["absolutePath"]!=expected{return Err("DSH_FILE_OUTSIDE_WORKSPACE");}
     if found.is_some(){return Err("DSH_FILE_CONTEXT_AMBIGUOUS");}
     found=Some((candidate,stat));
    },
    Err("DSH_FILE_NOT_FOUND")=>{},
    Err(error)=>return Err(error),
   }
  }
  let (resolved,stat)=found.ok_or("DSH_FILE_NOT_FOUND")?;
  let expected=format!("{}/{}",root.trim_end_matches('/'),resolved);
  let args=json!({"workspaceFileScopeId":address.session_id,"path":resolved});
  let max_size: u64 = if ext == "html" || ext == "htm" {
   6 * 1024 * 1024
  } else if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif" | "svg" | "bmp" | "avif" | "pdf") {
   8 * 1024 * 1024
  } else if matches!(ext.as_str(), "mp4" | "webm" | "mov" | "m4v" | "ogv" | "mp3" | "wav" | "ogg" | "m4a" | "flac" | "aac" | "glb" | "gltf" | "zip" | "blend" | "docx" | "xlsx" | "pptx") {
   16 * 1024 * 1024
  } else {
   4 * 1024 * 1024
  };
  let size=stat["bytes"].as_u64().filter(|n|*n<=max_size).ok_or("DSH_FILE_TOO_LARGE")?;
  let document=["pdf","docx","xlsx","pptx","doc","xls","ppt","odt","ods","odp"].contains(&ext.as_str());
  let version=if document {json!(format!("document-v1:{}",stat["version"]))} else {stat["version"].clone()};
  if known.is_some_and(|k| !stat["version"].is_null() && k["resolved_path"]==resolved && k["version"]==version && k["bytes"]==stat["bytes"]) {
   return Ok(json!({"not_modified":true,"path":path,"resolved_path":resolved,"connection_id":address.connection_id,"session_id":address.session_id,"version":version,"bytes":size}));
  }
  let mut url=self.base.join("api/file").map_err(|_|"DSH_PROTOCOL")?;
  url.query_pairs_mut().append_pair("path",&expected);
  let response=self.http.get(url).header("Cookie",&self.cookie).timeout(Duration::from_secs(30)).send().map_err(|e|if e.is_timeout(){"DSH_FILE_TIMEOUT"}else{"DSH_FILE_UNAVAILABLE"})?;
  if !response.status().is_success(){return Err(match response.status().as_u16(){404=>"DSH_FILE_NOT_FOUND",413=>"DSH_FILE_TOO_LARGE",_=>"DSH_FILE_UNAVAILABLE"});}
  let mut bytes=Vec::new();
  response.take(max_size+1).read_to_end(&mut bytes).map_err(|_|"DSH_FILE_UNAVAILABLE")?;
  if bytes.len() as u64!=size {return Err("DSH_FILE_CHANGED");}
  let after=self.rpc("workspaceFiles/stat",args)?;
  if after["absolutePath"]!=stat["absolutePath"] || after["version"]!=stat["version"] || after["bytes"]!=stat["bytes"] {return Err("DSH_FILE_CHANGED");}
  use base64::Engine;
  use sha2::{Digest,Sha256};
  let (preview_kind, preview_mime) = classify_preview_artifact(&ext, &bytes);
  let mut result=json!({"path":path,"resolved_path":resolved,"extension":ext,"preview_kind":preview_kind,"preview_mime":preview_mime,"data":base64::engine::general_purpose::STANDARD.encode(&bytes),"bytes":size,"version":version,"sha256":format!("{:x}",Sha256::digest(&bytes)),"source":"current_workspace","connection_id":address.connection_id,"session_id":address.session_id});
  if document {result["document"]=crate::agy_directory::render_document_bytes(&bytes,&ext)?;}
  Ok(result)
 }
 pub fn resolve_session_workspace(&self,session:&str)->Option<String>{
  if let Ok(guard)=preview_references().lock() {
   if let Some(root)=guard.session_root(&self.scope,session) { return Some(root); }
  }
  if let Ok(list)=self.list() {
   if let Some(arr)=list.as_array() {
    for item in arr {
     if item["id"].as_str()==Some(session) {
      if let Some(w)=item["workspace"].as_str().filter(|s|!s.trim().is_empty()) {
       return Some(w.to_owned());
      }
     }
    }
   }
  }
  None
 }
 /// Reuse a native identity after an ambiguous response. DSH checks the
 /// identity's cwd when adopting an existing session.
 pub fn create_session(&self, address: SessionAddress, workspace: &str, title: &str) -> Result<Value, &'static str> {
  self.create_session_checked(address,workspace,title,false)
 }
 pub fn create_session_in_authorized_workspace(&self, data:&std::path::Path, address:SessionAddress, workspace:&str,title:&str)->Result<Value,&'static str>{
  if address.connection_id!="local" {return Err("HARNESS_LOCAL_NODE_REQUIRED");}
  crate::host_tools::WorkspaceGrantStore::open(data)?.resolve_authorized_path(workspace,true)?;
  self.create_session_checked(address,workspace,title,true)
 }
 fn create_session_checked(&self,address:SessionAddress,workspace:&str,title:&str,authorized:bool)->Result<Value,&'static str>{
  let id = &address.session_id;
  let uuid = id.strip_prefix("session-").ok_or("DSH_SESSION_REQUIRED")?;
  if uuid.len() != 36 || !uuid.bytes().enumerate().all(|(i, b)|
   if matches!(i, 8 | 13 | 18 | 23) { b == b'-' } else { b.is_ascii_hexdigit() })
   || workspace.is_empty() || workspace.len() > 4096 || workspace.chars().any(char::is_control)
   || title.trim().is_empty() || title.len() > 256 || title.chars().any(char::is_control) {
   return Err("DSH_CREATE_INVALID");
  }
  let list = self.list()?;
  let rows = list.as_array().ok_or("DSH_PROTOCOL")?;
  if !authorized && !rows.iter().any(|row| row["workspace"].as_str() == Some(workspace)) {
   return Err("DSH_WORKSPACE_NOT_AVAILABLE");
  }
  if let Some(row) = rows.iter().find(|row| row["id"].as_str() == Some(id.as_str())) {
   if row["workspace"].as_str() != Some(workspace) {
    return Err("DSH_IDENTITY_MISMATCH");
   }
   // A named session is already usable. Do not overwrite a later user rename.
   if let Some(saved_title) = row["title"].as_str().filter(|s| !s.is_empty() && *s != id.as_str()) {
    return Ok(json!({"address":address,"title":saved_title,"workspace":workspace,"source_kind":"dsh_native"}));
   }
  }
  let created = self.rpc("session/create", json!({"request":{"sessionId":id,"cwd":workspace}}))?;
  if created["sessionId"].as_str() != Some(id.as_str()) {
   return Err("DSH_IDENTITY_MISMATCH");
  }
  // A title event materializes the otherwise lazy blank session. No prompt is sent.
  let renamed = self.rpc("session/rename", json!({"request":{"sessionId":id,"title":title}}))?;
  let title = renamed["title"].as_str().filter(|s| !s.is_empty()).ok_or("DSH_CREATE_UNCONFIRMED")?;
  if renamed["seq"].as_i64().is_none_or(|seq| seq < 0) {
   return Err("DSH_CREATE_UNCONFIRMED");
  }
  Ok(json!({"address":address,"title":title,"workspace":workspace,"source_kind":"dsh_native"}))
 }

 pub fn cancel_session(&self,address:SessionAddress)->Result<Value,&'static str>{
  let session=address.session_id.as_str();
  if session.trim().is_empty() || session.len()>256 || session.chars().any(char::is_control)
     || crate::agy_directory::owns_readable_session(session) {return Err("DSH_SESSION_REQUIRED");}
  let list=self.list()?;
  let running=list.as_array().and_then(|rows|rows.iter().find(|row|row["id"].as_str()==Some(session)))
   .and_then(|row|row["running"].as_bool()).ok_or("DSH_SESSION_REQUIRED")?;
  if !running {return Ok(json!({"address":address,"status":"idle"}));}
  let result=self.rpc("session/cancel",json!({"request":{"sessionId":session}}))?;
  if result["accepted"]!=true {return Err("DSH_CANCEL_UNCONFIRMED");}
  Ok(json!({"address":address,"status":"cancel_requested"}))
 }
 pub fn prompt(&self,session:&str,text:&str,id:&str)->Result<Value,&'static str>{
  let result=self.rpc("session/prompt",json!({"request":{"requestId":id,"sessionId":session,"mode":"queue","content":[{"type":"text","text":text}]}}))?;
  if result["accepted"]!=true{return Err("DSH_RECEIPT_UNKNOWN");} Ok(json!({"status":"accepted","session_id":session,"request_id":id}))
 }

 /// Switch a DSH native session's permission preset via `commands/execute` (`/permission <preset>`).
 pub fn set_permission_preset(&self, address: SessionAddress, mode: &str) -> Result<Value, &'static str> {
  let session = address.session_id.as_str();
  if session.trim().is_empty()
   || session.len() > 256
   || session.chars().any(char::is_control)
   || !session.starts_with("session-")
   || crate::agy_directory::owns_readable_session(session)
  {
   return Err("DSH_SESSION_REQUIRED");
  }
  let (bob_mode, dsh_preset) =
   normalize_dsh_permission_mode(mode).ok_or("DSH_PERMISSION_MODE_INVALID")?;
  let res = self.rpc(
   "commands/execute",
   json!({
    "agentId": session,
    "line": format!("/permission {dsh_preset}"),
    "submittedAttachments": [],
   }),
  )?;
  let result_obj = res.get("result").filter(|v| v.is_object()).unwrap_or(&res);
  if result_obj.get("kind").and_then(Value::as_str) != Some("success") {
   return Err("DSH_PERMISSION_UPDATE_FAILED");
  }
  remember_synced_dsh_permission(&self.scope, session, bob_mode);
  Ok(json!({
   "address": address,
   "approval_mode": bob_mode,
   "permission_preset": dsh_preset,
   "command_id": res.get("commandId").cloned().unwrap_or(Value::Null),
   "text": result_obj.get("text").cloned().unwrap_or(Value::Null),
  }))
 }

 /// Synchronize a DSH native session's permission preset only when the cached preset differs.
 pub fn ensure_permission_preset(&self, address: SessionAddress, mode: &str) -> Result<(), &'static str> {
  let session = address.session_id.as_str();
  if !session.starts_with("session-") || crate::agy_directory::owns_readable_session(session) {
   return Ok(());
  }
  let (bob_mode, _) = normalize_dsh_permission_mode(mode).ok_or("DSH_PERMISSION_MODE_INVALID")?;
  if is_synced_dsh_permission(&self.scope, session, bob_mode) {
   return Ok(());
  }
  self.set_permission_preset(address, bob_mode).map(|_| ())
 }

 /// Submit structured answers for a pending DSH `ask_user_question` call.
 /// Tries `userQuestions/answer` for `continued` (and hibernated) questions first,
 /// falls back to settling a live `open` waterfall via `/api/remote.mux` `$events` + `/api/$events/result`,
 /// and retries `userQuestions/answer` once to absorb `open -> continued` transitions.
 pub fn answer_question(&self, address: SessionAddress, call_id: &str, answers: &Value) -> Result<Value, &'static str> {
  let session = address.session_id.as_str();
  if session.trim().is_empty()
   || session.len() > 256
   || session.chars().any(char::is_control)
   || crate::agy_directory::owns_readable_session(session)
  {
   return Err("DSH_SESSION_REQUIRED");
  }
  let call_id = call_id.trim();
  if call_id.is_empty() || call_id.len() > 256 || call_id.chars().any(char::is_control) {
   return Err("DSH_QUESTION_INVALID");
  }
  let items = answers.as_array().filter(|a| (1..=8).contains(&a.len())).ok_or("DSH_QUESTION_INVALID")?;
  let mut expected_qids = std::collections::BTreeSet::<String>::new();
  let mut normalized = Vec::with_capacity(items.len());
  for item in items {
   let obj = item.as_object().ok_or("DSH_QUESTION_INVALID")?;
   let qid = obj
    .get("id")
    .and_then(Value::as_str)
    .map(str::trim)
    .filter(|s| !s.is_empty() && s.chars().count() <= 128 && !s.chars().any(char::is_control))
    .ok_or("DSH_QUESTION_INVALID")?;
   if !expected_qids.insert(qid.to_owned()) {
    return Err("DSH_QUESTION_INVALID");
   }
   let selected = match obj.get("selected") {
    None | Some(Value::Null) => Vec::new(),
    Some(Value::Array(arr)) if arr.len() <= 12 => {
     let mut labels = Vec::with_capacity(arr.len());
     for label_val in arr {
      let label = label_val
       .as_str()
       .map(str::trim)
       .filter(|s| !s.is_empty() && s.chars().count() <= 256 && !s.chars().any(char::is_control))
       .ok_or("DSH_QUESTION_INVALID")?;
      labels.push(Value::String(label.to_owned()));
     }
     labels
    }
    _ => return Err("DSH_QUESTION_INVALID"),
   };
   let custom = match obj.get("custom") {
    None | Some(Value::Null) => None,
    Some(Value::String(s)) => {
     let trimmed = s.trim();
     if trimmed.is_empty() {
      None
     } else if trimmed.chars().count() > 4096 || trimmed.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t')) {
      return Err("DSH_QUESTION_INVALID");
     } else {
      Some(trimmed.to_owned())
     }
    }
    _ => return Err("DSH_QUESTION_INVALID"),
   };
   if selected.is_empty() && custom.is_none() {
    return Err("DSH_QUESTION_INVALID");
   }
   let mut norm_item = serde_json::Map::new();
   norm_item.insert("id".into(), Value::String(qid.to_owned()));
   norm_item.insert("selected".into(), Value::Array(selected));
   if let Some(custom_text) = custom {
    norm_item.insert("custom".into(), Value::String(custom_text));
   }
   normalized.push(Value::Object(norm_item));
  }
  let answer_payload = json!({ "answers": normalized });

  // Attempt 1: continued / cold-resumable RPC
  match self.rpc_with_code("userQuestions/answer", json!({ "agentId": session, "callId": call_id, "answer": answer_payload })) {
   Ok(Value::Bool(true)) => {
    return Ok(json!({ "address": address, "call_id": call_id, "status": "answered", "delivery": "continued" }));
   }
   Err((_, Some(ref code))) if code == "REPLY_QUEUED" => {
    return Ok(json!({ "address": address, "call_id": call_id, "status": "already_queued", "delivery": "continued" }));
   }
   Err((_, Some(ref code))) if code == "BAD_ANSWER" => return Err("DSH_QUESTION_INVALID"),
   Err((e @ ("DSH_UNAVAILABLE" | "DSH_HISTORY_TIMEOUT" | "DSH_AUTH_REJECTED" | "DSH_TLS_REQUIRED"), _)) => return Err(e),
   Ok(Value::Bool(false)) | Ok(_) | Err(_) => {}
  }

  // Attempt 2: live open waterfall via `$events` WebSocket + `$events/result` POST
  let (mut ws, stream) = self.open_stream("$events", json!({}), Duration::from_secs(3))?;
  match ws.get_mut() {
   MaybeTlsStream::Rustls(s) => {
    s.sock.set_read_timeout(Some(Duration::from_millis(400))).map_err(|_| "DSH_UNAVAILABLE")?;
   }
   MaybeTlsStream::Plain(s) if self.base.scheme() == "http" && trusted_endpoint(&self.base) => {
    s.set_read_timeout(Some(Duration::from_millis(400))).map_err(|_| "DSH_UNAVAILABLE")?;
   }
   _ => return Err("DSH_TLS_REQUIRED"),
  }
  let mut client_id: Option<String> = None;
  let deadline = Instant::now() + Duration::from_millis(1500);
  while Instant::now() < deadline {
   match ws.read() {
    Ok(Message::Text(text)) => {
     let Ok(frame) = serde_json::from_str::<Value>(&text) else { continue };
     if frame["streamId"] != stream {
      continue;
     }
     if matches!(frame["type"].as_str(), Some("error" | "end" | "close")) {
      break;
     }
     if frame["type"] != "item" {
      continue;
     }
     let item = &frame["value"];
     if item["type"] == "ready" {
      client_id = item["clientId"].as_str().map(str::to_owned);
      continue;
     }
     if item["type"] == "waterfall"
      && item["event"] == "user-questions/request"
      && item["agentId"].as_str() == Some(session)
     {
      let wait_call_id = item["request"]["wait"]["callId"].as_str();
      let matches_call = wait_call_id == Some(call_id)
       || (wait_call_id.is_none()
        && item["request"]["questions"].as_array().is_some_and(|qs| {
         let wf_ids: std::collections::BTreeSet<String> = qs
          .iter()
          .filter_map(|q| q["id"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned))
          .collect();
         !wf_ids.is_empty() && wf_ids == expected_qids
        }));
      if matches_call {
       if let (Some(cid), Some(eid)) = (client_id.as_deref(), item["eventId"].as_str()) {
        let res = self.rpc(
         "$events/result",
         json!({ "clientId": cid, "eventId": eid, "outcome": { "kind": "result", "value": answer_payload } }),
        );
        let _ = ws.send(Message::Text(json!({ "type": "cancel", "streamId": stream }).to_string().into()));
        let _ = ws.close(None);
        res?;
        return Ok(json!({ "address": address, "call_id": call_id, "status": "answered", "delivery": "open_waterfall" }));
       }
      }
     }
    }
    Ok(Message::Ping(_) | Message::Pong(_) | Message::Binary(_) | Message::Frame(_)) => {}
    Ok(Message::Close(_)) => break,
    Err(tungstenite::Error::Io(ref e)) if matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock) => {
     if client_id.is_some() {
      break;
     }
    }
    Err(_) => break,
   }
  }
  let _ = ws.send(Message::Text(json!({ "type": "cancel", "streamId": stream }).to_string().into()));
  let _ = ws.close(None);

  // Attempt 3: recover from mid-flight `open -> continued` timeout transition
  match self.rpc_with_code("userQuestions/answer", json!({ "agentId": session, "callId": call_id, "answer": answer_payload })) {
   Ok(Value::Bool(true)) => Ok(json!({ "address": address, "call_id": call_id, "status": "answered", "delivery": "continued" })),
   Err((_, Some(ref code))) if code == "REPLY_QUEUED" => Ok(json!({ "address": address, "call_id": call_id, "status": "already_queued", "delivery": "continued" })),
   Ok(Value::Bool(false)) => Err("DSH_QUESTION_EXPIRED"),
   Err((_, Some(ref code))) if code == "BAD_ANSWER" => Err("DSH_QUESTION_INVALID"),
   Ok(_) => Err("DSH_QUESTION_EXPIRED"),
   Err((e, _)) => Err(e),
  }
 }
}

// Durable one-shot dispatch receipts. A crash or ambiguous response never permits replay.
pub fn dispatch_once(dir:&std::path::Path, connection:&str, session:&str, text:&str, id:&str, send:impl FnOnce()->Result<Value,&'static str>)->Result<Value,&'static str>{
 crate::tool_policy::require(dir,connection,crate::tool_policy::session_tool(session))?;
 use sha2::{Digest,Sha256};
 let receipts=dir.join("dsh-dispatch-receipts");
 std::fs::create_dir_all(&receipts).map_err(|_|"DSH_RECEIPT_WRITE_FAILED")?;
 let key=format!("{:x}",Sha256::digest(serde_json::to_vec(&(connection,session,id)).map_err(|_|"DSH_PROTOCOL")?));
 let path=receipts.join(format!("{key}.json"));
 let digest=format!("{:x}",Sha256::digest(text.as_bytes()));
 match std::fs::OpenOptions::new().write(true).create_new(true).open(&path){
  Ok(mut file)=>{file.write_all(json!({"status":"unknown","text_sha256":digest}).to_string().as_bytes()).and_then(|_|file.sync_all()).map_err(|_|"DSH_RECEIPT_WRITE_FAILED")?;},
  Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>{
   let previous:Value=serde_json::from_slice(&std::fs::read(&path).map_err(|_|"DSH_RECEIPT_UNKNOWN")?).map_err(|_|"DSH_RECEIPT_UNKNOWN")?;
   if previous["text_sha256"]!=digest{return Err("DSH_REQUEST_CONFLICT");}
   return if previous["status"]=="accepted"{Ok(previous["receipt"].clone())}else{Err("DSH_RECEIPT_UNKNOWN")};
  },Err(_)=>return Err("DSH_RECEIPT_WRITE_FAILED")
 }
 let result=send()?;
 let mut file=std::fs::OpenOptions::new().write(true).truncate(true).open(path).map_err(|_|"DSH_RECEIPT_UNKNOWN")?;
 file.write_all(json!({"status":"accepted","text_sha256":digest,"receipt":result}).to_string().as_bytes()).and_then(|_|file.sync_all()).map_err(|_|"DSH_RECEIPT_UNKNOWN")?;
 Ok(result)
}
#[cfg(test)] mod tests{
 use super::*;
 #[test]
 fn creation_refuses_invalid_identity_and_request_before_network() {
  let client = DshClient {
   base: reqwest::Url::parse("https://example.invalid/").unwrap(),
   cookie: String::new(),
   http: reqwest::blocking::Client::new(),
   scope: String::new(),
  };
  let address = SessionAddress {
   connection_id: "node".into(),
   session_id: "session-00000000-0000-4000-8000-000000000000".into(),
  };
  assert_eq!(client.create_session(address.clone(), "", "Demo"), Err("DSH_CREATE_INVALID"));
  assert_eq!(client.create_session(address, "/projects/demo", ""), Err("DSH_CREATE_INVALID"));
  assert_eq!(client.create_session(SessionAddress {connection_id:"node".into(), session_id:"codex:existing".into()}, "/projects/demo", "Demo"), Err("DSH_SESSION_REQUIRED"));
 }

 #[test] fn history_capacity_and_timeout_have_distinct_errors(){
  assert_eq!(history_read_error(tungstenite::Error::Capacity(tungstenite::error::CapacityError::MessageTooLong{size:20*1024*1024,max_size:HISTORY_LIMIT})),"DSH_HISTORY_TOO_LARGE");
  assert_eq!(history_read_error(tungstenite::Error::Io(std::io::Error::from(std::io::ErrorKind::TimedOut))),"DSH_HISTORY_TIMEOUT");
  assert_eq!(history_read_error(tungstenite::Error::ConnectionClosed),"DSH_HISTORY_UNAVAILABLE");
 }
 #[test] fn real_sized_snapshot_fits_bounded_history_budget(){
  use tungstenite::{WebSocket,protocol::Role};
  let payload="x".repeat(4_684_655);
  let mut sender=WebSocket::from_raw_socket(std::io::Cursor::new(Vec::new()),Role::Server,None);
  sender.send(Message::Text(payload.clone().into())).unwrap();
  let bytes=sender.get_ref().get_ref().clone();
  let config=tungstenite::protocol::WebSocketConfig::default().max_message_size(Some(HISTORY_LIMIT)).max_frame_size(Some(HISTORY_LIMIT));
  let mut receiver=WebSocket::from_raw_socket(std::io::Cursor::new(bytes),Role::Client,Some(config));
  assert_eq!(receiver.read().unwrap().into_text().unwrap().len(),payload.len());
 }
 #[test] fn refuses_replay_after_unknown(){let d=tempfile::tempdir().unwrap();assert!(dispatch_once(d.path(),"c","s","hello","r",||Err("DSH_RECEIPT_UNKNOWN")).is_err());assert!(dispatch_once(d.path(),"c","s","hello","r",||panic!("must not resend")).is_err());}
 #[test] fn dedup_and_bind_payload(){let d=tempfile::tempdir().unwrap();let v=json!({"status":"accepted"});assert_eq!(dispatch_once(d.path(),"c","s","hello","r",||Ok(v.clone())).unwrap(),v);assert_eq!(dispatch_once(d.path(),"c","s","hello","r",||panic!("duplicate")).unwrap(),v);assert_eq!(dispatch_once(d.path(),"c","s","changed","r",||panic!("conflict")).unwrap_err(),"DSH_REQUEST_CONFLICT");}
}

// Read-only recovery: absence or a matching message is not proof of non-delivery.
pub fn inspect_receipt(dir:&std::path::Path, connection:&str, session:&str, text:&str, id:&str)->Result<Value,&'static str>{
 use sha2::{Digest,Sha256};
 let key=format!("{:x}",Sha256::digest(serde_json::to_vec(&(connection,session,id)).map_err(|_|"DSH_PROTOCOL")?));
 let path=dir.join("dsh-dispatch-receipts").join(format!("{key}.json"));
 let bytes=match std::fs::read(path){Ok(b)=>b,Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return Ok(json!({"status":"unknown"})),Err(_)=>return Err("DSH_RECEIPT_UNKNOWN")};
 let value:Value=serde_json::from_slice(&bytes).map_err(|_|"DSH_RECEIPT_UNKNOWN")?;
 let digest=format!("{:x}",Sha256::digest(text.as_bytes()));
 if value["text_sha256"]!=digest{return Err("DSH_REQUEST_CONFLICT");}
 if value["status"]=="accepted" && value["receipt"]["session_id"]==session && value["receipt"]["request_id"]==id {
  Ok(value["receipt"].clone())
 }else{Ok(json!({"status":"unknown"}))}
}
#[cfg(test)] mod recovery_tests {
 use super::*;
 #[test] fn recovery_requires_exact_identity_and_payload(){
  let d=tempfile::tempdir().unwrap();
  let receipt=json!({"status":"accepted","session_id":"s","request_id":"r"});
  dispatch_once(d.path(),"c","s","hello","r",||Ok(receipt.clone())).unwrap();
  assert_eq!(inspect_receipt(d.path(),"c","s","hello","r").unwrap(),receipt);
  assert_eq!(inspect_receipt(d.path(),"other","s","hello","r").unwrap()["status"],"unknown");
  assert_eq!(inspect_receipt(d.path(),"c","s","changed","r").unwrap_err(),"DSH_REQUEST_CONFLICT");
 }
 #[test] fn uncertain_receipt_never_unlocks_resend(){
  let d=tempfile::tempdir().unwrap();
  let _=dispatch_once(d.path(),"c","s","hello","r",||Err("DSH_RECEIPT_UNKNOWN"));
  assert_eq!(inspect_receipt(d.path(),"c","s","hello","r").unwrap()["status"],"unknown");
  assert!(dispatch_once(d.path(),"c","s","hello","r",||panic!("replayed")).is_err());
 }
}

fn is_safe_preview_relative_parts(parts: &[&str]) -> bool {
  if parts.is_empty() {
    return false;
  }
  let last = parts.len() - 1;
  for (idx, &p) in parts.iter().enumerate() {
    if p.is_empty() || p == "." || p == ".." {
      return false;
    }
    let low = p.to_ascii_lowercase();
    if idx < last {
      if matches!(
        low.as_str(),
        ".git" | ".hg" | ".svn" | ".ssh" | ".gnupg" | ".gpg"
          | ".aws" | ".azure" | ".gcloud" | ".kube" | ".docker"
          | ".npm" | ".cargo" | ".config"
          | ".vault" | "vault" | ".secrets" | "secrets" | "private_keys"
      ) {
        return false;
      }
    } else {
      if low.starts_with('.') {
        return false;
      }
      if matches!(
        low.as_str(),
        ".env" | ".npmrc" | ".netrc" | ".pypirc" | ".git-credentials" | ".htpasswd"
          | ".dockercfg" | ".pgpass" | ".my.cnf" | ".aws_credentials"
          | "authorized_keys" | "known_hosts"
          | "credentials.json" | "secrets.json" | "secrets.yaml" | "secrets.yml"
          | "secrets.toml" | "secrets.ini" | "auth.json" | "token.json"
      ) {
        return false;
      }
      if low.starts_with("id_rsa")
        || low.starts_with("id_ed25519")
        || low.starts_with("id_ecdsa")
        || low.starts_with("id_dsa")
        || low.starts_with("service-account")
        || low.contains(".env.")
        || low.ends_with(".env")
        || (low.contains("-sa-") && low.ends_with(".json"))
      {
        return false;
      }
      let ext = low.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
      if matches!(
        ext,
        "env" | "pem" | "key" | "p12" | "pfx" | "jks" | "keystore" | "kdbx"
          | "ovpn" | "ppk" | "age" | "gpg" | "asc"
          | "sqlite" | "sqlite3" | "db" | "ldb" | "wal" | "shm"
      ) {
        return false;
      }
    }
  }
  if parts.len() >= 2
    && parts[0].eq_ignore_ascii_case(".local")
    && matches!(
      parts[1].to_ascii_lowercase().as_str(),
      "share" | "state" | "bin" | "lib" | "etc"
    )
  {
    return false;
  }
  true
}

fn classify_preview_artifact(ext: &str, bytes: &[u8]) -> (&'static str, &'static str) {
  match ext {
    "png" => ("image", "image/png"),
    "jpg" | "jpeg" => ("image", "image/jpeg"),
    "webp" => ("image", "image/webp"),
    "gif" => ("image", "image/gif"),
    "svg" => ("image", "image/svg+xml"),
    "bmp" => ("image", "image/bmp"),
    "avif" => ("image", "image/avif"),
    "mp4" => ("video", "video/mp4"),
    "webm" => ("video", "video/webm"),
    "mov" => ("video", "video/quicktime"),
    "m4v" => ("video", "video/x-m4v"),
    "ogv" => ("video", "video/ogg"),
    "mp3" => ("audio", "audio/mpeg"),
    "wav" => ("audio", "audio/wav"),
    "ogg" => ("audio", "audio/ogg"),
    "m4a" => ("audio", "audio/mp4"),
    "flac" => ("audio", "audio/flac"),
    "aac" => ("audio", "audio/aac"),
    "opus" => ("audio", "audio/opus"),
    "html" | "htm" => ("html", "text/html;charset=utf-8"),
    "pdf" => ("document", "application/pdf"),
    "docx" => ("document", "application/vnd.openxmlformats-officedocument.wordprocessingml.document"),
    "xlsx" => ("document", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"),
    "pptx" => ("document", "application/vnd.openxmlformats-officedocument.presentationml.presentation"),
    "doc" => ("document", "application/msword"),
    "xls" => ("document", "application/vnd.ms-excel"),
    "ppt" => ("document", "application/vnd.ms-powerpoint"),
    "odt" => ("document", "application/vnd.oasis.opendocument.text"),
    "ods" => ("document", "application/vnd.oasis.opendocument.spreadsheet"),
    "odp" => ("document", "application/vnd.oasis.opendocument.presentation"),
    "md" | "txt" | "csv" | "tsv" | "log" | "json" | "jsonl" | "yaml" | "yml" | "toml" | "ini" | "cfg"
    | "xml" | "gd" | "tscn" | "js" | "mjs" | "cjs" | "ts" | "tsx" | "jsx" | "vue" | "css"
    | "py" | "rs" | "go" | "sh" | "ps1" | "sql" | "c" | "cpp" | "h" | "hpp" => {
      ("text", "text/plain;charset=utf-8")
    }
    "glb" => ("download", "model/gltf-binary"),
    "gltf" => ("download", "model/gltf+json"),
    "zip" => ("download", "application/zip"),
    _ => {
      let sample_len = bytes.len().min(8192);
      if bytes.len() <= 2 * 1024 * 1024
        && !bytes[..sample_len].contains(&0)
        && std::str::from_utf8(bytes).is_ok()
      {
        ("text", "text/plain;charset=utf-8")
      } else {
        ("download", "application/octet-stream")
      }
    }
  }
}

fn preview_extension(path:&str)->Result<String,&'static str>{
  if path.is_empty() || path.len()>512 || path.contains(['\\',':','%','?','#']) || path.starts_with('/') {return Err("DSH_FILE_PATH_REJECTED");}
  let parts: Vec<&str> = path.split('/').collect();
  if !is_safe_preview_relative_parts(&parts) {return Err("DSH_FILE_PATH_REJECTED");}
  let ext=parts.last().and_then(|leaf| leaf.rsplit_once('.')).map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
  Ok(ext)
}

#[cfg(test)] mod preview_tests {
 use super::*;
 #[test] fn allowed_preview_paths(){
  assert_eq!(preview_extension("snapshots/view.png").unwrap(),"png");
  assert_eq!(preview_extension("docs/progress.md").unwrap(),"md");
  assert_eq!(preview_extension(".local/review3/street.png").unwrap(),"png");
  assert_eq!(preview_extension(".local/portable/Urban-Commons-V06.html").unwrap(),"html");
  assert_eq!(preview_extension(".bob_attachments/shot.png").unwrap(),"png");
  assert_eq!(preview_extension("scenarios/bryant-park/graybox/previews/Bryant-Park-V06.mp4").unwrap(),"mp4");
  assert_eq!(preview_extension(".renders/scene_v2.webm").unwrap(),"webm");
  assert_eq!(preview_extension(".outputs/model.glb").unwrap(),"glb");
  assert_eq!(preview_extension("dist/bundle.zip").unwrap(),"zip");
  assert_eq!(preview_extension("custom/audio.wav").unwrap(),"wav");
 }
 #[test] fn document_preview_paths(){for ext in ["pdf","docx","xlsx","pptx","doc","xls","ppt","odt","ods","odp"] {assert_eq!(preview_extension(&format!("docs/report.{ext}")).unwrap(),ext);}}
 #[test] fn reject_unsafe_preview_paths(){for p in ["../secret.md","/etc/config.txt","a/../../b.md",".env",".env.production","a/.secret.txt",".git/config.txt",".ssh/id_rsa",".aws/credentials",".local/share/bob/hub.json",".local/state/x.json",".local/.env.json","certs/server.pem","vault/keys.json","data/app.sqlite","C:/secret.txt","a%2fb.md","https://host/a.png","private.key","a//b.md"] {assert!(preview_extension(p).is_err(),"{p}");}}
}

#[cfg(test)] mod paging_tests {
 use super::*;
 #[test] fn invalid_page_cursors_fail_before_network() {
  let client=DshClient{base:reqwest::Url::parse("https://example.invalid/").unwrap(),cookie:String::new(),scope:String::new(),http:reqwest::blocking::Client::new()};
  let address=SessionAddress{connection_id:"c".into(),session_id:"s".into()};
  for (before,through,after) in [(Some(-1),Some(2),None),(Some(1),None,None),(None,Some(2),None),(None,None,Some(-2)),(Some(1),Some(2),Some(2))] {
   assert_eq!(client.history_page(address.clone(),before,through,after).unwrap_err(),"DSH_PAGE_CURSOR_INVALID");
  }
 }
}

#[cfg(test)] mod reference_cache_tests {
 use super::*;
 fn history(session:&str,root:&str,text:&str)->History {
  History{address:SessionAddress{connection_id:"connection".into(),session_id:session.into()},workspace:Some(root.into()),messages:vec![crate::dsh_session::Message{sequence:1,role:"assistant".into(),text:text.into(),created_at:None}],partial:true,omitted:0,request_results:vec![]}
 }
 #[test] fn read_timeout_is_not_an_unknown_send_receipt(){
  assert_eq!(rpc_transport_error("session/page",true),"DSH_HISTORY_TIMEOUT");
  assert_eq!(rpc_transport_error("workspaceFiles/stat",true),"DSH_FILE_TIMEOUT");
  assert_eq!(rpc_transport_error("session/prompt",true),"DSH_RECEIPT_UNKNOWN");
 }
 #[test] fn references_are_scoped_and_require_server_history() {
  let mut cache=PreviewReferences::default();
  let mut h=history("s","/workspace","![image](snapshots/a.png)");
  cache.remember("auth-a",&h);
  assert_eq!(cache.root("auth-a","s","snapshots/a.png"),Some("/workspace".into()));
  assert_eq!(cache.root("auth-b","s","snapshots/a.png"),None);
  assert_eq!(cache.root("auth-a","other","snapshots/a.png"),None);
  assert_eq!(cache.root("auth-a","s","private.txt"),None);
  h.messages[0].role="user".into();cache.remember("auth-b",&h);
  assert_eq!(cache.root("auth-b","s","snapshots/a.png"),None);
 }
 #[test] fn references_expire_and_workspace_change_invalidates_old_scope() {
  let mut cache=PreviewReferences::default();
  cache.remember("a",&history("s","/old","a.png"));
  cache.entries[0].at=Instant::now()-Duration::from_secs(601);
  assert_eq!(cache.root("a","s","a.png"),None);
  cache.remember("a",&history("s","/old","a.png"));
  cache.remember("a",&history("s","/new","b.png"));
  assert_eq!(cache.root("a","s","a.png"),None);
  assert_eq!(cache.root("a","s","b.png"),Some("/new".into()));
 }
 #[test] fn reference_storage_is_bounded_and_preserves_multiple_pages() {
  let mut cache=PreviewReferences::default();
  for i in 0..100 {cache.remember("a",&history(&format!("s{i}"),"/workspace",&"x".repeat(200000)));}
  assert!(cache.entries.len()<=64);assert!(cache.bytes<=8*1024*1024);
  cache.remember("a",&history("s","/workspace","older.png"));
  cache.remember("a",&history("s","/workspace","newer.png"));
  assert!(cache.root("a","s","older.png").is_some());
  assert!(cache.root("a","s","newer.png").is_some());
 }
}

fn cookie_cache_path(cache_dir: &std::path::Path, endpoint: &str) -> std::path::PathBuf {
 use sha2::{Digest, Sha256};
 let key = format!("{:x}", Sha256::digest(endpoint.trim().as_bytes()));
 cache_dir.join("dsh-auth-sessions").join(format!("{key}.json"))
}

pub fn load_cached_cookie(cache_dir: &std::path::Path, endpoint: &str) -> Option<String> {
 let path = cookie_cache_path(cache_dir, endpoint);
 let bytes = std::fs::read(path).ok()?;
 let val: Value = serde_json::from_slice(&bytes).ok()?;
 if val["endpoint"].as_str()? != endpoint.trim() { return None; }
 let cookie = val["cookie"].as_str()?.trim();
 if cookie.starts_with("dsh-auth-") && cookie.len() <= 8192 { Some(cookie.to_owned()) } else { None }
}

fn cached_cookie_recently_verified(cache_dir: &std::path::Path, endpoint: &str, max_age_ms: i64) -> bool {
 let path = cookie_cache_path(cache_dir, endpoint);
 let Ok(bytes) = std::fs::read(path) else { return false; };
 let Ok(val) = serde_json::from_slice::<Value>(&bytes) else { return false; };
 let Some(updated_at) = val["updated_at"].as_i64() else { return false; };
 let age = crate::now_millis().saturating_sub(updated_at);
 (0..=max_age_ms).contains(&age)
}

pub fn save_cached_cookie_atomic(cache_dir: &std::path::Path, endpoint: &str, cookie: &str) -> Result<(), &'static str> {
 let path = cookie_cache_path(cache_dir, endpoint);
 if let Some(parent) = path.parent() {
  std::fs::create_dir_all(parent).map_err(|_| "DSH_CREDENTIAL_WRITE_FAILED")?;
 }
 let tmp = path.with_extension(format!("tmp-{}", crate::now_millis()));
 let payload = json!({
  "endpoint": endpoint.trim(),
  "cookie": cookie.trim(),
  "updated_at": crate::now_millis(),
 });
 std::fs::write(&tmp, payload.to_string().as_bytes()).map_err(|_| "DSH_CREDENTIAL_WRITE_FAILED")?;
 std::fs::rename(&tmp, &path).map_err(|_| "DSH_CREDENTIAL_WRITE_FAILED")?;
 Ok(())
}

/// Deterministically extract the latest startup token from a bounded tail of a controlled DSH log.
/// Never scans unbounded files or guesses arbitrary long strings without an explicit token marker.
pub fn extract_startup_token_from_log_tail(log_path: &std::path::Path, max_bytes: u64) -> Result<String, &'static str> {
 use std::io::{Seek, SeekFrom};
 let mut file = std::fs::File::open(log_path).map_err(|_| "DSH_LOG_UNAVAILABLE")?;
 let len = file.metadata().map_err(|_| "DSH_LOG_UNAVAILABLE")?.len();
 let limit = max_bytes.clamp(1024, 256 * 1024);
 let start = len.saturating_sub(limit);
 file.seek(SeekFrom::Start(start)).map_err(|_| "DSH_LOG_UNAVAILABLE")?;
 let mut buf = Vec::with_capacity((len - start) as usize);
 file.take(limit).read_to_end(&mut buf).map_err(|_| "DSH_LOG_UNAVAILABLE")?;
 let tail = String::from_utf8_lossy(&buf);
 for line in tail.lines().rev() {
  if let Some(tok) = parse_token_from_log_line(line) {
   return Ok(tok);
  }
 }
 Err("DSH_STARTUP_TOKEN_NOT_FOUND")
}

fn parse_token_from_log_line(line: &str) -> Option<String> {
 for marker in ["?token=", "&token=", "startup_token=", "startup token:"] {
  if let Some(idx) = line.find(marker) {
   let rest = line[idx + marker.len()..].trim_start();
   let candidate: String = rest
    .chars()
    .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
    .collect();
   if (16..=256).contains(&candidate.len()) {
    return Some(candidate);
   }
  }
 }
 None
}

#[cfg(test)]
mod auth_recovery_tests {
 use super::*;
 #[test]
 fn extracts_latest_startup_token_from_bounded_tail_and_ignores_random_strings() {
  let dir = tempfile::tempdir().unwrap();
  let log = dir.path().join("dsh.log");
  let noise = "a1b2c3d4e5f6g7h8i9j0k1l2m3n4o5p6q7r8s9t0
";
  std::fs::write(&log, format!("{noise}Listening on https://127.0.0.1:4433/?token=first_token_1234567890
{noise}Restarted: https://127.0.0.1:4433/?token=second_token_abcdef123456
{noise}")).unwrap();
  let tok = extract_startup_token_from_log_tail(&log, 4096).unwrap();
  assert_eq!(tok, "second_token_abcdef123456");

  let log_no_marker = dir.path().join("noise.log");
  std::fs::write(&log_no_marker, noise.repeat(20)).unwrap();
  assert_eq!(extract_startup_token_from_log_tail(&log_no_marker, 4096).unwrap_err(), "DSH_STARTUP_TOKEN_NOT_FOUND");
 }

 #[test]
 fn atomic_cookie_cache_isolated_by_endpoint() {
  let dir = tempfile::tempdir().unwrap();
  save_cached_cookie_atomic(dir.path(), "https://node1.example.com/", "dsh-auth-1=cookie_value_one").unwrap();
  assert_eq!(
   load_cached_cookie(dir.path(), "https://node1.example.com/").as_deref(),
   Some("dsh-auth-1=cookie_value_one")
  );
  assert_eq!(load_cached_cookie(dir.path(), "https://node2.example.com/"), None);
 }
}

#[cfg(test)] mod node_endpoint_policy_tests {
 use super::*;
 #[test] fn loopback_http_only_remote_tls_and_no_embedded_secrets() {
  for raw in ["http://127.0.0.1:3080", "http://[::1]:3080", "https://node.example"] {assert!(trusted_endpoint(&reqwest::Url::parse(raw).unwrap()));}
  for raw in ["http://localhost:3080", "http://node.example", "http://192.168.1.2", "https://u:p@node.example", "https://node.example/?token=a", "https://node.example/path"] {assert!(!trusted_endpoint(&reqwest::Url::parse(raw).unwrap()));}
 }

 #[test] fn normalize_and_cache_short_circuits_permission_preset_sync() {
  assert_eq!(normalize_dsh_permission_mode("full_auto"), Some(("full_auto", "danger-full-access")));
  assert_eq!(normalize_dsh_permission_mode("danger-full-access"), Some(("full_auto", "danger-full-access")));
  assert_eq!(normalize_dsh_permission_mode("workspace_auto"), Some(("workspace_auto", "workspace-write")));
  assert_eq!(normalize_dsh_permission_mode("workspace-write"), Some(("workspace_auto", "workspace-write")));
  assert_eq!(normalize_dsh_permission_mode("read_only"), Some(("read_only", "read-only")));
  assert_eq!(normalize_dsh_permission_mode("invalid-mode"), None);

  let client = DshClient {
   base: reqwest::Url::parse("https://example.invalid/").unwrap(),
   cookie: String::new(),
   http: reqwest::blocking::Client::new(),
   scope: format!("test-perm-cache-{}", crate::now_millis()),
  };
  let addr = SessionAddress {
   connection_id: "node".into(),
   session_id: "session-00000000-0000-4000-8000-000000000099".into(),
  };
  remember_synced_dsh_permission(&client.scope, &addr.session_id, "full_auto");
  assert_eq!(client.ensure_permission_preset(addr.clone(), "full_auto"), Ok(()));
  assert_eq!(
   client.ensure_permission_preset(
    SessionAddress { connection_id: "node".into(), session_id: "codex:12345678".into() },
    "invalid",
   ),
   Ok(())
  );
  assert_eq!(client.ensure_permission_preset(addr, "unknown"), Err("DSH_PERMISSION_MODE_INVALID"));
 }
}

fn sanitize_attachment_name(raw: &str) -> String {
 let base = raw.rsplit(['/', '\\']).next().unwrap_or("attachment.bin");
 let cleaned: String = base
  .chars()
  .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' })
  .collect();
 let trimmed = cleaned.trim_matches('.');
 if trimmed.is_empty() { "attachment.bin".to_owned() } else { trimmed.to_owned() }
}

fn find_remote_ssh_target_for_connection(data_dir: &std::path::Path, connection: &str) -> Option<(String, Option<String>, Option<String>)> {
 if let Ok(grants) = crate::claude_harness::load_grants(data_dir) {
  for g in grants {
   if g.connection_id == connection {
    if let Some(ref ssh) = g.remote_ssh_target {
     if !ssh.trim().is_empty() {
      return Some((ssh.clone(), g.remote_cwd.clone(), Some(g.cwd.clone())));
     }
    }
   }
  }
 }
 let p = data_dir.join("device_harnesses.json");
 if let Ok(raw) = std::fs::read(&p) {
  if let Ok(list) = serde_json::from_slice::<Vec<Value>>(&raw) {
   for item in list {
    let cid = item.get("connectionId").or_else(|| item.get("connection_id")).and_then(Value::as_str);
    if cid == Some(connection) {
     let ssh = item.get("sshTarget").or_else(|| item.get("ssh_target")).and_then(Value::as_str).unwrap_or("");
     if !matches!(ssh, "" | "local" | "self" | "localhost" | "127.0.0.1") {
      return Some((ssh.to_owned(), None, None));
     }
    }
   }
  }
 }
 None
}

pub const MAX_STAGED_ATTACHMENT_BYTES: usize = 50 * 1024 * 1024;
pub const MAX_ATTACHMENT_CHUNK_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_ATTACHMENT_CHUNKS: u64 = 1024;
const ATTACHMENT_STAGING_TTL_MS: i64 = 24 * 60 * 60 * 1000;

fn sanitize_upload_id(raw: &str) -> Result<String, &'static str> {
 let trimmed = raw.trim();
 if trimmed.len() < 8
  || trimmed.len() > 96
  || !trimmed
   .chars()
   .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
 {
  return Err("ATTACHMENT_UPLOAD_ID_INVALID");
 }
 Ok(trimmed.to_owned())
}

fn sweep_expired_attachment_staging(staging_root: &std::path::Path, now_ms: i64) {
 let Ok(entries) = std::fs::read_dir(staging_root) else {
  return;
 };
 for entry in entries.flatten() {
  let path = entry.path();
  if !path.is_dir() {
   continue;
  }
  let meta_path = path.join("meta.json");
  let expired = std::fs::read_to_string(&meta_path)
   .ok()
   .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
   .and_then(|v| v.get("created_at_ms").and_then(Value::as_i64))
   .is_some_and(|created| now_ms.saturating_sub(created) > ATTACHMENT_STAGING_TTL_MS);
  let old_dir = !meta_path.exists()
   && std::fs::metadata(&path)
    .and_then(|m| m.modified())
    .ok()
    .and_then(|t| t.elapsed().ok())
    .is_some_and(|e| e.as_secs() > 24 * 3600);
  if expired || old_dir {
   let _ = std::fs::remove_dir_all(&path);
  }
 }
}

pub fn stage_attachment_chunk(data_dir: &std::path::Path, args: &Value) -> Result<Value, &'static str> {
 use base64::Engine;
 let upload_id = sanitize_upload_id(
  args.get("uploadId").and_then(Value::as_str).ok_or("ATTACHMENT_UPLOAD_ID_INVALID")?,
 )?;
 let chunk_index = args.get("chunkIndex").and_then(Value::as_u64).ok_or("ATTACHMENT_CHUNK_INVALID")?;
 let total_chunks = args.get("totalChunks").and_then(Value::as_u64).ok_or("ATTACHMENT_CHUNK_INVALID")?;
 let total_size = args.get("totalSize").and_then(Value::as_u64).unwrap_or(0);
 if total_chunks == 0 || total_chunks > MAX_ATTACHMENT_CHUNKS || chunk_index >= total_chunks {
  return Err("ATTACHMENT_CHUNK_INVALID");
 }
 if total_size as usize > MAX_STAGED_ATTACHMENT_BYTES {
  return Err("ATTACHMENT_TOO_LARGE");
 }
 let b64 = args
  .get("dataBase64")
  .and_then(Value::as_str)
  .map(str::trim)
  .filter(|s| !s.is_empty())
  .ok_or("ATTACHMENT_CHUNK_EMPTY")?;
 let bytes = base64::engine::general_purpose::STANDARD
  .decode(b64)
  .map_err(|_| "ATTACHMENT_CHUNK_INVALID")?;
 if bytes.is_empty() || bytes.len() > MAX_ATTACHMENT_CHUNK_BYTES {
  return Err("ATTACHMENT_CHUNK_TOO_LARGE");
 }
 let dir = data_dir.join("attachment_staging").join(&upload_id);
 std::fs::create_dir_all(&dir).map_err(|_| "ATTACHMENT_STAGE_IO")?;
 let part_path = dir.join(format!("part.{chunk_index}"));
 std::fs::write(&part_path, &bytes).map_err(|_| "ATTACHMENT_STAGE_IO")?;
 Ok(json!({
  "ok": true,
  "upload_id": upload_id,
  "chunk_index": chunk_index,
  "bytes": bytes.len()
 }))
}

pub fn finalize_attachment_staging(
 data_dir: &std::path::Path,
 args: &Value,
 now_ms: i64,
) -> Result<Value, &'static str> {
 use sha2::{Digest, Sha256};
 let upload_id = sanitize_upload_id(
  args.get("uploadId").and_then(Value::as_str).ok_or("ATTACHMENT_UPLOAD_ID_INVALID")?,
 )?;
 let total_chunks = args.get("totalChunks").and_then(Value::as_u64).ok_or("ATTACHMENT_CHUNK_INVALID")?;
 if total_chunks == 0 || total_chunks > MAX_ATTACHMENT_CHUNKS {
  return Err("ATTACHMENT_CHUNK_INVALID");
 }
 let raw_name = args.get("name").and_then(Value::as_str).unwrap_or("attachment.bin");
 let safe_name = sanitize_attachment_name(raw_name);
 let staging_root = data_dir.join("attachment_staging");
 let dir = staging_root.join(&upload_id);
 if !dir.is_dir() {
  return Err("ATTACHMENT_NOT_FOUND");
 }
 let staged_path = dir.join("staged.bin");
 let meta_path = dir.join("meta.json");
 if staged_path.is_file() && meta_path.is_file() {
  if let Ok(raw_meta) = std::fs::read_to_string(&meta_path) {
   if let Ok(meta_val) = serde_json::from_str::<Value>(&raw_meta) {
    let existing_sha = meta_val.get("sha256").and_then(Value::as_str).unwrap_or("");
    if let Some(expected) = args
     .get("expectedSha256")
     .and_then(Value::as_str)
     .map(str::trim)
     .filter(|s| !s.is_empty())
    {
     if !expected.eq_ignore_ascii_case(existing_sha) {
      return Err("ATTACHMENT_CHECKSUM_MISMATCH");
     }
    }
    if !existing_sha.is_empty() {
     return Ok(json!({
      "ok": true,
      "upload_id": upload_id,
      "name": meta_val.get("name").and_then(Value::as_str).unwrap_or(&safe_name),
      "size": meta_val.get("size").and_then(Value::as_u64).unwrap_or(0),
      "sha256": existing_sha
     }));
    }
   }
  }
 }
 let mut combined = Vec::new();
 for idx in 0..total_chunks {
  let part_path = dir.join(format!("part.{idx}"));
  let part = std::fs::read(&part_path).map_err(|_| "ATTACHMENT_CHUNK_MISSING")?;
  if combined.len().saturating_add(part.len()) > MAX_STAGED_ATTACHMENT_BYTES {
   return Err("ATTACHMENT_TOO_LARGE");
  }
  combined.extend_from_slice(&part);
 }
 if combined.is_empty() {
  return Err("ATTACHMENT_CHUNK_EMPTY");
 }
 let sha256_hex = format!("{:x}", Sha256::digest(&combined));
 if let Some(expected) = args
  .get("expectedSha256")
  .and_then(Value::as_str)
  .map(str::trim)
  .filter(|s| !s.is_empty())
 {
  if !expected.eq_ignore_ascii_case(&sha256_hex) {
   return Err("ATTACHMENT_CHECKSUM_MISMATCH");
  }
 }
 let staged_path = dir.join("staged.bin");
 std::fs::write(&staged_path, &combined).map_err(|_| "ATTACHMENT_STAGE_IO")?;
 #[cfg(unix)]
 {
  use std::os::unix::fs::PermissionsExt;
  let _ = std::fs::set_permissions(&staged_path, std::fs::Permissions::from_mode(0o600));
 }
 let meta = json!({
  "upload_id": upload_id,
  "name": safe_name,
  "type": args.get("type").and_then(Value::as_str).unwrap_or("application/octet-stream"),
  "size": combined.len(),
  "sha256": sha256_hex,
  "created_at_ms": now_ms,
 });
 let _ = std::fs::write(dir.join("meta.json"), meta.to_string());
 for idx in 0..total_chunks {
  let _ = std::fs::remove_file(dir.join(format!("part.{idx}")));
 }
 sweep_expired_attachment_staging(&staging_root, now_ms);
 Ok(json!({
  "ok": true,
  "upload_id": upload_id,
  "name": safe_name,
  "size": combined.len(),
  "sha256": sha256_hex
 }))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttachmentDeliveryStatus { Delivered, LocalFallback, Failed }

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentReceipt {
 pub name: String,
 pub status: AttachmentDeliveryStatus,
 pub delivered_path: Option<String>,
 pub target_path: String,
 pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentStagingReport {
 pub text: String,
 pub receipts: Vec<AttachmentReceipt>,
}

fn write_attachment(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
 std::fs::create_dir_all(path.parent().unwrap())?;
 let mut options = std::fs::OpenOptions::new();
 #[cfg(unix)]
 {
  use std::os::unix::fs::OpenOptionsExt;
  options.mode(0o600);
 }
 let mut file = options.create(true).write(true).truncate(true).open(path)?;
 #[cfg(unix)]
 {
  use std::os::unix::fs::PermissionsExt;
  file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
 }
 file.write_all(bytes)?;
 file.flush()
}

fn transfer_attachment(command: &mut std::process::Command, bytes: Vec<u8>, timeout: Duration) -> Result<(), &'static str> {
 use std::process::Stdio;
 let mut child = command.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null())
  .spawn().map_err(|_| "SSH_SPAWN_FAILED")?;
 let start = Instant::now();
 let input = child.stdin.take();
 let writer = std::thread::spawn(move || {
  let Some(mut stdin) = input else { return false };
  let success = stdin.write_all(&bytes).and_then(|()| stdin.flush()).is_ok();
  drop(stdin);
  success
 });
 let mut writer = Some(writer);
 let reason = loop {
  if writer.as_ref().is_some_and(|handle| handle.is_finished()) {
   if !writer.take().unwrap().join().unwrap_or(false) {
    break "SSH_STDIN_WRITE_FAILED";
   }
  }
  if writer.is_none() {
   match child.try_wait() {
    Ok(Some(status)) if status.success() => return Ok(()),
    Ok(Some(_)) => return Err("SSH_TRANSFER_FAILED"),
    Ok(None) => (),
    Err(_) => break "SSH_WAIT_FAILED",
   }
  }
  let remaining = timeout.saturating_sub(start.elapsed());
  if remaining.is_zero() { break "SSH_TRANSFER_TIMEOUT"; }
  std::thread::sleep(remaining.min(Duration::from_millis(10)));
 };
 let _ = child.kill();
 let _ = child.wait();
 Err(reason)
}

fn ssh_attachment(ssh_bin: &str, ssh_timeout: Duration, host: &str, dir: &str, path: &str, bytes: &[u8]) -> Result<(), &'static str> {
 let quoted_dir = dir.replace('\'', "'\\''");
 let quoted_file = path.replace('\'', "'\\''");
 let remote_cmd = format!("umask 077; mkdir -p '{quoted_dir}' && touch '{quoted_file}' && chmod 600 '{quoted_file}' && cat > '{quoted_file}'");
 let mut command = std::process::Command::new(ssh_bin);
 command.args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=6", "--", host, &remote_cmd]);
 transfer_attachment(&mut command, bytes.to_vec(), ssh_timeout)
}

pub fn stage_attachments_for_prompt(
 data_dir: &std::path::Path,
 connection: &str,
 session: &str,
 workspace_hint: Option<&str>,
 text: &str,
 attachments: Option<&Value>,
) -> String {
 stage_attachments_with_receipts(data_dir, connection, session, workspace_hint, text, attachments).text
}

pub fn stage_attachments_with_receipts(
 data_dir: &std::path::Path,
 connection: &str,
 session: &str,
 workspace_hint: Option<&str>,
 text: &str,
 attachments: Option<&Value>,
) -> AttachmentStagingReport {
 let Some(arr) = attachments.and_then(Value::as_array).filter(|items| !items.is_empty()) else {
  return AttachmentStagingReport { text: text.to_owned(), receipts: Vec::new() };
 };
 let grant_opt = crate::claude_harness::find_grant(data_dir, connection, session).ok().flatten();
 let conn_ssh = find_remote_ssh_target_for_connection(data_dir, connection);
 let ssh_target = grant_opt
  .as_ref()
  .and_then(|g| g.remote_ssh_target.clone())
  .or_else(|| conn_ssh.as_ref().map(|(s, _, _)| s.clone()));
 let workspace = workspace_hint
  .filter(|s| !s.trim().is_empty())
  .map(str::to_owned)
  .or_else(|| grant_opt.as_ref().and_then(|g| g.remote_cwd.clone().or_else(|| Some(g.cwd.clone()))))
  .unwrap_or_else(|| "/tmp/bob_attachments".to_owned());

 stage_resolved_attachments(data_dir, &workspace, ssh_target.as_deref(), text, arr, |host, dir, path, bytes| {
  ssh_attachment("ssh", Duration::from_secs(30), host, dir, path, bytes)
 })
}

fn attachment_bytes(data_dir: &std::path::Path, item: &Value) -> Option<Vec<u8>> {
 use base64::Engine;
 if let Some(uid) = item.get("uploadId").and_then(Value::as_str).filter(|uid| !uid.trim().is_empty()) {
  let staged_path = data_dir.join("attachment_staging").join(sanitize_upload_id(uid).ok()?).join("staged.bin");
  let bytes = std::fs::read(staged_path).ok()?;
  return (!bytes.is_empty() && bytes.len() <= MAX_STAGED_ATTACHMENT_BYTES).then_some(bytes);
 }
 let encoded = item.get("base64")?.as_str()?;
 let bytes = base64::engine::general_purpose::STANDARD.decode(encoded.trim()).ok()?;
 (!bytes.is_empty() && bytes.len() <= 10 * 1024 * 1024).then_some(bytes)
}

fn stage_resolved_attachments(
 data_dir: &std::path::Path, workspace: &str, ssh_target: Option<&str>, text: &str, arr: &[Value],
 transfer: impl Fn(&str, &str, &str, &[u8]) -> Result<(), &'static str>,
) -> AttachmentStagingReport {
 let mut updated = text.to_owned();
 let mut receipts = Vec::new();
 for item in arr.iter().take(8) {
  let Some(raw_name) = item.get("name").and_then(Value::as_str) else { continue };
  let safe_name = sanitize_attachment_name(raw_name);
  let target_dir = format!("{}/.bob_attachments", workspace.trim_end_matches(['/', '\\']));
  let target_file = format!("{target_dir}/{safe_name}");
  let bytes = attachment_bytes(data_dir, item);
  let result = match (&bytes, ssh_target) {
   (None, _) => Err("ATTACHMENT_SOURCE_UNAVAILABLE"),
   (Some(bytes), Some(host)) => transfer(host, &target_dir, &target_file, bytes),
   (Some(bytes), None) => write_attachment(std::path::Path::new(&target_file), bytes).map_err(|_| "LOCAL_WRITE_FAILED"),
  };
  let mut receipt = AttachmentReceipt {
   name: raw_name.to_owned(), target_path: target_file.clone(), status: AttachmentDeliveryStatus::Failed,
   delivered_path: None, error: result.err().map(str::to_owned),
  };
  let new_marker = match result {
   Ok(()) => {
    receipt.status = AttachmentDeliveryStatus::Delivered;
    receipt.delivered_path = Some(target_file.clone());
    format!("[Attachment: {raw_name} -> {target_file}]")
   }
   Err(err) => {
    let fallback = data_dir.join("bob_attachments").join(&safe_name);
    if bytes.as_ref().is_some_and(|bytes| write_attachment(&fallback, bytes).is_ok()) {
     let path = fallback.to_string_lossy();
     receipt.status = AttachmentDeliveryStatus::LocalFallback;
     receipt.delivered_path = Some(path.to_string());
     format!("[Attachment: {raw_name} (delivery=local_fallback -> {path}; target_unavailable={target_file}; error={err})]")
    } else {
     format!("[Attachment: {raw_name} (delivery=failed; target_unavailable={target_file}; error={err})]")
    }
   }
  };
  receipts.push(receipt);
  let size = item.get("size").and_then(Value::as_u64).unwrap_or_else(|| bytes.as_ref().map_or(0, |bytes| bytes.len() as u64));
  let old_marker_sized = format!("[Attachment: {raw_name} ({size} bytes)]");
  let old_marker_plain = format!("[Attachment: {raw_name}]");
  if updated.contains(&old_marker_sized) {
   updated = updated.replace(&old_marker_sized, &new_marker);
  } else if updated.contains(&old_marker_plain) {
   updated = updated.replace(&old_marker_plain, &new_marker);
  } else {
   let prefix = format!("[Attachment: {raw_name}");
   if let Some(start_idx) = updated.find(&prefix) {
    if let Some(end_offset) = updated[start_idx..].find(']') {
     let full_marker = updated[start_idx..start_idx + end_offset + 1].to_owned();
     updated = updated.replace(&full_marker, &new_marker);
    } else {
     updated = format!("{updated}\n\n{new_marker}");
    }
   } else {
    updated = format!("{updated}\n\n{new_marker}");
   }
  }
 }
 AttachmentStagingReport { text: updated, receipts }
}

#[cfg(test)]
mod attachment_stage_tests {
 use super::*;
 use base64::Engine;
 use serde_json::json;

 fn remote_report(root: &std::path::Path, error: &'static str) -> AttachmentStagingReport {
  stage_resolved_attachments(root, root.to_str().unwrap(), Some("remote"), "[Attachment: a.txt]",
   &[json!({"name":"a.txt", "base64":"YWJj"})], |_, _, _, _| Err(error))
 }

 #[test]
 fn remote_failure_reports_only_the_actual_fallback() {
  let temp = tempfile::tempdir().unwrap();
  let report = remote_report(temp.path(), "SSH_TRANSFER_FAILED");
  let receipt = &report.receipts[0];
  assert_eq!(receipt.status, AttachmentDeliveryStatus::LocalFallback);
  let path = receipt.delivered_path.as_ref().unwrap();
  assert_eq!(std::fs::read(path).unwrap(), b"abc");
  assert!(report.text.contains(&format!("delivery=local_fallback -> {path}")));
  assert!(!report.text.contains(&format!("-> {}", receipt.target_path)));
 }

 #[test]
 fn blocked_ssh_stdin_times_out_and_reaps_child() {
  if std::env::var_os("BOB_TEST_BLOCK_STDIN").is_some() {
   std::thread::sleep(Duration::from_secs(15));
   return;
  }
  let mut command = std::process::Command::new(std::env::current_exe().unwrap());
  command.arg("blocked_ssh_stdin_times_out_and_reaps_child").env("BOB_TEST_BLOCK_STDIN", "1");
  let start = Instant::now();
  let error = transfer_attachment(&mut command, vec![0; 2 * 1024 * 1024], Duration::from_millis(150)).unwrap_err();
  assert_eq!(error, "SSH_TRANSFER_TIMEOUT");
  assert!(start.elapsed() < Duration::from_secs(5));
  let temp = tempfile::tempdir().unwrap();
  assert!(remote_report(temp.path(), error).text.contains("error=SSH_TRANSFER_TIMEOUT"));
 }

 #[test]
 fn failed_fallback_has_no_delivered_path() {
  let temp = tempfile::tempdir().unwrap();
  std::fs::write(temp.path().join("bob_attachments"), b"blocked").unwrap();
  let report = remote_report(temp.path(), "SSH_STDIN_WRITE_FAILED");
  assert_eq!(report.receipts[0].status, AttachmentDeliveryStatus::Failed);
  assert_eq!(report.receipts[0].delivered_path, None);
  assert!(report.text.contains("delivery=failed;"));
  assert!(!report.text.contains("->"));
 }

 #[test]
 fn stages_attachment_bytes_into_session_workspace_and_rewrites_marker() {
  let tmp = std::env::temp_dir().join(format!("bob_att_test_{}", std::process::id()));
  let _ = std::fs::remove_dir_all(&tmp);
  let ws_dir = tmp.join("ws");
  std::fs::create_dir_all(&ws_dir).unwrap();
  let ws_str = ws_dir.to_string_lossy().to_string();
  let png_b64 = base64::engine::general_purpose::STANDARD.encode(b"\x89PNG");
  let attachments = json!([
   {
    "name": "1.png",
    "size": 4,
    "mime": "image/png",
    "base64": png_b64
   }
  ]);
  let raw_prompt = "请参考这张图\n\n[Attachment: 1.png (4 bytes)]";
  let staged = stage_attachments_for_prompt(
   &tmp,
   "local",
   "sess-1",
   Some(&ws_str),
   raw_prompt,
   Some(&attachments),
  );
  let expected_path = format!("{}/.bob_attachments/1.png", ws_str.trim_end_matches('/'));
  assert!(staged.contains(&format!("[Attachment: 1.png -> {expected_path}]")));
  let written = std::fs::read(ws_dir.join(".bob_attachments").join("1.png")).unwrap();
  assert_eq!(written, b"\x89PNG");
  let _ = std::fs::remove_dir_all(&tmp);
 }

 #[test]
 fn stages_attachment_rewrites_prefix_even_if_size_differs() {
  let tmp = std::env::temp_dir().join(format!("bob_att_test_prefix_{}", std::process::id()));
  let _ = std::fs::remove_dir_all(&tmp);
  let ws_dir = tmp.join("ws");
  std::fs::create_dir_all(&ws_dir).unwrap();
  let ws_str = ws_dir.to_string_lossy().to_string();
  let png_b64 = base64::engine::general_purpose::STANDARD.encode(b"DESIGN_MOCKUP_BYTES");
  let attachments = json!([
   {
    "name": "design.png",
    "size": 99999,
    "mime": "image/png",
    "base64": png_b64
   }
  ]);
  let raw_prompt = "请参考设计图：[Attachment: design.png (12345 bytes)] 然后修改。";
  let staged = stage_attachments_for_prompt(
   &tmp,
   "local",
   "sess-2",
   Some(&ws_str),
   raw_prompt,
   Some(&attachments),
  );
  let expected_path = format!("{}/.bob_attachments/design.png", ws_str.trim_end_matches('/'));
  assert!(staged.contains(&format!("[Attachment: design.png -> {expected_path}]")));
  assert!(!staged.contains("12345 bytes"));
  let written = std::fs::read(ws_dir.join(".bob_attachments").join("design.png")).unwrap();
  assert_eq!(written, b"DESIGN_MOCKUP_BYTES");
  let _ = std::fs::remove_dir_all(&tmp);
 }

 fn _noop() {
 }
}

#[cfg(test)] mod preview_context_resolution_tests {
 use super::*;
 fn entry(text:&str,base:&str)->PreviewReference {PreviewReference{scope:"scope".into(),session:"session".into(),root:"/work".into(),text:text.into(),contexts:vec![(text.into(),base.into(),1)],at:Instant::now()}}
 #[test] fn real_link_is_not_rebound_by_later_prose() {
  let mut cache=PreviewReferences::default();cache.entries.push_back(entry("[Doc](docs/A.md)","project"));cache.entries.push_back(entry("Updated `docs/A.md`","!ambiguous"));
  assert_eq!(cache.resolved_path("scope","session","docs/A.md").unwrap(),"project/docs/A.md");
 }
 #[test] fn conflicting_actual_links_and_scopes_are_not_guessed() {
  let mut cache=PreviewReferences::default();cache.entries.push_back(entry("[Doc](README.md)","a"));cache.entries.push_back(entry("[Doc](README.md)","b"));
  assert_eq!(cache.resolved_path("scope","session","README.md"),Err("DSH_FILE_CONTEXT_AMBIGUOUS"));
  assert_eq!(cache.root("other","session","README.md"),None);
 }
}

#[cfg(test)] mod message_preview_tests {
 use super::*;
 #[test] fn identical_names_in_different_replies_are_isolated() {
  let mut cache=PreviewReferences::default();
  for (seq,base) in [(10,"a"),(20,"b")] {
   cache.entries.push_back(PreviewReference{scope:"s".into(),session:"session".into(),root:"/work".into(),text:"[Read](README.md)".into(),contexts:vec![("[Read](README.md)".into(),base.into(),seq)],at:Instant::now()});
  }
  assert_eq!(cache.resolved_message_path("s","session","README.md",Some(10)),Ok("a/README.md".into()));
  assert_eq!(cache.resolved_message_path("s","session","README.md",Some(20)),Ok("b/README.md".into()));
  assert_eq!(cache.resolved_message_path("s","session","README.md",Some(30)),Err("DSH_FILE_NOT_REFERENCED"));
  assert_eq!(cache.resolved_message_path("other","session","README.md",Some(10)),Err("DSH_FILE_NOT_REFERENCED"));
  assert_eq!(cache.resolved_message_path("s","other","README.md",Some(10)),Err("DSH_FILE_NOT_REFERENCED"));
 }
}

#[cfg(test)]
mod question_answer_tests {
 use super::*;

 #[test]
 fn answer_question_rejects_invalid_inputs_before_network() {
  let client = DshClient::from_cookie("https://example.invalid/", "dsh-auth-1=ok").unwrap();
  assert_eq!(
   client.answer_question(SessionAddress { connection_id: "c".into(), session_id: "codex:123".into() }, "call-1", &json!([{"id":"q1","selected":["A"]}])),
   Err("DSH_SESSION_REQUIRED")
  );
  let addr = SessionAddress { connection_id: "c".into(), session_id: "session-1".into() };
  assert_eq!(client.answer_question(addr.clone(), "", &json!([{"id":"q1","selected":["A"]}])), Err("DSH_QUESTION_INVALID"));
  assert_eq!(client.answer_question(addr.clone(), "call-1", &json!([])), Err("DSH_QUESTION_INVALID"));
  assert_eq!(
   client.answer_question(addr.clone(), "call-1", &json!([{"id":"q1","selected":["A"]},{"id":"q1","selected":["B"]}])),
   Err("DSH_QUESTION_INVALID")
  );
  assert_eq!(
   client.answer_question(addr, "call-1", &json!([{"id":"q1","selected":[],"custom":"   "}])),
   Err("DSH_QUESTION_INVALID")
  );
 }

 fn read_http_post(mut stream: TcpStream) -> (String, Value, TcpStream) {
  use std::io::BufRead;
  let cloned = stream.try_clone().unwrap();
  let mut reader = std::io::BufReader::new(cloned);
  let mut req_line = String::new();
  reader.read_line(&mut req_line).unwrap();
  let path = req_line.split_whitespace().nth(1).unwrap_or("").to_owned();
  let mut content_length = 0usize;
  loop {
   let mut line = String::new();
   reader.read_line(&mut line).unwrap();
   if line == "\r\n" || line == "\n" || line.is_empty() {
    break;
   }
   if let Some((k, v)) = line.split_once(':') {
    if k.trim().eq_ignore_ascii_case("content-length") {
     content_length = v.trim().parse().unwrap_or(0);
    }
   }
  }
  let mut body = vec![0u8; content_length];
  reader.read_exact(&mut body).unwrap();
  let parsed: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
  let _ = &mut stream;
  (path, parsed, reader.into_inner())
 }

 fn write_http_json(stream: &mut TcpStream, body: &Value) {
  let bytes = body.to_string();
  let resp = format!(
   "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
   bytes.len(),
   bytes
  );
  stream.write_all(resp.as_bytes()).unwrap();
  let _ = stream.flush();
 }

 #[test]
 fn answer_question_handles_continued_and_open_waterfall_over_loopback() {
  let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
  let addr = listener.local_addr().unwrap();
  let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(String, Value)>::new()));
  let seen_srv = seen.clone();

  let handle = std::thread::spawn(move || {
   let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
   let mut ws_holder = None;
   for stream in listener.incoming().flatten() {
    let mut head = [0u8; 24];
    let n = stream.peek(&mut head).unwrap_or(0);
    let prefix = std::str::from_utf8(&head[..n]).unwrap_or("");
    if prefix.starts_with("GET /api/remote.mux") {
     let mut ws = tungstenite::accept(stream).unwrap();
     let open_msg = match ws.read().unwrap() {
      Message::Text(t) => serde_json::from_str::<Value>(&t).unwrap(),
      other => panic!("unexpected ws frame: {other:?}"),
     };
     let stream_id = open_msg["streamId"].as_str().unwrap().to_owned();
     ws.send(Message::Text(json!({"type":"item","streamId":stream_id,"value":{"type":"ready","clientId":"cli-1","host":{"home":"/tmp"}}}).to_string().into())).unwrap();
     ws.send(Message::Text(json!({
      "type":"item",
      "streamId":stream_id,
      "value":{
       "type":"waterfall",
       "event":"user-questions/request",
       "eventId":"evt-1",
       "agentId":"session-1",
       "request":{
        "questions":[{"id":"q1","question":"Pick?"}],
        "wait":{"callId":"call-open","timed":true}
       }
      }
     }).to_string().into())).unwrap();
     ws_holder = Some(ws);
     continue;
    }
    let (path, body, mut s) = read_http_post(stream);
    seen_srv.lock().unwrap().push((path.clone(), body.clone()));
    let rpc_id = body["rpcId"].as_str().unwrap_or("");
    let args = &body["payload"]["args"];
    if path == "/api/userQuestions/answer" {
     assert_eq!(args["agentId"], "session-1");
     if args["callId"] == "call-continued" {
      assert!(args["answer"]["answers"][0].as_object().unwrap().get("custom").is_none());
      write_http_json(&mut s, &json!({"type":"server-response","rpcId":rpc_id,"result":{"ok":true,"value":true}}));
     } else {
      write_http_json(&mut s, &json!({"type":"server-response","rpcId":rpc_id,"result":{"ok":true,"value":false}}));
     }
    } else if path == "/api/$events/result" {
     assert_eq!(args["clientId"], "cli-1");
     assert_eq!(args["eventId"], "evt-1");
     assert_eq!(args["outcome"]["kind"], "result");
     assert_eq!(args["outcome"]["value"]["answers"][0]["custom"], "Do it cleanly");
     write_http_json(&mut s, &json!({"type":"server-response","rpcId":rpc_id,"result":{"ok":true}}));
     let _ = done_tx.send(());
     break;
    }
   }
   let _ = done_rx.try_recv();
   drop(ws_holder);
  });

  let client = DshClient::from_cookie(&format!("http://127.0.0.1:{}/", addr.port()), "dsh-auth-1=test").unwrap();
  let session_addr = SessionAddress { connection_id: "c1".into(), session_id: "session-1".into() };

  let res1 = client.answer_question(
   session_addr.clone(),
   "call-continued",
   &json!([{"id":"q1","selected":["Option A"],"custom":"   "}]),
  ).unwrap();
  assert_eq!(res1["status"], "answered");
  assert_eq!(res1["delivery"], "continued");

  let res2 = client.answer_question(
   session_addr,
   "call-open",
   &json!([{"id":"q1","selected":[],"custom":"Do it cleanly"}]),
  ).unwrap();
  assert_eq!(res2["status"], "answered");
  assert_eq!(res2["delivery"], "open_waterfall");

  handle.join().unwrap();
  let recorded = seen.lock().unwrap();
  assert_eq!(recorded.len(), 3);
 }

 #[test]
 fn permission_preset_mapping_and_commands_execute_wire_contract() {
  assert_eq!(normalize_dsh_permission_mode("read_only"), Some(("read_only", "read-only")));
  assert_eq!(normalize_dsh_permission_mode("workspace-write"), Some(("workspace_auto", "workspace-write")));
  assert_eq!(normalize_dsh_permission_mode("full_auto"), Some(("full_auto", "danger-full-access")));
  assert_eq!(normalize_dsh_permission_mode("danger-full-access"), Some(("full_auto", "danger-full-access")));
  assert_eq!(normalize_dsh_permission_mode("unknown"), None);

  let bad_client = DshClient::from_cookie("http://127.0.0.1:1/", "dsh-auth-1=test").unwrap();
  assert_eq!(
   bad_client.set_permission_preset(
    SessionAddress { connection_id: "c1".into(), session_id: "codex:abc".into() },
    "full_auto",
   ),
   Err("DSH_SESSION_REQUIRED")
  );
  assert_eq!(
   bad_client.set_permission_preset(
    SessionAddress { connection_id: "c1".into(), session_id: "session-1".into() },
    "invalid",
   ),
   Err("DSH_PERMISSION_MODE_INVALID")
  );

  let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
  let addr = listener.local_addr().unwrap();
  let handle = std::thread::spawn(move || {
   let stream = listener.incoming().next().unwrap().unwrap();
   let (path, body, mut s) = read_http_post(stream);
   assert_eq!(path, "/api/commands/execute");
   assert_eq!(body["payload"]["args"]["agentId"], "session-1");
   assert_eq!(body["payload"]["args"]["line"], "/permission danger-full-access");
   assert_eq!(body["payload"]["args"]["submittedAttachments"], json!([]));
   let rpc_id = body["rpcId"].as_str().unwrap_or("");
   write_http_json(&mut s, &json!({
    "type": "server-response",
    "rpcId": rpc_id,
    "result": {
     "ok": true,
     "value": {
      "commandId": "cmd-1",
      "result": { "kind": "success", "text": "preset danger-full-access" }
     }
    }
   }));
  });

  let client = DshClient::from_cookie(&format!("http://127.0.0.1:{}/", addr.port()), "dsh-auth-1=test").unwrap();
  let updated = client.set_permission_preset(
   SessionAddress { connection_id: "c1".into(), session_id: "session-1".into() },
   "full_auto",
  ).unwrap();
  handle.join().unwrap();
  assert_eq!(updated["approval_mode"], "full_auto");
  assert_eq!(updated["permission_preset"], "danger-full-access");
  assert_eq!(updated["command_id"], "cmd-1");
 }

 #[test]
 fn chunked_attachment_staging_and_prompt_resolution() {
  use base64::Engine;
  let tmp = tempfile::tempdir().unwrap();
  let data_dir = tmp.path().join("data");
  let ws_dir = tmp.path().join("ws");
  std::fs::create_dir_all(&data_dir).unwrap();
  std::fs::create_dir_all(&ws_dir).unwrap();

  let part0 = b"hello-part0-";
  let part1 = b"world-part1";
  let mut full = Vec::new();
  full.extend_from_slice(part0);
  full.extend_from_slice(part1);

  let uid = "up_test_chunk_01";
  let r0 = stage_attachment_chunk(&data_dir, &json!({
   "uploadId": uid,
   "chunkIndex": 0,
   "totalChunks": 2,
   "totalSize": full.len(),
   "dataBase64": base64::engine::general_purpose::STANDARD.encode(part0),
  })).unwrap();
  assert_eq!(r0["ok"], true);

  let r1 = stage_attachment_chunk(&data_dir, &json!({
   "uploadId": uid,
   "chunkIndex": 1,
   "totalChunks": 2,
   "totalSize": full.len(),
   "dataBase64": base64::engine::general_purpose::STANDARD.encode(part1),
  })).unwrap();
  assert_eq!(r1["ok"], true);

  let fin = finalize_attachment_staging(&data_dir, &json!({
   "uploadId": uid,
   "totalChunks": 2,
   "name": "big.bin",
   "type": "application/octet-stream",
  }), 1_700_000_000_000i64).unwrap();
  assert_eq!(fin["size"], full.len());

  // Calling finalize a second time after parts were cleaned up must remain idempotent.
  let fin_retry = finalize_attachment_staging(&data_dir, &json!({
   "uploadId": uid,
   "totalChunks": 2,
   "name": "big.bin",
   "type": "application/octet-stream",
   "expectedSha256": fin["sha256"],
  }), 1_700_000_000_500i64).unwrap();
  assert_eq!(fin_retry["ok"], true);
  assert_eq!(fin_retry["sha256"], fin["sha256"]);
  assert_eq!(fin_retry["size"], full.len());

  let attachments = json!([{
   "name": "big.bin",
   "type": "application/octet-stream",
   "size": full.len(),
   "uploadId": uid,
  }]);
  let prompt = stage_attachments_for_prompt(
   &data_dir,
   "local",
   "sess-1",
   Some(ws_dir.to_str().unwrap()),
   "check file",
   Some(&attachments),
  );
  assert!(prompt.contains("big.bin"));
  assert_eq!(std::fs::read(ws_dir.join(".bob_attachments/big.bin")).unwrap(), full);
 }
}
