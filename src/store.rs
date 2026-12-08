//! Account-local persistent libSQL store for timelines, permanent bookmarks, drafts, and regex search.

use std::collections::HashSet;
use std::path::Path;

use anyhow::{Context, Result};
use libsql::{Builder, Connection, Database, params};
use regex::RegexBuilder;
use tokio::sync::Mutex;

use crate::model::Tweet;

const MAX_CACHED_TWEETS: i64 = 50_000;
const MAX_FEED_ITEMS: usize = 400;

pub struct Store {
    _db: Database,
    conn: Mutex<Connection>,
}

impl Store {
    pub async fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let db = Builder::new_local(path)
            .build()
            .await
            .with_context(|| format!("Failed to open libSQL database at {}", path.display()))?;
        let conn = db.connect()?;

        conn.execute_batch(
            "PRAGMA busy_timeout = 5000;
             CREATE TABLE IF NOT EXISTS tweets (
                 id TEXT PRIMARY KEY,
                 author_handle TEXT NOT NULL,
                 author_name TEXT NOT NULL,
                 text TEXT NOT NULL,
                 json TEXT NOT NULL,
                 bookmarked INTEGER NOT NULL DEFAULT 0,
                 updated_at INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_tweets_bookmarked_updated
                 ON tweets(bookmarked, updated_at DESC);
             CREATE TABLE IF NOT EXISTS feed_items (
                 feed_key TEXT NOT NULL,
                 seq INTEGER NOT NULL,
                 tweet_id TEXT NOT NULL,
                 PRIMARY KEY (feed_key, seq)
             );
             CREATE TABLE IF NOT EXISTS drafts (
                 draft_key TEXT PRIMARY KEY,
                 text TEXT NOT NULL,
                 updated_at INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS translations (
                 tweet_id TEXT PRIMARY KEY,
                 translation TEXT NOT NULL,
                 source TEXT NOT NULL,
                 updated_at INTEGER NOT NULL
             );",
        )
        .await?;

        #[cfg(unix)]
        if path.is_file() {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }

        Ok(Self {
            _db: db,
            conn: Mutex::new(conn),
        })
    }

    pub async fn load_feed(&self, feed_key: &str, limit: usize) -> Result<Vec<Tweet>> {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                "SELECT t.json
                 FROM feed_items f
                 JOIN tweets t ON t.id = f.tweet_id
                 WHERE f.feed_key = ?1
                 ORDER BY f.seq ASC
                 LIMIT ?2",
                params![feed_key, limit as i64],
            )
            .await?;

        let mut out = Vec::new();
        while let Some(row) = rows.next().await? {
            let raw: String = row.get(0)?;
            if let Ok(tw) = serde_json::from_str::<Tweet>(&raw) {
                out.push(tw);
            }
        }

        if out.is_empty() && feed_key == "feed:bookmarks" {
            let mut bm_rows = conn
                .query(
                    "SELECT json FROM tweets WHERE bookmarked = 1 ORDER BY updated_at DESC LIMIT ?1",
                    params![limit as i64],
                )
                .await?;
            while let Some(row) = bm_rows.next().await? {
                let raw: String = row.get(0)?;
                if let Ok(tw) = serde_json::from_str::<Tweet>(&raw) {
                    out.push(tw);
                }
            }
        }

        hydrate_translations_in_conn(&conn, &mut out).await;
        Ok(out)
    }

    pub async fn upsert_tweets(&self, tweets: &[Tweet]) -> Result<()> {
        if tweets.is_empty() {
            return Ok(());
        }
        let conn = self.conn.lock().await;
        let now = chrono::Utc::now().timestamp();
        conn.execute("BEGIN IMMEDIATE", ()).await?;
        if let Err(err) = upsert_tweets_in_tx(&conn, tweets, false, now).await {
            let _ = conn.execute("ROLLBACK", ()).await;
            return Err(err);
        }
        conn.execute("COMMIT", ()).await?;
        Ok(())
    }

