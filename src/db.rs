use std::collections::HashSet;
use std::time::Instant;

use anyhow::Context;
use sha2::{Digest, Sha256};
use sqlx::{PgPool, SqlitePool, MySqlPool};
use sqlx::postgres::PgPoolOptions;
use sqlx::sqlite::SqlitePoolOptions;
use sqlx::mysql::MySqlPoolOptions;
use sqlx::sqlite::SqliteConnectOptions;
use std::str::FromStr;

use crate::aggregator::AggMap;
use crate::config::Config;
use crate::dimensions::Dimension;

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Backend { Sqlite, Postgres, Mysql }

pub enum Db {
    Sqlite(SqlitePool),
    Postgres(PgPool),
    Mysql(MySqlPool),
}

/// Where one run writes: which aggregates table, and which columns (in order).
/// The default dimensions use the original `aggregates` and `ingestions`
/// tables. Any other set gets its own aggregates table (made on first use) and
/// is tracked in `set_ingestions`.
pub struct Target {
    pub table: String,
    pub columns: Vec<Dimension>,
    default: bool,
}

impl Target {
    pub fn from_config(cfg: &Config) -> Self {
        let columns = cfg.dimensions.list().to_vec();
        if cfg.dimensions.is_default() {
            return Target { table: "aggregates".to_string(), columns, default: true };
        }
        // Same set in any order -> same table, so build the name in a fixed order.
        let mut name = String::from("aggregates");
        for d in Dimension::ALL {
            if columns.contains(&d) {
                name.push('_');
                name.push_str(d.name());
            }
        }
        // Elo buckets of different widths must not share a table.
        if columns.iter().any(|d| d.is_bucket()) {
            name.push_str(&format!("_b{}", cfg.bucket_size));
        }
        // Postgres and MySQL cap table names at 63/64 characters.
        if name.len() > 63 {
            let digest = hex::encode(Sha256::digest(name.as_bytes()));
            name = format!("aggregates_{}", &digest[..12]);
        }
        Target { table: name, columns, default: false }
    }

    pub fn is_default(&self) -> bool {
        self.default
    }
}

fn sql_type(d: Dimension) -> &'static str {
    match d {
        Dimension::Month | Dimension::EcoGroup | Dimension::Speed => "VARCHAR(16)",
        Dimension::EcoCode => "VARCHAR(8)",
        Dimension::Termination => "VARCHAR(32)",
        Dimension::Opening => "VARCHAR(255)",
        Dimension::WhiteBucket | Dimension::BlackBucket => "INTEGER",
    }
}

/// Placeholder for the n-th bound value (1-based).
fn ph(db: &Db, n: usize) -> String {
    match db {
        Db::Postgres(_) => format!("${}", n),
        _ => "?".to_string(),
    }
}

fn env_var(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_string())
}

fn detect_backend_from_url(url: &str) -> anyhow::Result<Backend> {
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("postgres://") || lower.starts_with("postgresql://") {
        Ok(Backend::Postgres)
    } else if lower.starts_with("sqlite:") {
        Ok(Backend::Sqlite)
    } else if lower.starts_with("mysql://") {
        Ok(Backend::Mysql)
    } else {
        anyhow::bail!("Unsupported DATABASE_URL scheme: {}", url);
    }
}

