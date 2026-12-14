use super::{intake, App, UNAVAILABLE};
use app_api::parcelos;
use axum::{
    extract::{rejection::JsonRejection, Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use ring::{
    aead,
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{env, sync::Arc};

const BAD: StatusCode = StatusCode::UNPROCESSABLE_ENTITY;
const CARRIERS: [(&str, &str); 4] = [
    ("xingzhong", "星众"),
    ("xinghan", "星瀚"),
    ("yashang", "亚商"),
    ("fangxing", "方心"),
];
pub type Key = aead::LessSafeKey;

fn key(bytes: &[u8]) -> anyhow::Result<Key> {
    let raw = aead::UnboundKey::new(&aead::AES_256_GCM, bytes)
        .map_err(|_| anyhow::anyhow!("Invalid carrier key"))?;
    Ok(Key::new(raw))
}
pub fn load_key() -> anyhow::Result<Option<Arc<Key>>> {
    let raw = match env::var("CROSSOPS_CARRIER_KEY") {
        Err(env::VarError::NotPresent) => return Ok(None),
        Err(_) => anyhow::bail!("Invalid carrier key"),
        Ok(raw) => raw,
    };
    anyhow::ensure!(raw.len() == 64 && raw.is_ascii(), "Invalid carrier key");
    let mut bytes = [0u8; 32];
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&raw[2 * i..2 * i + 2], 16)
            .map_err(|_| anyhow::anyhow!("Invalid carrier key"))?;
    }
    Ok(Some(Arc::new(key(&bytes)?)))
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Credentials {
    username: String,
    password: String,
}
impl Credentials {
    fn valid(&self) -> bool {
        !self.username.trim().is_empty()
            && self.username.len() <= 192
            && !self.password.trim().is_empty()
            && self.password.len() <= 512
            && !self
                .username
                .chars()
                .chain(self.password.chars())
                .any(char::is_control)
    }
}
fn seal(key: &Key, code: &str, credentials: &Credentials) -> Result<Vec<u8>, StatusCode> {
    if !credentials.valid() {
        return Err(BAD);
    }
    let mut nonce = [0u8; 12];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| UNAVAILABLE)?;
    let mut data = serde_json::to_vec(credentials).map_err(|_| UNAVAILABLE)?;
    key.seal_in_place_append_tag(
        aead::Nonce::assume_unique_for_key(nonce),
        aead::Aad::from(code.as_bytes()),
        &mut data,
    )
    .map_err(|_| UNAVAILABLE)?;
    let mut payload = nonce.to_vec();
    payload.extend(data);
    Ok(payload)
}
fn open(key: &Key, code: &str, mut payload: Vec<u8>) -> Option<Credentials> {
    let (nonce, body) = payload.split_at_mut_checked(12)?;
    let text = key
        .open_in_place(
            aead::Nonce::try_assume_unique_for_key(nonce).ok()?,
            aead::Aad::from(code.as_bytes()),
            body,
        )
        .ok()?;
    serde_json::from_slice::<Credentials>(text)
        .ok()
        .filter(Credentials::valid)
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

// CAS before sending any login. A lost reply leaves a pending reservation, never a free retry.
pub struct Reservation {
    pub credentials: Credentials,
    pub guard: parcelos::LoginGuard,
    pub revision: i64,
}

pub async fn reserve_login(
    db: &sqlx::PgPool,
    code: &str,
    key: &Key,
) -> anyhow::Result<Reservation> {
    let (sealed, revision, previous): (Vec<u8>, i64, String) = sqlx::query_as(
        "SELECT sealed,revision,login_guard::text FROM logistics.carrier_accounts
         WHERE code=$1 AND sealed IS NOT NULL",
    )
    .bind(code)
    .fetch_one(db)
    .await?;
    let mut guard: parcelos::LoginGuard = serde_json::from_str(&previous)?;
    guard
        .reserve(now())
        .map_err(|err| anyhow::anyhow!("{err:?}"))?;
    let credentials =
        open(key, code, sealed).ok_or_else(|| anyhow::anyhow!("vault unavailable"))?;
    let changed = sqlx::query(
        "UPDATE logistics.carrier_accounts SET login_guard=$4::jsonb,revision=revision+1
         WHERE code=$1 AND revision=$2 AND login_guard=$3::jsonb",
    )
    .bind(code)
    .bind(revision)
    .bind(previous)
    .bind(serde_json::to_string(&guard)?)
    .execute(db)
    .await?;
    anyhow::ensure!(changed.rows_affected() == 1, "login reservation lost");
    Ok(Reservation {
        credentials,
        guard,
        revision: revision + 1,
    })
}

pub async fn checkpoint(
    db: &sqlx::PgPool,
    code: &str,
    revision: i64,
    guard: &parcelos::LoginGuard,
) -> anyhow::Result<()> {
    let changed = sqlx::query(
        "UPDATE logistics.carrier_accounts SET login_guard=$3::jsonb
         WHERE code=$1 AND revision=$2",
    )
    .bind(code)
    .bind(revision)
    .bind(serde_json::to_string(guard)?)
    .execute(db)
    .await?;
    anyhow::ensure!(changed.rows_affected() == 1, "stale carrier session");
    Ok(())
}
pub async fn summary(app: &App) -> Result<Value, StatusCode> {
    let rows = sqlx::query_as::<_, (String, Option<Vec<u8>>, i64, i64, String)>(
        "SELECT code,sealed,revision,(extract(epoch FROM changed_at)*1000)::bigint,
         login_guard::text FROM logistics.carrier_accounts",
    )
    .fetch_all(&app.db)
    .await
    .map_err(|_| UNAVAILABLE)?;
    let mut carriers = Vec::new();
    for (code, name) in CARRIERS {
        let row = rows.iter().find(|r| r.0 == code);
        let state = match row.and_then(|r| r.1.as_ref()) {
            None => "empty",
            Some(data)
                if app
                    .carrier_key
                    .as_ref()
                    .and_then(|key| open(key, code, data.clone()))
                    .is_some() =>
            {
                "sealed"
            }
            Some(_) => "unreadable",
        };
        let guard: parcelos::LoginGuard =
            serde_json::from_str(row.map_or("{}", |r| r.4.as_str())).map_err(|_| UNAVAILABLE)?;
        carriers.push(
            json!({"code":code,"name":name,"state":state,"revision":row.map_or(0,|r|r.2),
            "credentialErrors":guard.errors(),"blocked":guard.stopped() || guard.interrupted(now()),
            "retryAt":guard.retry_at()*1000,
            "changedAt":row.map(|r|r.3),"readOnly":parcelos::read_only(code)}),
        );
    }
    Ok(Value::Array(carriers))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    revision: i64,
    credentials: Option<Credentials>,
    #[serde(default)]
    clear: bool,
    #[serde(default)]
    reset: bool,
}

pub async fn save(
    State(app): State<App>,
    headers: HeaderMap,
    Path(code): Path<String>,
    input: Result<Json<Change>, JsonRejection>,
) -> Result<StatusCode, StatusCode> {
    intake::admin(&app, &headers).await?;
    // Do not echo JSON deserializer errors: they can include submitted secrets.
    let Json(change) = input.map_err(|_| BAD)?;
    if !CARRIERS.iter().any(|c| c.0 == code) || change.revision < 0 {
        return Err(BAD);
    }
    let key = app.carrier_key.as_ref().ok_or(UNAVAILABLE)?;
    if change.reset {
        if change.credentials.is_some() || change.clear || change.revision < 1 {
            return Err(BAD);
        }
        let changed = sqlx::query(
            "UPDATE logistics.carrier_accounts SET login_guard='{}', revision=revision+1
             WHERE code=$1 AND revision=$2 AND sealed IS NOT NULL
             AND (coalesce((login_guard->>'credential_errors')::int,0)>=2
               OR (login_guard->>'blocked')::boolean
               OR (login_guard->>'attempts')::int>=10
               OR (login_guard->>'pending')::boolean)
             AND (NOT coalesce((login_guard->>'pending')::boolean,false)
               OR (login_guard->>'next')::bigint<=extract(epoch FROM now()))",
        )
        .bind(&code)
        .bind(change.revision)
        .execute(&app.db)
        .await
        .map_err(|_| UNAVAILABLE)?;
        return if changed.rows_affected() == 1 {
            Ok(StatusCode::NO_CONTENT)
        } else {
            Err(StatusCode::CONFLICT)
        };
    }
    let payload = match (change.credentials, change.clear) {
        (Some(mut creds), false) => {
            creds.username = creds.username.trim().to_owned();
            Some(seal(key, &code, &creds)?)
        }
        (None, true) if change.revision > 0 => None,
        _ => return Err(BAD),
    };
    let changed=if change.revision==0 {
        sqlx::query("INSERT INTO logistics.carrier_accounts(code,sealed) VALUES($1,$2) ON CONFLICT DO NOTHING").bind(&code).bind(payload).execute(&app.db).await
    } else {
        sqlx::query("UPDATE logistics.carrier_accounts SET sealed=$2, revision=revision+1, changed_at=now()
            WHERE code=$1 AND revision=$3 AND (NOT coalesce((login_guard->>'pending')::boolean,false)
              OR (login_guard->>'next')::bigint<=extract(epoch FROM now()))")
            .bind(&code).bind(payload).bind(change.revision).execute(&app.db).await
    }.map_err(|_|UNAVAILABLE)?;
    if changed.rows_affected() != 1 {
        return Err(StatusCode::CONFLICT);
    }
    Ok(StatusCode::NO_CONTENT)
}

// One explicit local batch. Never invoke a login or alter paused state, even on success.
pub async fn check_batch(
    State(app): State<App>,
    headers: HeaderMap,
    Path(job): Path<i64>,
) -> Result<Json<Value>, StatusCode> {
    intake::admin(&app, &headers).await?;
    let mut tx = app.db.begin().await.map_err(|_| UNAVAILABLE)?;
    let rows: Vec<(i64, String, String, String)> = sqlx::query_as(
        "SELECT i.shipment_id,s.carrier_code,s.waybill,s.route_history::text
        FROM logistics.update_items i JOIN logistics.shipments s ON s.id=i.shipment_id
        WHERE i.job_id=$1 AND i.state='paused' AND i.check_result IS NULL
        ORDER BY i.shipment_id LIMIT 10 FOR UPDATE OF i SKIP LOCKED",
    )
    .bind(job)
    .fetch_all(&mut *tx)
    .await
    .map_err(|_| UNAVAILABLE)?;
    for (id, carrier, number, history) in &rows {
        let valid =
            parcelos::carrier(&number.trim().to_ascii_uppercase()).is_some_and(|c| c.0 == carrier);
        let result = if !valid {
            "mismatch"
        } else {
            let history: Value = serde_json::from_str(history).map_err(|_| UNAVAILABLE)?;
            if history.as_array().is_some_and(Vec::is_empty) {
                "no_history"
            } else if parcelos::history(&history).len() == history.as_array().map_or(0, Vec::len) {
                "ok"
            } else {
                "invalid_history"
            }
        };
        sqlx::query(
            "UPDATE logistics.update_items SET check_result=$3 WHERE job_id=$1 AND shipment_id=$2",
        )
        .bind(job)
        .bind(id)
        .bind(result)
        .execute(&mut *tx)
        .await
        .map_err(|_| UNAVAILABLE)?;
    }
    let total: i64 =
        sqlx::query_scalar("SELECT count(*) FROM logistics.update_items WHERE job_id=$1")
            .bind(job)
            .fetch_one(&mut *tx)
            .await
            .map_err(|_| UNAVAILABLE)?;
    if total == 0 {
        return Err(StatusCode::NOT_FOUND);
    }
    tx.commit().await.map_err(|_| UNAVAILABLE)?;
    Ok(Json(json!({"checked":rows.len(),"total":total})))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn randomized_authenticated_encryption_binds_carrier_and_protects_both_fields() {
        let k = key(&[7; 32]).unwrap();
        let c = Credentials {
            username: "sample-user".into(),
            password: " sample-pass ".into(),
        };
        let mut data = seal(&k, "xinghan", &c).unwrap();
        assert_ne!(data, seal(&k, "xinghan", &c).unwrap());
        assert!(!String::from_utf8_lossy(&data).contains("sample-"));
        assert_eq!(
            open(&k, "xinghan", data.clone()).unwrap().password,
            c.password
        );
        assert!(open(&k, "xingzhong", data.clone()).is_none());
        assert!(open(&key(&[8; 32]).unwrap(), "xinghan", data.clone()).is_none());
        data[13] ^= 1;
        assert!(open(&k, "xinghan", data).is_none());
        assert!(open(&k, "xinghan", vec![0; 11]).is_none());
    }

    // Only runs against a disposable database initialized with the CrossOps schema.
    #[tokio::test]
    #[ignore = "requires isolated CROSSOPS_QA_DATABASE and no carrier accounts"]
    async fn two_strikes_over_http() -> anyhow::Result<()> {
        use crate::carrier_http::Session;
        use axum::{routing::post, Router};
        use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
        use std::sync::atomic::{AtomicUsize, Ordering};
        let name = env::var("CROSSOPS_QA_DATABASE")?;
        anyhow::ensure!(name.starts_with("crossops_qa_") && name.len() > 20);
        let options = env::var("CROSSOPS_DATABASE_URL")?
            .parse::<PgConnectOptions>()?
            .database(&name);
        let db = PgPoolOptions::new().connect_with(options).await?;
        let (actual, count): (String, i64) =
            sqlx::query_as("SELECT current_database(),count(*) FROM logistics.carrier_accounts")
                .fetch_one(&db)
                .await?;
        anyhow::ensure!(actual == name && count == 0);
        let hits = Arc::new(AtomicUsize::new(0));
        let seen = hits.clone();
        let router = Router::new()
            .route("/rest/tms/wos/auth/login", post(move |Json(c): Json<Credentials>| {
                let hit = seen.fetch_add(1, Ordering::SeqCst);
                async move {
                    if c.username == "xinghan" {
                        assert!(hit < 2);
                        Json(json!({"success":0,"info":"账号或密码错误"}))
                    } else {
                        Json(json!({"success":1,"data":{"token":"fixture"}}))
                    }
                }
            }))
            .route("/rest/tms/wos/shipment/lists", post(|h:HeaderMap,Json(p):Json<Value>| async move {
                assert_eq!(h["token"],"fixture");
                Json(json!({"success":1,"data":{"components":{"gridView":{"table":{"dataSource":[{"id":"a&b","shipment_number":p["keywords"]}]}}}}}))
            }))
            .route("/rest/tms/wos/shipment/view", axum::routing::get(|axum::extract::Query(q):axum::extract::Query<Value>| async move {
                assert_eq!(q["id"],"a&b");
                Json(json!({"success":1,"data":[{"time":"2026-05-16 09:20:00","info":"到仓"}]}))
            }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let url = reqwest::Url::parse(&format!("http://{}", listener.local_addr()?))?;
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let k = key(&[4; 32])?;
        for code in ["xinghan", "yashang"] {
            let c = Credentials {
                username: code.into(),
                password: "fixture".into(),
            };
            sqlx::query("INSERT INTO logistics.carrier_accounts(code,sealed) VALUES($1,$2)")
                .bind(code)
                .bind(seal(&k, code, &c).unwrap())
                .execute(&db)
                .await?;
        }
        let attempt = || Session::login(&db, &k, "xinghan", url.clone());
        let (a, b) = tokio::join!(attempt(), attempt());
        assert!(a.is_err() && b.is_err());
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        assert!(attempt().await.is_err());
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        // Expire only the first cooldown, without sleeping or touching the strike count.
        sqlx::query("UPDATE logistics.carrier_accounts SET login_guard=jsonb_set(login_guard,'{next}','0') WHERE code='xinghan'").execute(&db).await?;
        let (a, b) = tokio::join!(attempt(), attempt());
        assert!(a.is_err() && b.is_err());
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        sqlx::query("UPDATE logistics.carrier_accounts SET login_guard=jsonb_set(login_guard,'{next}','0') WHERE code='xinghan'").execute(&db).await?;
        let result = attempt().await.err().unwrap();
        assert_eq!(result.to_string(), "Blocked");
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        let num: i32=sqlx::query_scalar("SELECT (login_guard->>'credential_errors')::int FROM logistics.carrier_accounts WHERE code='xinghan'").fetch_one(&db).await?;
        assert_eq!(num, 2);
        let done = crate::tracking::batch(&db, &k, "yashang", url, 1, &[1, 2]).await?;
        assert_eq!(done, 2);
        assert_eq!(hits.load(Ordering::SeqCst), 3);
        let completed:i64=sqlx::query_scalar("SELECT count(*) FROM logistics.update_items i JOIN logistics.shipments s ON i.shipment_id=s.id JOIN core.unified_jobs j ON j.id=i.job_id WHERE j.status='completed' AND i.state='completed' AND s.route_info='到仓' AND jsonb_array_length(s.route_history)=2").fetch_one(&db).await?;
        assert_eq!(completed, 2);
        server.abort();
        Ok(())
    }
}