    pub async fn save_feed(&self, feed_key: &str, tweets: &[Tweet], append: bool) -> Result<()> {
        if tweets.is_empty() {
            return Ok(());
        }
        let conn = self.conn.lock().await;
        let now = chrono::Utc::now().timestamp();
        let force_bookmark = feed_key == "feed:bookmarks";

        // Load existing tweet IDs for this feed so we can merge cleanly without duplicates
        let mut existing_ids = Vec::new();
        if let Ok(mut rows) = conn
            .query(
                "SELECT tweet_id FROM feed_items WHERE feed_key = ?1 ORDER BY seq ASC",
                params![feed_key],
            )
            .await
        {
            while let Ok(Some(row)) = rows.next().await {
                if let Ok(id) = row.get::<String>(0) {
                    existing_ids.push(id);
                }
            }
        }

        let mut merged_ids = Vec::with_capacity(tweets.len() + existing_ids.len());
        let mut seen = HashSet::new();
        if append {
            for id in existing_ids {
                if seen.insert(id.clone()) {
                    merged_ids.push(id);
                }
            }
            for tw in tweets {
                if seen.insert(tw.id.clone()) {
                    merged_ids.push(tw.id.clone());
                }
            }
        } else {
            for tw in tweets {
                if seen.insert(tw.id.clone()) {
                    merged_ids.push(tw.id.clone());
                }
            }
            for id in existing_ids {
                if seen.insert(id.clone()) {
                    merged_ids.push(id);
                }
            }
        }
        merged_ids.truncate(MAX_FEED_ITEMS);

        conn.execute("BEGIN IMMEDIATE", ()).await?;
        let step = async {
            upsert_tweets_in_tx(&conn, tweets, force_bookmark, now).await?;
            conn.execute(
                "DELETE FROM feed_items WHERE feed_key = ?1",
                params![feed_key],
            )
            .await?;
            for (idx, tid) in merged_ids.iter().enumerate() {
                conn.execute(
                    "INSERT INTO feed_items (feed_key, seq, tweet_id) VALUES (?1, ?2, ?3)",
                    params![feed_key, idx as i64, tid.as_str()],
                )
                .await?;
            }
            prune_excess_tweets(&conn).await?;
            Ok::<(), anyhow::Error>(())
        }
        .await;

        match step {
            Ok(()) => {
                conn.execute("COMMIT", ()).await?;
                Ok(())
            }
            Err(err) => {
                let _ = conn.execute("ROLLBACK", ()).await;
                Err(err)
            }
        }
    }

    pub async fn set_liked(&self, tweet_id: &str, liked: bool) -> Result<()> {
        self.mutate_cached_tweet(tweet_id, |tw| {
            if tw.favorited != liked {
                tw.favorited = liked;
                tw.like_count = if liked {
                    tw.like_count.saturating_add(1)
                } else {
                    tw.like_count.saturating_sub(1)
                };
            }
        })
        .await?;

        let conn = self.conn.lock().await;
        if liked {
            let mut ids = Vec::new();
            if let Ok(mut rows) = conn
                .query(
                    "SELECT tweet_id FROM feed_items WHERE feed_key = 'feed:likes' ORDER BY seq ASC",
                    (),
                )
                .await
            {
                while let Ok(Some(r)) = rows.next().await {
                    if let Ok(id) = r.get::<String>(0)
                        && id != tweet_id
                    {
                        ids.push(id);
                    }
                }
            }
            if !ids.is_empty() {
                ids.insert(0, tweet_id.to_owned());
                let _ = conn
                    .execute("DELETE FROM feed_items WHERE feed_key = 'feed:likes'", ())
                    .await;
                for (idx, tid) in ids.iter().take(MAX_FEED_ITEMS).enumerate() {
                    let _ = conn
                        .execute(
                            "INSERT INTO feed_items (feed_key, seq, tweet_id) VALUES ('feed:likes', ?1, ?2)",
                            params![idx as i64, tid.as_str()],
                        )
                        .await;
                }
            }
        } else {
            let _ = conn
                .execute(
                    "DELETE FROM feed_items WHERE feed_key = 'feed:likes' AND tweet_id = ?1",
                    params![tweet_id],
                )
                .await;
        }
        Ok(())
    }

    pub async fn set_retweeted(&self, tweet_id: &str, retweeted: bool) -> Result<()> {
        self.mutate_cached_tweet(tweet_id, |tw| {
            if tw.retweeted != retweeted {
                tw.retweeted = retweeted;
                tw.retweet_count = if retweeted {
                    tw.retweet_count.saturating_add(1)
                } else {
                    tw.retweet_count.saturating_sub(1)
                };
            }
        })
        .await
    }

