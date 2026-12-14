use std::env;

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct CarrierConfig {
    pub code: String,
    pub name: String,
    pub prefix: String,
    pub url: String,
    #[serde(skip_serializing)]
    pub username: String,
    #[serde(skip_serializing)]
    pub password: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CarrierCredentials {
    pub username: String,
    pub password: String,
}

#[derive(Clone, PartialEq, Eq)]
pub struct AiConfig {
    pub model_url: String,
    pub api_key: String,
    pub model_name: String,
}

impl AiConfig {
    pub fn from_app_config(config: &AppConfig) -> Self {
        Self {
            model_url: config.model_url.clone(),
            api_key: config.api_key.clone(),
            model_name: config.model_name.clone(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct AppConfig {
    pub bind: String,
    pub database_url: String,
    pub redis_url: String,
    pub redis_prefix: String,
    pub model_url: String,
    pub api_key: String,
    pub model_name: String,
    pub exchange_rate_url: String,
    pub hsciq_rpc_url: String,
    pub hsciq_api_key: String,
    pub update_concurrency: usize,
    pub ai_concurrency: usize,
    pub ai_queue_capacity: usize,
    pub ai_queue_timeout_seconds: u64,
    pub ai_per_account_concurrency: usize,
    pub mlm_watch_concurrency: usize,
    pub admin_username: String,
    pub admin_password: String,
    pub credentials_key: String,
    pub carriers: Vec<CarrierConfig>,
}

impl AppConfig {
    pub fn from_env() -> Self {
        let database_url = env::var("DATABASE_URL").unwrap_or_default();
        let credential_key = env::var("CARRIER_CREDENTIAL_KEY")
            .or_else(|_| env::var("CREDENTIALS_ENCRYPTION_KEY"))
            .ok()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| database_url.clone());
        let carriers = vec![
            carrier("xingzhong", "星众", "S", "CARRIER_A", "xingzhong_S_url"),
            carrier("fangxing", "方心", "FC", "CARRIER_B", "fangxing_FC_url"),
            carrier("xinghan", "星瀚", "XHNT", "CARRIER_C", "xinghan_XHNT_url"),
            carrier("yashang", "亚商", "YSQZ", "CARRIER_D", "yashang_YSQZ_url"),
        ];
        Self {
            bind: env::var("APP_BIND").unwrap_or_else(|_| "0.0.0.0:8080".into()),
            database_url,
            redis_url: env::var("REDIS_URL").unwrap_or_else(|_| "redis://127.0.0.1:6379/15".into()),
            redis_prefix: env::var("REDIS_KEY_PREFIX")
                .unwrap_or_else(|_| "sop:first-leg-logistics:".into()),
            model_url: env::var("model_url")
                .or_else(|_| env::var("MODEL_URL"))
                .unwrap_or_default(),
            api_key: env::var("api_key")
                .or_else(|_| env::var("API_KEY"))
                .unwrap_or_default(),
            model_name: env::var("MODEL_NAME").unwrap_or_else(|_| "gemini-3.7-flash".into()),
            exchange_rate_url: env::var("EXCHANGE_RATE_URL").unwrap_or_default(),
            hsciq_rpc_url: env::var("HSCIQ_RPC_URL")
                .or_else(|_| env::var("HSCIQ_URL"))
                .unwrap_or_else(|_| "https://www.hsciq.com/mcp/rpc".into()),
            hsciq_api_key: env::var("HSCIQ_API_KEY")
                .or_else(|_| env::var("HSCIQ_KEY"))
                .unwrap_or_default(),
            update_concurrency: env::var("UPDATE_CONCURRENCY")
                .ok()
                .and_then(|value| value.parse().ok())
                .filter(|value| (1..=16).contains(value))
                .unwrap_or(4),
            ai_concurrency: env::var("AI_CONCURRENCY")
                .ok()
                .and_then(|value| value.parse().ok())
                .filter(|value| (1..=16).contains(value))
                .unwrap_or(2),
            ai_queue_capacity: env::var("AI_QUEUE_CAPACITY")
                .ok()
                .and_then(|value| value.parse().ok())
                .filter(|value| (1..=128).contains(value))
                .unwrap_or(16),
            ai_queue_timeout_seconds: env::var("AI_QUEUE_TIMEOUT_SECONDS")
                .ok()
                .and_then(|value| value.parse().ok())
                .filter(|value| (1..=600).contains(value))
                .unwrap_or(60),
            ai_per_account_concurrency: env::var("AI_PER_ACCOUNT_CONCURRENCY")
                .ok()
                .and_then(|value| value.parse().ok())
                .filter(|value| (1..=8).contains(value))
                .unwrap_or(1),
            mlm_watch_concurrency: env::var("MLM_WATCH_CONCURRENCY")
                .ok()
                .and_then(|value| value.parse().ok())
                .filter(|value| (1..=5).contains(value))
                .unwrap_or(3),
            admin_username: env::var("admin_user")
                .or_else(|_| env::var("ADMIN_USER"))
                .unwrap_or_else(|_| "admin".into()),
            admin_password: env::var("admin_passwd")
                .or_else(|_| env::var("ADMIN_PASSWORD"))
                .unwrap_or_else(|_| "admin".into()),
            credentials_key: credential_key,
            carriers,
        }
    }

    pub fn match_carrier(&self, waybill: &str) -> Option<&CarrierConfig> {
        self.carriers
            .iter()
            .filter_map(|carrier| {
                carrier
                    .matched_prefix_len(waybill)
                    .map(|length| (length, carrier))
            })
            .max_by_key(|(length, _)| *length)
            .map(|(_, carrier)| carrier)
    }
}

impl CarrierConfig {
    pub fn waybill_prefixes(&self) -> Vec<String> {
        let mut prefixes = vec![self.prefix.trim().to_ascii_uppercase()];
        if self.code == "xingzhong" {
            for alias in ["S", "A"] {
                if !prefixes.iter().any(|prefix| prefix == alias) {
                    prefixes.push(alias.into());
                }
            }
        }
        prefixes.retain(|prefix| !prefix.is_empty());
        prefixes
    }

    pub fn matched_prefix_len(&self, waybill: &str) -> Option<usize> {
        let upper = waybill.trim().to_ascii_uppercase();
        self.waybill_prefixes()
            .iter()
            .filter(|prefix| {
                upper.strip_prefix(prefix.as_str()).is_some_and(|suffix| {
                    !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit())
                })
            })
            .map(String::len)
            .max()
    }
}

fn carrier(
    code: &str,
    name: &str,
    default_prefix: &str,
    config_stem: &str,
    legacy_url_key: &str,
) -> CarrierConfig {
    let legacy_stem = code.to_ascii_uppercase();
    CarrierConfig {
        code: code.to_string(),
        name: name.to_string(),
        prefix: env::var(format!("{config_stem}_PREFIX"))
            .or_else(|_| env::var(format!("{legacy_stem}_PREFIX")))
            .unwrap_or_else(|_| default_prefix.to_string()),
        url: env::var(format!("{config_stem}_URL"))
            .or_else(|_| env::var(legacy_url_key))
            .or_else(|_| env::var(format!("{legacy_stem}_URL")))
            .unwrap_or_default(),
        // Accounts are supplied by the encrypted database settings, never ENV.
        username: String::new(),
        password: String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn longest_prefix_wins() {
        let config = AppConfig {
            bind: String::new(),
            database_url: String::new(),
            redis_url: String::new(),
            redis_prefix: String::new(),
            model_url: String::new(),
            api_key: String::new(),
            model_name: String::new(),
            admin_username: String::new(),
            admin_password: String::new(),
            credentials_key: String::new(),
            exchange_rate_url: String::new(),
            hsciq_rpc_url: String::new(),
            hsciq_api_key: String::new(),
            update_concurrency: 4,
            ai_concurrency: 2,
            ai_queue_capacity: 16,
            ai_queue_timeout_seconds: 60,
            ai_per_account_concurrency: 1,
            mlm_watch_concurrency: 3,
            carriers: vec![
                CarrierConfig {
                    code: "xingzhong".into(),
                    name: "S".into(),
                    prefix: "S".into(),
                    url: String::new(),
                    username: String::new(),
                    password: String::new(),
                },
                CarrierConfig {
                    code: "xh".into(),
                    name: "XH".into(),
                    prefix: "XHNT".into(),
                    url: String::new(),
                    username: String::new(),
                    password: String::new(),
                },
            ],
        };
        assert_eq!(config.match_carrier("XHNT1234").unwrap().code, "xh");
        assert_eq!(config.match_carrier("A24010101").unwrap().code, "xingzhong");
        assert_eq!(
            config.match_carrier(" a24010101 ").unwrap().code,
            "xingzhong"
        );
        assert_eq!(config.match_carrier("S24010101").unwrap().code, "xingzhong");
        for invalid in ["A", "A24010101\"", "A24010101X", "AA24010101"] {
            assert!(config.match_carrier(invalid).is_none());
        }
        assert!(config.match_carrier("UNKNOWN").is_none());
        assert!(config.match_carrier("XHNT1234\"").is_none());
        assert!(config.match_carrier("XHNTABC").is_none());
    }

    #[test]
    fn carrier_bootstrap_never_imports_accounts_from_env() {
        let config = carrier("xingzhong", "星众", "S", "CARRIER_A", "xingzhong_S_url");
        assert!(config.username.is_empty());
        assert!(config.password.is_empty());
    }
}
