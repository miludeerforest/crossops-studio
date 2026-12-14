//! ParcelOS protocol. A caller supplies transport; the deployed API only replays stored events.
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::LazyLock;

pub fn carrier(number: &str) -> Option<(&'static str, &'static str)> {
    [
        ("YSQZ", "yashang", "亚商"),
        ("XHNT", "xinghan", "星瀚"),
        ("FC", "fangxing", "方心"),
        ("S", "xingzhong", "星众"),
        ("A", "xingzhong", "星众"),
    ]
    .into_iter()
    .find_map(|(prefix, code, name)| {
        let digits = number.strip_prefix(prefix)?;
        (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())).then_some((code, name))
    })
}

pub fn read_only(code: &str) -> bool {
    code == "yashang"
}
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub time: String,
    pub info: String,
}
fn plain(s: &str) -> String {
    static TAG: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?is)<script\b[^>]*>.*?</script\s*>|<style\b[^>]*>.*?</style\s*>|</?[a-z][^>]*>",
        )
        .unwrap()
    });
    let once = html_escape::decode_html_entities(s);
    let twice = html_escape::decode_html_entities(&once);
    TAG.replace_all(&twice, " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
fn event(v: &Value) -> Option<Event> {
    static DATE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^[0-9]{4}[-/.][0-9]{1,2}[-/.][0-9]{1,2}(?:\s+[0-9]{1,2}:[0-9]{2}(?::[0-9]{2})?)?$",
        )
        .unwrap()
    });
    let field = |names: &[&str]| {
        names
            .iter()
            .find_map(|name| v.get(*name)?.as_str().map(plain).filter(|s| !s.is_empty()))
    };
    let time = field(&["time", "title", "date", "timestamp"])?;
    let info = field(&["info", "content", "description", "desc"])?;
    DATE.is_match(&time).then_some(Event { time, info })
}
pub fn history(value: &Value) -> Vec<Event> {
    fn collect(v: &Value, best: &mut Vec<Event>) {
        match v {
            Value::Array(items) => {
                let events: Vec<_> = items.iter().filter_map(event).collect();
                if events.len() > best.len() {
                    *best = events;
                }
                for item in items {
                    collect(item, best);
                }
            }
            Value::Object(map) => {
                for item in map.values() {
                    collect(item, best);
                }
            }
            _ => {}
        }
    }
    let mut events = vec![];
    collect(value, &mut events);
    events
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    Cooling,
    Blocked,
    Rejected,
    AccountLocked,
    Expired,
    Transport,
    Protocol,
    NotUnique,
    NoHistory,
}