    pub async fn set_bookmarked(&self, tweet: &Tweet, bookmarked: bool) -> Result<()> {
        let mut updated = tweet.clone();
        updated.bookmarked = bookmarked;
        let raw_json = serde_json::to_string(&updated)?;
        let now = chrono::Utc::now().timestamp();
        let bm_flag = i64::from(bookmarked);

        let conn = self.conn.lock().await;
        conn.execute(
            "INSERT INTO tweets (id, author_handle, author_name, text, json, bookmarked, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(id) DO UPDATE SET
                 json = excluded.json,
                 bookmarked = excluded.bookmarked,
                 updated_at = excluded.updated_at",
            params![
                updated.id.as_str(),
                updated.author_handle.as_str(),
                updated.author_name.as_str(),
                updated.text.as_str(),
                raw_json.as_str(),
                bm_flag,
                now
            ],
        )
        .await?;

        if bookmarked {
            let mut ids = vec![updated.id.clone()];
            if let Ok(mut rows) = conn
                .query(
                    "SELECT tweet_id FROM feed_items WHERE feed_key = 'feed:bookmarks' ORDER BY seq ASC",
                    (),
                )
                .await
            {
                while let Ok(Some(r)) = rows.next().await {
                    if let Ok(id) = r.get::<String>(0)
                        && id != updated.id
                    {
                        ids.push(id);
                    }
                }
            }
            conn.execute(
                "DELETE FROM feed_items WHERE feed_key = 'feed:bookmarks'",
                (),
            )
            .await?;
            for (idx, tid) in ids.iter().take(MAX_FEED_ITEMS).enumerate() {
                conn.execute(
                    "INSERT INTO feed_items (feed_key, seq, tweet_id) VALUES ('feed:bookmarks', ?1, ?2)",
                    params![idx as i64, tid.as_str()],
                )
                .await?;
            }
        } else {
            conn.execute(
                "DELETE FROM feed_items WHERE feed_key = 'feed:bookmarks' AND tweet_id = ?1",
                params![updated.id.as_str()],
            )
            .await?;
        }

        Ok(())
    }