pub async fn connect_from_env() -> anyhow::Result<Db> {
    let url = env_var("DATABASE_URL", "");
    if url.is_empty() {
        anyhow::bail!("DATABASE_URL not set");
    }
    let backend = detect_backend_from_url(&url)?;
    let max = env_var("DB_MAX_CONNECTIONS", "10").parse::<u32>().unwrap_or(10);

    vprintln!("db: connecting ({:?}) ...", backend);
    let t0 = Instant::now();
    let db = match backend {
        Backend::Sqlite => {
            let options = SqliteConnectOptions::from_str(&url)?
                .create_if_missing(true);
            let pool = SqlitePoolOptions::new()
                .max_connections(max)
                .connect_with(options)
                .await
                .with_context(|| "connecting to SQLite")?;
            Db::Sqlite(pool)
        }
        Backend::Postgres => {
            let pool = PgPoolOptions::new()
                .max_connections(max)
                .connect(&url)
                .await
                .with_context(|| "connecting to Postgres")?;
            Db::Postgres(pool)
        }
        Backend::Mysql => {
            let pool = MySqlPoolOptions::new()
                .max_connections(max)
                .connect(&url)
                .await
                .with_context(|| "connecting to MySQL/TiDB")?;
            Db::Mysql(pool)
        }
    };
    vprintln!("db: connected in {:.3}s", t0.elapsed().as_secs_f64());
    Ok(db)
}

pub async fn run_migrations(db: &Db) -> anyhow::Result<()> {
    vprintln!("db:migrate: start");
    let t0 = Instant::now();
    match db {
        Db::Sqlite(pool) => sqlx::migrate!("./migrations").run(pool).await?,
        Db::Postgres(pool) => {
            // serialize migrations on PG to avoid race (cheap advisory lock)
            let mut conn = pool.acquire().await?;
            let lock_key: i64 = 0x4A_67_67_72_45_31;
            sqlx::query("SELECT pg_advisory_lock($1)").bind(lock_key).execute(&mut *conn).await?;
            let res = sqlx::migrate!("./migrations").run(&mut *conn).await;
            let _ = sqlx::query("SELECT pg_advisory_unlock($1)").bind(lock_key).execute(&mut *conn).await;
            res?;
        }
        Db::Mysql(pool) => {
            sqlx::migrate!("./migrations").run(pool).await?;
        }
    }
    vprintln!("db:migrate: done in {:.3}s", t0.elapsed().as_secs_f64());
    Ok(())
}

/// Create the aggregates table for a non-default target (no-op for the default).
pub async fn ensure_target(db: &Db, t: &Target) -> anyhow::Result<()> {
    if t.default {
        return Ok(());
    }
    let mut cols: Vec<String> = t
        .columns
        .iter()
        .map(|d| format!("{} {} NOT NULL", d.name(), sql_type(*d)))
        .collect();
    for c in ["games", "white_wins", "black_wins", "draws"] {
        cols.push(format!("{} BIGINT NOT NULL", c));
    }
    let key: Vec<&str> = t.columns.iter().map(|d| d.name()).collect();
    let ddl = format!(
        "CREATE TABLE IF NOT EXISTS {} ({}, PRIMARY KEY ({}))",
        t.table,
        cols.join(", "),
        key.join(", ")
    );
    vprintln!("db: ensure table {}", t.table);
    match db {
        Db::Sqlite(pool) => { sqlx::query(&ddl).execute(pool).await?; }
        Db::Postgres(pool) => { sqlx::query(&ddl).execute(pool).await?; }
        Db::Mysql(pool) => { sqlx::query(&ddl).execute(pool).await?; }
    }
    Ok(())
}

/* ---------- Ingestions (hash-based) ---------- */

pub async fn already_ingested_hashes(db: &Db, t: &Target) -> anyhow::Result<HashSet<String>> {
    let t0 = Instant::now();
    let sql = if t.default {
        "SELECT hash FROM ingestions WHERE status = 'success'".to_string()
    } else {
        format!(
            "SELECT hash FROM set_ingestions WHERE table_name = {} AND status = 'success'",
            ph(db, 1)
        )
    };
    let hashes: Vec<String> = match db {
        Db::Sqlite(pool) => {
            let mut q = sqlx::query_scalar::<_, String>(&sql);
            if !t.default { q = q.bind(&t.table); }
            q.fetch_all(pool).await?
        }
        Db::Postgres(pool) => {
            let mut q = sqlx::query_scalar::<_, String>(&sql);
            if !t.default { q = q.bind(&t.table); }
            q.fetch_all(pool).await?
        }
        Db::Mysql(pool) => {
            let mut q = sqlx::query_scalar::<_, String>(&sql);
            if !t.default { q = q.bind(&t.table); }
            q.fetch_all(pool).await?
        }
    };
    vprintln!("db:loaded ingested hashes = {} in {:.3}s", hashes.len(), t0.elapsed().as_secs_f64());
    Ok(hashes.into_iter().collect())
}

