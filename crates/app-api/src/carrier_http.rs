use crate::carriers;
use app_api::parcelos;
use parcelos::{Event, Failure, Request};
use reqwest::{Client, Response, Url};
use serde_json::{json, Value};
use sqlx::PgPool;
use std::time::{Duration, Instant};

pub struct Session {
    client: Client,
    origin: Url,
    token: String,
    revision: i64,
    guard: parcelos::LoginGuard,
    code: String,
    until: Instant,
}

pub fn origin(raw: &str) -> anyhow::Result<Url> {
    let url = Url::parse(raw)?;
    anyhow::ensure!(
        url.scheme() == "https"
            && url.domain().is_some()
            && url.path() == "/"
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "expected trusted HTTPS origin"
    );
    Ok(url)
}
async fn response(mut res: Response, login: bool) -> Result<Value, Failure> {
    let status = res.status();
    if status.is_server_error() || status.as_u16() == 429 {
        return Err(Failure::Transport);
    }
    let denied = matches!(status.as_u16(), 401 | 403);
    // A gateway denial is not evidence of an incorrect password.
    let fallback = if denied && !login {
        Failure::Expired
    } else {
        Failure::Protocol
    };
    let cookie = res
        .cookies()
        .find(|c| matches!(c.name(), "token" | "os_wos"))
        .map(|c| c.value().to_owned());
    let mut bytes = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(|_| Failure::Transport)? {
        if bytes.len() + chunk.len() > 2 * 1024 * 1024 {
            return Err(Failure::Protocol);
        }
        bytes.extend_from_slice(&chunk);
    }
    let mut value: Value = serde_json::from_slice(&bytes).map_err(|_| fallback)?;
    if !status.is_success() {
        return Err(match parcelos::success(value) {
            Err(e @ (Failure::AccountLocked | Failure::Rejected | Failure::Expired)) => e,
            _ => fallback,
        });
    }
    if login && value["success"].as_i64() == Some(1) && value.pointer("/data/token").is_none() {
        if let Some(cookie) = cookie {
            value = json!({"success":1,"data":{"token":cookie}});
        }
    }
    Ok(value)
}
impl Session {
    pub async fn login(
        db: &PgPool,
        key: &carriers::Key,
        code: &str,
        base: Url,
    ) -> anyhow::Result<Self> {
        anyhow::ensure!(
            base.scheme() == "https" || cfg!(test) && base.host_str() == Some("127.0.0.1"),
            "unsafe origin"
        );
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = Client::builder()
            .cookie_store(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(30))
            .build()?;
        let url = base.join("/rest/tms/wos/auth/login")?;
        let mut account = carriers::reserve_login(db, code, key).await?;
        let lease = account.guard.generation();
        let reply = match client
            .post(url)
            .header("token-type", "web")
            .json(&account.credentials)
            .send()
            .await
        {
            Ok(res) => response(res, true).await,
            Err(_) => Err(Failure::Transport),
        };
        let result = account.guard.finish(lease, carriers::now(), reply);
        carriers::checkpoint(db, code, account.revision, &account.guard).await?;
        let token = result.map_err(|reason| anyhow::anyhow!("login: {reason:?}"))?;
        Ok(Self {
            client,
            origin: base,
            revision: account.revision,
            guard: account.guard,
            token,
            code: code.into(),
            until: Instant::now() + Duration::from_secs(300),
        })
    }
    pub fn revision(&self) -> i64 {
        self.revision
    }
    async fn send(
        &self,
        db: &PgPool,
        number: &str,
        request: Request<'_>,
    ) -> Result<Value, Failure> {
        let allowed:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM logistics.carrier_accounts WHERE code=$1 AND revision=$2 AND sealed IS NOT NULL AND login_guard=$3::jsonb)")
            .bind(&self.code).bind(self.revision).bind(json!(self.guard).to_string()).fetch_one(db).await.map_err(|_|Failure::Blocked)?;
        if !allowed || Instant::now() >= self.until || self.guard.retry_at() != 0 {
            return Err(Failure::Blocked);
        }
        let url = self
            .origin
            .join(request.path())
            .map_err(|_| Failure::Protocol)?;
        let params = request.parameters();
        let builder = match request {
            Request::Detail(_) => self.client.get(url).query(&params),
            _ => self.client.post(url).json(&params),
        };
        let referer = format!(
            "{}tms/wos/shipment?page=1&pageSize=30&activeTab=all&keywords={number}&isActiveTab=all",
            self.origin
        );
        let res = builder
            .header("token-type", "web")
            .header("token", &self.token)
            .header("referer", referer)
            .send()
            .await
            .map_err(|_| Failure::Transport)?;
        let result = response(res, false).await;
        if matches!(request, Request::Refresh(_)) && result.is_ok() {
            tokio::time::sleep(Duration::from_millis(800)).await;
        }
        result
    }
    pub async fn track(&mut self, db: &PgPool, number: &str) -> anyhow::Result<Vec<Event>> {
        let result = parcelos::track(&self.code, number, async |req| {
            self.send(db, number, req).await
        })
        .await;
        if let Err(reason @ (Failure::Expired | Failure::Rejected | Failure::AccountLocked)) =
            result
        {
            self.guard.invalidate(carriers::now(), reason);
            carriers::checkpoint(db, &self.code, self.revision, &self.guard).await?;
        }
        result.map_err(|reason| anyhow::anyhow!("tracking: {reason:?}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn denied_login_needs_explicit_credential_evidence() {
        for (code, body, login, expected) in [
            (401, "", true, Failure::Protocol),
            (403, "{}", true, Failure::Protocol),
            (
                403,
                r#"{"message":"账号或密码错误"}"#,
                true,
                Failure::Rejected,
            ),
            (
                403,
                r#"{"message":"账号异常"}"#,
                true,
                Failure::AccountLocked,
            ),
            (401, "", false, Failure::Expired),
            (503, "", true, Failure::Transport),
        ] {
            let raw = axum::http::Response::builder()
                .status(code)
                .body(body)
                .unwrap();
            assert_eq!(response(raw.into(), login).await, Err(expected));
        }
    }
    #[test]
    fn reject_non_origin_inputs() {
        for s in [
            "http://example.org",
            "https://a@b.example",
            "https://host.example/?q=x",
            "https://127.0.0.1",
            "https://host.example/path",
        ] {
            assert!(origin(s).is_err());
        }
        assert!(origin("https://carrier.example").is_ok());
    }
}