    async fn mutate_cached_tweet<F>(&self, tweet_id: &str, f: F) -> Result<()>
    where
        F: FnOnce(&mut Tweet),
    {
        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                "SELECT json FROM tweets WHERE id = ?1",
                params![tweet_id],
            )
            .await?;
        let Some(row) = rows.next().await? else {
            return Ok(());
        };
        let raw: String = row.get(0)?;
        let Ok(mut tw) = serde_json::from_str::<Tweet>(&raw) else {
            return Ok(());
        };
        f(&mut tw);
        let new_json = serde_json::to_string(&tw)?;
        let bm = i64::from(tw.bookmarked);
        conn.execute(
            "UPDATE tweets SET json = ?1, bookmarked = ?2 WHERE id = ?3",
            params![new_json.as_str(), bm, tweet_id],
        )
        .await?;
        Ok(())
    }

    pub async fn save_draft(&self, key: &str, text: &str) -> Result<()> {
        let conn = self.conn.lock().await;
        if text.is_empty() {
            conn.execute("DELETE FROM drafts WHERE draft_key = ?1", params![key])
                .await?;
        } else {
            let now = chrono::Utc::now().timestamp();
            conn.execute(
                "INSERT INTO drafts (draft_key, text, updated_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(draft_key) DO UPDATE SET text = excluded.text, updated_at = excluded.updated_at",
                params![key, text, now],
            )
            .await?;
        }
        Ok(())
    }

    pub async fn load_all_drafts(&self) -> Result<Vec<(String, String)>> {
        let conn = self.conn.lock().await;
        let mut rows = conn.query("SELECT draft_key, text FROM drafts", ()).await?;
        let mut drafts = Vec::new();
        while let Some(row) = rows.next().await? {
            let k: String = row.get(0)?;
            let v: String = row.get(1)?;
            drafts.push((k, v));
        }
        Ok(drafts)
    }

    pub async fn save_translation(
        &self,
        tweet_id: &str,
        translation: &str,
        source: &str,
    ) -> Result<()> {
        let now = chrono::Utc::now().timestamp();
        {
            let conn = self.conn.lock().await;
            conn.execute(
                "INSERT INTO translations (tweet_id, translation, source, updated_at)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(tweet_id) DO UPDATE SET
                     translation = excluded.translation,
                     source = excluded.source,
                     updated_at = excluded.updated_at",
                params![tweet_id, translation, source, now],
            )
            .await?;
        }
        let tr_owned = translation.to_owned();
        let src_owned = source.to_owned();
        let _ = self
            .mutate_cached_tweet(tweet_id, |tw| {
                tw.translation = Some(tr_owned);
                tw.translation_source = Some(src_owned);
            })
            .await;
        Ok(())
    }

    pub async fn hydrate_translations(&self, tweets: &mut [Tweet]) {
        if tweets.is_empty() {
            return;
        }
        let conn = self.conn.lock().await;
        hydrate_translations_in_conn(&conn, tweets).await;
    }

    pub async fn search_regex(&self, pattern: &str, limit: usize) -> Result<Vec<Tweet>> {
        let trimmed = pattern.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        let smart_insensitive = !trimmed.chars().any(char::is_uppercase);
        let regex = RegexBuilder::new(trimmed)
            .case_insensitive(smart_insensitive)
            .size_limit(2 * 1024 * 1024)
            .build()?;

        let conn = self.conn.lock().await;
        let mut rows = conn
            .query(
                "SELECT author_handle, author_name, text, json
                 FROM tweets
                 ORDER BY bookmarked DESC, updated_at DESC
                 LIMIT 5000",
                (),
            )
            .await?;

        let mut results = Vec::new();
        while let Some(row) = rows.next().await? {
            let handle: String = row.get(0)?;
            let name: String = row.get(1)?;
            let text: String = row.get(2)?;
            let raw_json: String = row.get(3)?;
            let matched_primary =
                regex.is_match(&text) || regex.is_match(&handle) || regex.is_match(&name);
            if let Ok(tw) = serde_json::from_str::<Tweet>(&raw_json) {
                let matched_quote = tw
                    .quoted
                    .as_ref()
                    .is_some_and(|q| regex.is_match(&q.text) || regex.is_match(&q.author_handle));
                if matched_primary || matched_quote {
                    results.push(tw);
                    if results.len() >= limit {
                        break;
                    }
                }
            }
        }
        hydrate_translations_in_conn(&conn, &mut results).await;
        Ok(results)
    }
}

async fn upsert_tweets_in_tx(
    conn: &Connection,
    tweets: &[Tweet],
    force_bookmark: bool,
    now: i64,
) -> Result<()> {
    for tw in tweets {
        let mut item = tw.clone();
        if force_bookmark {
            item.bookmarked = true;
        }
        if let Ok(mut existing_rows) = conn
            .query(
                "SELECT json FROM tweets WHERE id = ?1",
                params![item.id.as_str()],
            )
            .await
            && let Ok(Some(row)) = existing_rows.next().await
            && let Ok(raw_old) = row.get::<String>(0)
            && let Ok(old_tw) = serde_json::from_str::<Tweet>(&raw_old)
        {
            if item.text.chars().count() > old_tw.text.chars().count() + 16
                && item.translation.is_none()
            {
                let _ = conn
                    .execute(
                        "DELETE FROM translations WHERE tweet_id = ?1",
                        params![item.id.as_str()],
                    )
                    .await;
            }
            if let (Some(new_q), Some(old_q)) = (&item.quoted, &old_tw.quoted)
                && new_q.id == old_q.id
                && new_q.text.chars().count() > old_q.text.chars().count() + 16
                && new_q.translation.is_none()
            {
                let _ = conn
                    .execute(
                        "DELETE FROM translations WHERE tweet_id = ?1",
                        params![new_q.id.as_str()],
                    )
                    .await;
            }
            item.preserve_richer_text_from(&old_tw);
        }
        if let Some(tr) = &item.translation
            && !tr.is_empty()
        {
            let src = item.translation_source.as_deref().unwrap_or("Grok");
            let _ = conn
                .execute(
                    "INSERT INTO translations (tweet_id, translation, source, updated_at)
                     VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT(tweet_id) DO UPDATE SET
                         translation = excluded.translation,
                         source = excluded.source,
                         updated_at = excluded.updated_at",
                    params![item.id.as_str(), tr.as_str(), src, now],
                )
                .await;
        }
        if let Some(q) = &item.quoted
            && let Some(tr) = &q.translation
            && !tr.is_empty()
        {
            let src = q.translation_source.as_deref().unwrap_or("Grok");
            let _ = conn
                .execute(
                    "INSERT INTO translations (tweet_id, translation, source, updated_at)
                     VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT(tweet_id) DO UPDATE SET
                         translation = excluded.translation,
                         source = excluded.source,
                         updated_at = excluded.updated_at",
                    params![q.id.as_str(), tr.as_str(), src, now],
                )
                .await;
        }
        let raw_json = serde_json::to_string(&item)?;
        let bm_flag = i64::from(item.bookmarked);
        conn.execute(
            "INSERT INTO tweets (id, author_handle, author_name, text, json, bookmarked, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(id) DO UPDATE SET
                 author_handle = excluded.author_handle,
                 author_name = excluded.author_name,
                 text = excluded.text,
                 json = excluded.json,
                 bookmarked = MAX(tweets.bookmarked, excluded.bookmarked),
                 updated_at = excluded.updated_at",
            params![
                item.id.as_str(),
                item.author_handle.as_str(),
                item.author_name.as_str(),
                item.text.as_str(),
                raw_json.as_str(),
                bm_flag,
                now
            ],
        )
        .await?;
    }
    Ok(())
}

