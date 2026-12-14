//! One-time bootstrap, not ongoing identity sync. Reads both sources before any insert.
use anyhow::{ensure, Context, Result};
use sqlx::{Connection, PgConnection};
use std::{collections::HashMap, env};

struct Candidate {
    source: &'static str,
    id: i64,
    username: String,
    hash: String,
}

async fn load(
    source: &'static str,
    key: &str,
    expected: &str,
    query: &str,
) -> Result<Vec<Candidate>> {
    let mut db = PgConnection::connect(&env::var(key)?).await?;
    let mut tx = db.begin().await?;
    sqlx::query("SET TRANSACTION READ ONLY")
        .execute(&mut *tx)
        .await?;
    let name: String = sqlx::query_scalar("SELECT current_database()")
        .fetch_one(&mut *tx)
        .await?;
    ensure!(name == expected, "Wrong database for {source}");
    let rows = sqlx::query_as::<_, (i64, String, String)>(query)
        .fetch_all(&mut *tx)
        .await?;
    tx.rollback().await?;
    Ok(rows
        .into_iter()
        .map(|(id, username, hash)| Candidate {
            source,
            id,
            username,
            hash,
        })
        .collect())
}

fn conflicts(users: &[Candidate]) -> Vec<bool> {
    let mut counts = HashMap::new();
    for u in users {
        *counts.entry(u.username.trim()).or_insert(0) += 1;
    }
    users
        .iter()
        .map(|u| {
            let name = u.username.trim();
            name.is_empty() || name != u.username || counts[name] > 1
        })
        .collect()
}

#[tokio::main]
async fn main() -> Result<()> {
    let apply = match env::args().skip(1).collect::<Vec<_>>().as_slice() {
        [] => false,
        [flag] if flag == "--apply" => true,
        _ => anyhow::bail!("usage: import-users [--apply]"),
    };
    if let Err(err) = run(apply).await {
        // SQL driver errors may include identifiers, connection strings or row data.
        anyhow::bail!("Import stopped: {err}");
    }
    Ok(())
}

async fn run(apply: bool) -> Result<()> {
    let mut users = load(
        "abp",
        "CROSSOPS_ABP_READ_URL",
        "banana_db",
        "SELECT id::bigint, username::text, hashed_password::text FROM public.users",
    )
    .await
    .context("check ABP read-only connection and columns")?;
    users.extend(
        load(
            "sop",
            "CROSSOPS_SOP_READ_URL",
            "logistics_sop",
            "SELECT id::bigint, username::text, password_hash::text FROM public.users",
        )
        .await
        .context("check SOP read-only connection and columns")?,
    );
    let blocked = conflicts(&users);
    let mut skipped = 0;
    for (user, conflict) in users.iter().zip(&blocked) {
        if *conflict {
            skipped += 1;
            eprintln!("manual review: {}:{}", user.source, user.id);
        }
    }
    println!(
        "sources={} conflicts={} apply={apply}",
        users.len(),
        skipped
    );
    if !apply {
        return Ok(());
    }
    persist(users, blocked)
        .await
        .context("check target crossops_db and core schema")
}

async fn persist(users: Vec<Candidate>, blocked: Vec<bool>) -> Result<()> {
    let mut db = PgConnection::connect(&env::var("CROSSOPS_DATABASE_URL")?).await?;
    let mut tx = db.begin().await?;
    let name: String = sqlx::query_scalar("SELECT current_database()")
        .fetch_one(&mut *tx)
        .await?;
    ensure!(name == "crossops_db", "Wrong target");
    let mut inserted = 0;
    for (user, conflict) in users.into_iter().zip(blocked) {
        if conflict {
            continue;
        }
        // Neither original admin status nor a name match grants cross-domain access.
        let result = sqlx::query(
            "INSERT INTO core.users (source,source_id,username,password_hash,role)
             VALUES ($1,$2,$3,$4,'user') ON CONFLICT DO NOTHING",
        )
        .bind(user.source)
        .bind(user.id)
        .bind(user.username)
        .bind(user.hash)
        .execute(&mut *tx)
        .await?;
        inserted += result.rows_affected();
        if result.rows_affected() == 0 {
            eprintln!(
                "already present or target conflict: {}:{}",
                user.source, user.id
            );
        }
    }
    tx.commit().await?;
    println!("inserted={inserted}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn skips_both_colliding_users_not_just_the_second() {
        let users = ["admin", "shop", "admin", "", " spaced "].map(|name| Candidate {
            source: "abp",
            id: 1,
            username: name.into(),
            hash: String::new(),
        });
        assert_eq!(conflicts(&users), [true, false, true, true, true]);
    }
}
