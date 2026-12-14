use super::Db;
use abp_core::domain::SystemConfigEntry;
use abp_core::ApiResult;

impl Db {
    // ====================================================================

    pub async fn all_config(&self) -> ApiResult<Vec<SystemConfigEntry>> {
        let mut rows =
            sqlx::query_as::<_, SystemConfigEntry>("SELECT key, value FROM system_config")
                .fetch_all(&self.pool)
                .await?;
        for row in &mut rows {
            if model_vault::sensitive(&row.key) {
                row.value = row
                    .value
                    .as_deref()
                    .map(|v| model_vault::open(&row.key, v))
                    .transpose()
                    .map_err(abp_core::ApiError::Internal)?;
            }
        }
        Ok(rows)
    }

    pub async fn set_config(&self, key: &str, value: &str) -> ApiResult<()> {
        let protected;
        let value = if model_vault::sensitive(key) {
            protected = model_vault::seal(key, value).map_err(abp_core::ApiError::Internal)?;
            protected.as_str()
        } else {
            value
        };
        sqlx::query(
            "INSERT INTO system_config (key, value) VALUES ($1, $2)
             ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value",
        )
        .bind(key)
        .bind(value)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    // ====================================================================
}