async fn prune_excess_tweets(conn: &Connection) -> Result<()> {
    let mut rows = conn
        .query("SELECT COUNT(*) FROM tweets WHERE bookmarked = 0", ())
        .await?;
    let count: i64 = if let Some(r) = rows.next().await? {
        r.get(0)?
    } else {
        0
    };
    if count > MAX_CACHED_TWEETS {
        let excess = count - MAX_CACHED_TWEETS;
        conn.execute(
            "DELETE FROM tweets WHERE id IN (
                 SELECT id FROM tweets WHERE bookmarked = 0 ORDER BY updated_at ASC LIMIT ?1
             )",
            params![excess],
        )
        .await?;
    }
    Ok(())
}

async fn hydrate_translations_in_conn(conn: &Connection, tweets: &mut [Tweet]) {
    for tw in tweets {
        if tw.translation.is_none()
            && let Ok(mut r) = conn
                .query(
                    "SELECT translation, source FROM translations WHERE tweet_id = ?1",
                    params![tw.id.as_str()],
                )
                .await
            && let Ok(Some(row)) = r.next().await
            && let (Ok(tr), Ok(src)) = (row.get::<String>(0), row.get::<String>(1))
        {
            tw.translation = Some(tr);
            tw.translation_source = Some(src);
        }
        if let Some(q) = tw.quoted.as_mut()
            && q.translation.is_none()
            && let Ok(mut r) = conn
                .query(
                    "SELECT translation, source FROM translations WHERE tweet_id = ?1",
                    params![q.id.as_str()],
                )
                .await
            && let Ok(Some(row)) = r.next().await
            && let (Ok(tr), Ok(src)) = (row.get::<String>(0), row.get::<String>(1))
        {
            q.translation = Some(tr);
            q.translation_source = Some(src);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn saves_feeds_bookmarks_and_searches_regex() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("cache.sqlite3"))
            .await
            .unwrap();

        let t1 = Tweet {
            id: "1001".to_owned(),
            author_handle: "rustlang".to_owned(),
            author_name: "Rust".to_owned(),
            text: "Rust 1.98 brings fast terminal UIs".to_owned(),
            ..Tweet::default()
        };
        let t2 = Tweet {
            id: "1002".to_owned(),
            author_handle: "sxyazi".to_owned(),
            author_name: "Yazi".to_owned(),
            text: "Kitty graphics protocol inline images".to_owned(),
            ..Tweet::default()
        };

        store
            .save_feed("feed:for_you", &[t1.clone(), t2.clone()], false)
            .await
            .unwrap();
        let loaded = store.load_feed("feed:for_you", 10).await.unwrap();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].id, "1001");

        store.set_bookmarked(&t2, true).await.unwrap();
        let bms = store.load_feed("feed:bookmarks", 10).await.unwrap();
        assert_eq!(bms.len(), 1);
        assert_eq!(bms[0].id, "1002");
        assert!(bms[0].bookmarked);

        let hits = store.search_regex("kitty.*inline", 10).await.unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].author_handle, "sxyazi");
    }
}