fn mark_start_sql(db: &Db, t: &Target) -> String {
    let (table, cols, key, n) = if t.default {
        ("ingestions", "hash, url, started_at, status", "hash", 3)
    } else {
        ("set_ingestions", "table_name, hash, url, started_at, status", "table_name, hash", 4)
    };
    let marks: Vec<String> = (1..=n).map(|i| ph(db, i)).collect();
    match db {
        Db::Mysql(_) => format!(
            "INSERT INTO {table} ({cols}) VALUES ({}, 'started') \
             ON DUPLICATE KEY UPDATE url = VALUES(url), started_at = VALUES(started_at), status = 'started'",
            marks.join(", ")
        ),
        _ => format!(
            "INSERT INTO {table} ({cols}) VALUES ({}, 'started') \
             ON CONFLICT ({key}) DO UPDATE SET \
             url = excluded.url, started_at = excluded.started_at, status = 'started'",
            marks.join(", ")
        ),
    }
}

pub async fn mark_ingestion_start(
    db: &Db, t: &Target, hash: &str, url: &str, started_iso: &str
) -> anyhow::Result<()> {
    vprintln!("db:mark start hash={} {}", &hash[0..8], url);
    let sql = mark_start_sql(db, t);
    match db {
        Db::Sqlite(pool) => {
            let mut q = sqlx::query(&sql);
            if !t.default { q = q.bind(&t.table); }
            q.bind(hash).bind(url).bind(started_iso).execute(pool).await?;
        }
        Db::Postgres(pool) => {
            let mut q = sqlx::query(&sql);
            if !t.default { q = q.bind(&t.table); }
            q.bind(hash).bind(url).bind(started_iso).execute(pool).await?;
        }
        Db::Mysql(pool) => {
            let mut q = sqlx::query(&sql);
            if !t.default { q = q.bind(&t.table); }
            q.bind(hash).bind(url).bind(started_iso).execute(pool).await?;
        }
    }
    Ok(())
}

/* ---------- Aggregates bulk upsert ---------- */
/// Written to `ingestions` in the same transaction as the aggregates, so the
/// counts and the "success" mark are saved together or not at all.
pub struct IngestionFinish<'a> {
    pub hash: &'a str,
    pub games: i64,
    pub duration_ms: i64,
    pub status: &'a str,
    pub finished_iso: &'a str,
}

fn finish_sql(db: &Db, t: &Target) -> String {
    let (table, filter) = if t.default {
        ("ingestions", format!("hash = {}", ph(db, 5)))
    } else {
        ("set_ingestions", format!("hash = {} AND table_name = {}", ph(db, 5), ph(db, 6)))
    };
    format!(
        "UPDATE {table} SET games = {}, duration_ms = {}, status = {}, finished_at = {} WHERE {filter}",
        ph(db, 1), ph(db, 2), ph(db, 3), ph(db, 4)
    )
}