// One persistent guard per carrier; saving credentials must not reset it.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LoginGuard {
    attempts: u8,
    credential_errors: u8,
    next: i64,
    blocked: bool,
    generation: u64,
    pending: bool,
}
impl LoginGuard {
    pub fn errors(&self) -> u8 {
        self.credential_errors
    }
    pub fn stopped(&self) -> bool {
        self.blocked || self.credential_errors >= 2 || (self.attempts >= 10 && !self.pending)
    }
    pub fn interrupted(&self, now: i64) -> bool {
        self.pending && now >= self.next
    }
    pub fn retry_at(&self) -> i64 {
        self.next
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn invalidate(&mut self, now: i64, reason: Failure) {
        match reason {
            Failure::AccountLocked => self.blocked = true,
            Failure::Rejected => self.credential_errors = (self.credential_errors + 1).min(2),
            _ => {}
        }
        self.next = now.saturating_add(60);
    }
    pub fn reserve(&mut self, now: i64) -> Result<u64, Failure> {
        if self.stopped() || self.interrupted(now) || self.attempts >= 10 {
            return Err(Failure::Blocked);
        }
        if now < self.next {
            return Err(Failure::Cooling);
        }
        self.attempts += 1;
        self.next = now.saturating_add(90);
        self.pending = true;
        self.generation += 1;
        Ok(self.generation)
    }
    pub fn finish(
        &mut self,
        generation: u64,
        now: i64,
        reply: Result<Value, Failure>,
    ) -> Result<String, Failure> {
        if !self.pending || self.generation != generation || now >= self.next {
            return Err(Failure::Blocked);
        }
        self.pending = false;
        let token = reply.and_then(success).and_then(|v| {
            v.pointer("/data/token")
                .and_then(Value::as_str)
                .filter(|s| {
                    !s.is_empty() && s.len() <= 8192 && s.bytes().all(|b| b.is_ascii_graphic())
                })
                .map(str::to_owned)
                .ok_or(Failure::Protocol)
        });
        match token {
            Ok(_) => {
                self.attempts = 0;
                self.credential_errors = 0;
                self.next = 0;
            }
            Err(reason) => self.invalidate(now, reason),
        }
        token
    }
}
pub fn success(mut v: Value) -> Result<Value, Failure> {
    if let Some(body) = v
        .get("body")
        .and_then(Value::as_str)
        .filter(|s| s.trim_start().starts_with('{'))
    {
        v = serde_json::from_str(body).map_err(|_| Failure::Protocol)?;
    }
    if v["success"].as_i64() == Some(1) {
        return Ok(v);
    }
    let msg = v["info"]
        .as_str()
        .or_else(|| v["message"].as_str())
        .or_else(|| v["msg"].as_str())
        .unwrap_or_default()
        .to_lowercase();
    if [
        "账号异常",
        "账户异常",
        "锁定",
        "冻结",
        "account locked",
        "account suspended",
    ]
    .iter()
    .any(|w| msg.contains(w))
    {
        return Err(Failure::AccountLocked);
    }
    if [
        "未登录",
        "登录失效",
        "登录过期",
        "会话过期",
        "session expired",
    ]
    .iter()
    .any(|w| msg.contains(w))
    {
        return Err(Failure::Expired);
    }
    if [
        "密码错误",
        "密码不正确",
        "密码有误",
        "密码不对",
        "密码不匹配",
        "账号密码不正确",
        "用户名或密码无效",
        "incorrect username",
        "invalid login credentials",
        "账号错误",
        "用户名错误",
        "账号不存在",
        "用户名不存在",
        "invalid credentials",
        "incorrect password",
        "invalid password",
        "invalid username",
        "wrong password",
    ]
    .iter()
    .any(|w| msg.contains(w))
    {
        return Err(Failure::Rejected);
    }
    Err(Failure::Protocol)
}

pub enum Request<'a> {
    List(&'a str),
    Refresh(&'a str),
    Detail(&'a str),
}
impl Request<'_> {
    pub fn path(&self) -> &'static str {
        match self {
            Self::List(_) => "/rest/tms/wos/shipment/lists",
            Self::Refresh(_) => "/rest/tms/wos/shipment/refresh_tracking",
            Self::Detail(_) => "/rest/tms/wos/shipment/view",
        }
    }
    pub fn parameters(&self) -> Value {
        match self {
            Self::List(number) => {
                json!({"timeLimit":0,"page":1,"pageSize":30,"activeTab":"all","keywords":number,"isActiveTab":"all","scenes":1})
            }
            Self::Refresh(id) => json!({"id":[id]}),
            Self::Detail(id) => json!({"id":id}),
        }
    }
}
// No default transport, URL, credentials or automatic retries.
pub async fn track(
    code: &str,
    number: &str,
    mut send: impl AsyncFnMut(Request<'_>) -> Result<Value, Failure>,
) -> Result<Vec<Event>, Failure> {
    let number = number.trim().to_ascii_uppercase();
    if carrier(&number).is_none_or(|(matched, _)| matched != code) {
        return Err(Failure::Protocol);
    }
    let list = success(send(Request::List(&number)).await?)?;
    let rows = list
        .pointer("/data/components/gridView/table/dataSource")
        .and_then(Value::as_array)
        .ok_or(Failure::Protocol)?;
    let mut exact = rows.iter().filter(|r| {
        r.get("shipment_number")
            .or_else(|| r.get("shipment_id"))
            .and_then(Value::as_str)
            .is_some_and(|s| {
                plain(s)
                    .split_whitespace()
                    .next()
                    .is_some_and(|n| n.eq_ignore_ascii_case(number.trim()))
            })
    });
    let row = exact.next().ok_or(Failure::NotUnique)?;
    if exact.next().is_some() {
        return Err(Failure::NotUnique);
    }
    let id = row["id"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or(Failure::Protocol)?;
    if !read_only(code) {
        success(send(Request::Refresh(id)).await?)?;
    }
    let detail = success(send(Request::Detail(id)).await?)?;
    let events = history(&detail["data"]);
    if !events.is_empty() {
        return Ok(events);
    }
    let last = plain(row["last_tracking"].as_str().unwrap_or_default());
    if let Some((time, info)) = last.split_at_checked(19) {
        if let Some(e) = event(&json!({"time":time,"info":info})) {
            return Ok(vec![e]);
        }
    }
    Err(Failure::NoHistory)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn list(rows: Value) -> Value {
        json!({"success":1,"data":{"components":{"gridView":{"table":{"dataSource":rows}}}}})
    }
    #[tokio::test]
    async fn four_carriers_use_exact_matches_and_only_three_refresh() {
        for (code, number) in [
            ("yashang", "YSQZ1"),
            ("xinghan", "XHNT2"),
            ("xingzhong", "A3"),
            ("fangxing", "FC4"),
        ] {
            let mut refreshed = false;
            let result=track(code,number,async |req|Ok(match req {
                Request::List(n)=>list(json!([{"shipment_number":"other","id":"x"},{"shipment_number":format!("<b>{n}</b> 012"),"id":"1"}])),
                Request::Refresh(id)=>{assert_eq!(id,"1");refreshed=true;json!({"success":1})},
                Request::Detail(id)=>{assert_eq!(id,"1");json!({"body":json!({"success":1,"data":{"routes":[{"title":"2026-01-03","info":"&lt;b&gt;到仓&lt;/b&gt;"},{"time":"2026-01-02","desc":"发车"}]}}).to_string()})},
            })).await.unwrap();
            assert_eq!(refreshed, code != "yashang");
            assert_eq!(result.len(), 2);
            assert_eq!(result[0].info, "到仓");
        }
    }
    #[tokio::test]
    async fn ambiguous_or_absent_never_reaches_refresh() {
        assert_eq!(
            track("xinghan", "YSQZ1", async |_| panic!("wrong carrier")).await,
            Err(Failure::Protocol)
        );
        for rows in [
            json!([]),
            json!([{"shipment_number":"FC12"},{"shipment_number":"FC12"}]),
        ] {
            assert_eq!(
                track("fangxing", "FC12", async |req| {
                    assert!(matches!(req, Request::List(_)));
                    Ok(list(rows.clone()))
                })
                .await,
                Err(Failure::NotUnique)
            );
        }
    }
    #[test]
    fn cooldown_rejection_restart_and_budget() {
        let mut g = LoginGuard::default();
        let first = g.reserve(0).unwrap();
        assert_eq!(g.reserve(1), Err(Failure::Cooling));
        assert_eq!(
            g.finish(first, 5, Err(Failure::Transport)),
            Err(Failure::Transport)
        );
        let mut g: LoginGuard = serde_json::from_str(&serde_json::to_string(&g).unwrap()).unwrap();
        assert_eq!(g.reserve(64), Err(Failure::Cooling));
        let second = g.reserve(65).unwrap();
        let stale = g.finish(first, 66, Err(Failure::Transport));
        assert_eq!(stale, Err(Failure::Blocked));
        assert_eq!(
            g.finish(second, 70, Ok(json!({"success":0,"info":"账号异常"}))),
            Err(Failure::AccountLocked)
        );
        assert_eq!(g.reserve(999), Err(Failure::Blocked));
        let mut other = LoginGuard::default();
        let lease = other.reserve(0).unwrap();
        let reply = json!({"success":1,"data":{"token":"fixture"}});
        assert!(other.finish(lease, 1, Ok(reply)).is_ok());
        for i in 0..10 {
            let generation = other.reserve(i * 90).unwrap();
            let _ = other.finish(generation, i * 90 + 1, Err(Failure::Transport));
        }
        assert_eq!(other.reserve(900), Err(Failure::Blocked));
        let mut lost = LoginGuard::default();
        lost.reserve(0).unwrap();
        assert_eq!(lost.reserve(90), Err(Failure::Blocked));
    }
    #[test]
    fn two_errors_survive_restart_and_are_independent() {
        let mut a = LoginGuard::default();
        let mut b = LoginGuard::default();
        let first = a.reserve(0).unwrap();
        let denied = json!({"success":0,"info":"账号或密码错误"});
        assert_eq!(a.finish(first, 1, Ok(denied)), Err(Failure::Rejected));
        assert_eq!(a.errors(), 1);
        assert_eq!(a.reserve(60), Err(Failure::Cooling));
        let retry = a.reserve(61).unwrap();
        let _ = a.finish(retry, 62, Err(Failure::Transport));
        assert_eq!(a.errors(), 1);
        let second = a.reserve(122).unwrap();
        let _ = a.finish(second, 123, Err(Failure::Rejected));
        let mut a: LoginGuard = serde_json::from_value(json!(a)).unwrap();
        assert_eq!(a.errors(), 2);
        assert_eq!(a.reserve(99999), Err(Failure::Blocked));
        let lease = b.reserve(0).unwrap();
        let _ = b.finish(lease, 1, Err(Failure::Rejected));
        let lease = b.reserve(61).unwrap();
        let ok = json!({"success":1,"data":{"token":"fixture"}});
        assert!(b.finish(lease, 62, Ok(ok)).is_ok());
        assert_eq!(b.errors(), 0);
    }
}