pub async fn bulk_upsert_aggregates(
    db: &Db,
    t: &Target,
    map: &AggMap,
    cfg_chunk_size: usize,
    fin: &IngestionFinish<'_>,
) -> anyhow::Result<()> {
    vprintln!("db:upsert+finish table={} hash={} games={} dur_ms={} status={}", t.table, &fin.hash[0..8], fin.games, fin.duration_ms, fin.status);

    // Sorted so concurrent writers take row locks in the same order.
    let mut rows: Vec<_> = map.iter().collect();
    rows.sort_by(|(ka, _), (kb, _)| ka.0.cmp(&kb.0));

    let dim_cols: Vec<&str> = t.columns.iter().map(|d| d.name()).collect();
    let all_cols = format!("{}, games, white_wins, black_wins, draws", dim_cols.join(", "));
    let key_cols = dim_cols.join(", ");
    let n_cols = dim_cols.len() + 4;
    let finish = finish_sql(db, t);

    match db {
        // SQLite
        Db::Sqlite(pool) => {
            let max_sqlite_rows = (999 / n_cols).max(1); // SQLite's variable limit
            let chunk = cfg_chunk_size.min(max_sqlite_rows).max(1);
            vprintln!("db:upsert (sqlite) rows={} chunk={}", rows.len(), chunk);

            let t0 = std::time::Instant::now();
            let mut tx = pool.begin().await?;

            let one = format!("({})", vec!["?"; n_cols].join(","));
            for chunk_rows in rows.chunks(chunk) {
                let sql = format!(
                    "INSERT INTO {tbl} ({all_cols}) VALUES {values} \
                     ON CONFLICT ({key_cols}) DO UPDATE SET \
                     games = {tbl}.games + excluded.games, \
                     white_wins = {tbl}.white_wins + excluded.white_wins, \
                     black_wins = {tbl}.black_wins + excluded.black_wins, \
                     draws = {tbl}.draws + excluded.draws",
                    tbl = t.table,
                    values = vec![one.as_str(); chunk_rows.len()].join(",")
                );

                let mut q = sqlx::query(&sql);
                for (k, c) in chunk_rows {
                    for (d, v) in t.columns.iter().zip(&k.0) {
                        q = if d.is_bucket() {
                            q.bind(v.parse::<i64>().unwrap_or(0))
                        } else {
                            q.bind(v)
                        };
                    }
                    q = q
                        .bind(c.games as i64)
                        .bind(c.white_wins as i64)
                        .bind(c.black_wins as i64)
                        .bind(c.draws as i64);
                }
                q.execute(&mut *tx).await?;
            }
            let mut q = sqlx::query(&finish)
                .bind(fin.games).bind(fin.duration_ms).bind(fin.status).bind(fin.finished_iso).bind(fin.hash);
            if !t.default { q = q.bind(&t.table); }
            q.execute(&mut *tx).await?;
            tx.commit().await?;
            vprintln!("db:upsert (sqlite) done in {:.3}s", t0.elapsed().as_secs_f64());
        }

        // Postgres
        Db::Postgres(pool) => {
            use sqlx::{Postgres, QueryBuilder};
            let chunk = cfg_chunk_size.max(1);
            vprintln!("db:upsert (postgres) rows={} chunk={}", rows.len(), chunk);
            let t0 = std::time::Instant::now();

            let mut tx = pool.begin().await?;
            sqlx::query("SET LOCAL synchronous_commit = off").execute(&mut *tx).await?;

            for chunk_rows in rows.chunks(chunk) {
                let mut qb = QueryBuilder::<Postgres>::new(format!(
                    "INSERT INTO {} ({}) ",
                    t.table, all_cols
                ));
                qb.push_values(chunk_rows, |mut b, (k, c)| {
                    for (d, v) in t.columns.iter().zip(&k.0) {
                        if d.is_bucket() {
                            b.push_bind(v.parse::<i32>().unwrap_or(0));
                        } else {
                            b.push_bind(v);
                        }
                    }
                    b.push_bind(c.games as i64)
                        .push_bind(c.white_wins as i64)
                        .push_bind(c.black_wins as i64)
                        .push_bind(c.draws as i64);
                });
                qb.push(format!(
                    " ON CONFLICT ({key_cols}) DO UPDATE SET \
                     games = {tbl}.games + EXCLUDED.games, \
                     white_wins = {tbl}.white_wins + EXCLUDED.white_wins, \
                     black_wins = {tbl}.black_wins + EXCLUDED.black_wins, \
                     draws = {tbl}.draws + EXCLUDED.draws",
                    tbl = t.table
                ));
                qb.build().execute(&mut *tx).await?;
            }

            let mut q = sqlx::query(&finish)
                .bind(fin.games).bind(fin.duration_ms).bind(fin.status).bind(fin.finished_iso).bind(fin.hash);
            if !t.default { q = q.bind(&t.table); }
            q.execute(&mut *tx).await?;
            tx.commit().await?;
            vprintln!("db:upsert (postgres) done in {:.3}s", t0.elapsed().as_secs_f64());
        }

        // MySQL/TiDB
        Db::Mysql(pool) => {
            use sqlx::{MySql, QueryBuilder};
            let chunk = cfg_chunk_size.max(1);
            vprintln!("db:upsert (mysql) rows={} chunk={}", rows.len(), chunk);
            let t0 = std::time::Instant::now();

            let mut tx = pool.begin().await?;
            for chunk_rows in rows.chunks(chunk) {
                let mut qb = QueryBuilder::<MySql>::new(format!(
                    "INSERT INTO {} ({}) ",
                    t.table, all_cols
                ));
                qb.push_values(chunk_rows, |mut b, (k, c)| {
                    for (d, v) in t.columns.iter().zip(&k.0) {
                        if d.is_bucket() {
                            b.push_bind(v.parse::<i32>().unwrap_or(0));
                        } else {
                            b.push_bind(v);
                        }
                    }
                    b.push_bind(c.games as i64)
                        .push_bind(c.white_wins as i64)
                        .push_bind(c.black_wins as i64)
                        .push_bind(c.draws as i64);
                });
                qb.push(
                    " ON DUPLICATE KEY UPDATE \
                      games = games + VALUES(games), \
                      white_wins = white_wins + VALUES(white_wins), \
                      black_wins = black_wins + VALUES(black_wins), \
                      draws = draws + VALUES(draws)"
                );
                qb.build().execute(&mut *tx).await?;
            }

            let mut q = sqlx::query(&finish)
                .bind(fin.games).bind(fin.duration_ms).bind(fin.status).bind(fin.finished_iso).bind(fin.hash);
            if !t.default { q = q.bind(&t.table); }
            q.execute(&mut *tx).await?;
            tx.commit().await?;
            vprintln!("db:upsert (mysql) done in {:.3}s", t0.elapsed().as_secs_f64());
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dimensions::Dimensions;

    fn target(list: &str) -> Target {
        let mut cfg = Config::default();
        cfg.dimensions = Dimensions::parse(&format!("dimensions = {}", list)).unwrap();
        Target::from_config(&cfg)
    }

    #[test]
    fn default_uses_original_table() {
        assert_eq!(Target::from_config(&Config::default()).table, "aggregates");
        assert!(Target::from_config(&Config::default()).is_default());
    }

    #[test]
    fn default_in_another_order_uses_original_table() {
        let t = target(r#"["black_bucket", "white_bucket", "eco_group", "month"]"#);
        assert_eq!(t.table, "aggregates");
    }

    #[test]
    fn other_set_gets_its_own_table() {
        assert_eq!(target(r#"["speed", "month"]"#).table, "aggregates_month_speed");
        assert_eq!(
            target(r#"["month", "white_bucket"]"#).table,
            "aggregates_month_white_bucket_b200"
        );
    }

    #[test]
    fn same_set_in_any_order_is_one_table() {
        assert_eq!(
            target(r#"["speed", "month"]"#).table,
            target(r#"["month", "speed"]"#).table
        );
    }

    #[test]
    fn long_names_are_shortened() {
        let t = target(
            r#"["month","eco_group","speed","eco_code","opening","termination","white_bucket","black_bucket"]"#,
        );
        assert!(t.table.len() <= 63);
        assert!(t.table.starts_with("aggregates_"));
    }
}
