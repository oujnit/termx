//! Core domain types for feeds, tweets, profiles, and worker events.
use std::path::PathBuf;

use chrono::DateTime;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Viewer {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub handle: String,
    #[serde(default)]
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserProfile {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub handle: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub verified: bool,
    #[serde(default)]
    pub bio: String,
    #[serde(default)]
    pub followers_count: u64,
    #[serde(default)]
    pub following_count: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TweetMedia {
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub video_url: Option<String>,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tweet {
    pub id: String,
    #[serde(default)]
    pub conversation_id: String,
    #[serde(default)]
    pub author_id: String,
    #[serde(default)]
    pub author_name: String,
    #[serde(default)]
    pub author_handle: String,
    #[serde(default)]
    pub author_verified: bool,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub lang: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub translation: Option<String>,
    #[serde(default)]
    pub translation_source: Option<String>,
    #[serde(default)]
    pub reply_count: u64,
    #[serde(default)]
    pub retweet_count: u64,
    #[serde(default)]
    pub like_count: u64,
    #[serde(default)]
    pub view_count: u64,
    #[serde(default)]
    pub favorited: bool,
    #[serde(default)]
    pub bookmarked: bool,
    #[serde(default)]
    pub retweeted: bool,
    #[serde(default)]
    pub in_reply_to_id: Option<String>,
    #[serde(default)]
    pub in_reply_to_handle: Option<String>,
    #[serde(default)]
    pub reposted_by: Option<String>,
    #[serde(default)]
    pub quoted: Option<Box<Tweet>>,
    #[serde(default)]
    pub media: Vec<TweetMedia>,
    #[serde(default)]
    pub urls: Vec<String>,
}

impl Tweet {
    #[must_use]
    pub fn permalink(&self) -> String {
        if self.author_handle.is_empty() {
            format!("https://x.com/i/web/status/{}", self.id)
        } else {
            format!("https://x.com/{}/status/{}", self.author_handle, self.id)
        }
    }

    #[must_use]
    pub fn relative_time(&self) -> String {
        if self.created_at.is_empty() {
            return String::new();
        }
        // X created_at format: "Mon Dec 07 06:30:12 +0000 2026"
        let Ok(parsed) = DateTime::parse_from_str(&self.created_at, "%a %b %d %H:%M:%S %z %Y")
        else {
            return String::new();
        };
        let now = chrono::Utc::now();
        let secs = now.signed_duration_since(parsed.with_timezone(&chrono::Utc)).num_seconds();
        if secs < 60 {
            format!("{}s", secs.max(1))
        } else if secs < 3600 {
            format!("{}m", secs / 60)
        } else if secs < 86_400 {
            format!("{}h", secs / 3600)
        } else if secs < 86_400 * 7 {
            format!("{}d", secs / 86_400)
        } else {
            parsed.format("%m/%d").to_string()
        }
    }

    #[must_use]
    pub fn needs_chinese_translation(&self) -> bool {
        if self
            .translation
            .as_ref()
            .is_some_and(|t| !t.trim().is_empty())
        {
            return false;
        }
        let lang_lc = self.lang.to_ascii_lowercase();
        if matches!(
            lang_lc.as_str(),
            "zh" | "zh-cn" | "zh-tw" | "zh-hans" | "zh-hant" | "zxx" | "qme" | "qam" | "qct" | "qht" | "qst"
        ) {
            return false;
        }
        is_foreign_text(&self.text)
    }
}

fn is_cjk_han(ch: char) -> bool {
    matches!(
        ch as u32,
        0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0x20000..=0x2A6DF | 0xF900..=0xFAFF
    )
}

#[must_use]
pub fn is_foreign_text(raw: &str) -> bool {
    let mut alpha_total = 0_usize;
    let mut han_count = 0_usize;
    for token in raw.split_whitespace() {
        if token.starts_with("http://")
            || token.starts_with("https://")
            || token.starts_with('@')
        {
            continue;
        }
        let clean = token.trim_start_matches('#');
        for ch in clean.chars() {
            if is_cjk_han(ch) {
                han_count += 1;
                alpha_total += 1;
            } else if ch.is_alphabetic() {
                alpha_total += 1;
            }
        }
    }
    if alpha_total < 2 {
        return false;
    }
    // Skip posts that are already predominantly Chinese (including mixed CN + EN tech terms)
    han_count * 100 < alpha_total * 45
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_foreign_posts_while_skipping_chinese_and_mixed_posts() {
        assert!(is_foreign_text(
            "Nice effort! But it all comes back to business: he wants to sell his shoes."
        ));
        assert!(is_foreign_text("今日もいい天気ですね"));
        assert!(!is_foreign_text("在dy刷到一只啥猫"));
        assert!(!is_foreign_text("用 Rust 写 TUI 真的非常丝滑"));
        assert!(!is_foreign_text("https://x.com/someone/status/12345 @alice"));
    }
}

#[must_use]
pub fn format_compact_count(count: u64) -> String {
    if count >= 1_000_000 {
        format!("{:.1}M", count as f64 / 1_000_000.0)
    } else if count >= 10_000 {
        format!("{}K", count / 1_000)
    } else if count >= 1_000 {
        format!("{:.1}K", count as f64 / 1_000.0)
    } else {
        count.to_string()
    }
}

#[must_use]
pub fn sanitize_terminal_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\n' => out.push('\n'),
            '\t' => out.push_str("  "),
            '\r' => {}
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

#[must_use]
pub fn sanitize_terminal_line(text: &str) -> String {
    sanitize_terminal_text(text).replace('\n', " ")
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum FeedKind {
    ForYou,
    Following,
    Bookmarks,
    Mentions,
    Search(String),
    User(String),
}

impl FeedKind {
    #[must_use]
    pub fn storage_key(&self) -> String {
        match self {
            Self::ForYou => "feed:for_you".to_owned(),
            Self::Following => "feed:following".to_owned(),
            Self::Bookmarks => "feed:bookmarks".to_owned(),
            Self::Mentions => "feed:mentions".to_owned(),
            Self::Search(q) => format!("search:{}", q.trim().to_lowercase()),
            Self::User(u) => format!("user:{}", u.trim().trim_start_matches('@').to_lowercase()),
        }
    }

    #[must_use]
    pub fn title(&self) -> String {
        match self {
            Self::ForYou => "For You".to_owned(),
            Self::Following => "Following".to_owned(),
            Self::Bookmarks => "Bookmarks".to_owned(),
            Self::Mentions => "Mentions".to_owned(),
            Self::Search(q) => format!("? {q}"),
            Self::User(u) => format!("@{}", u.trim_start_matches('@')),
        }
    }

    #[must_use]
    pub const fn is_builtin(&self) -> bool {
        matches!(
            self,
            Self::ForYou | Self::Following | Self::Bookmarks | Self::Mentions
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StagedMedia {
    pub path: PathBuf,
    pub mime: String,
    pub label: String,
    pub size_bytes: u64,
    pub is_temp: bool,
}

#[derive(Clone, Debug)]
pub enum BridgeCommand {
    Ping,
    LoadFeed {
        feed: FeedKind,
        cursor: Option<String>,
        append: bool,
    },
    LoadThread {
        focal_id: String,
        cursor: Option<String>,
        append: bool,
    },
    ToggleLike {
        tweet_id: String,
        like: bool,
    },
    ToggleBookmark {
        tweet: Box<Tweet>,
        bookmark: bool,
    },
    ToggleRetweet {
        tweet_id: String,
        retweet: bool,
    },
    PostTweet {
        text: String,
        reply_to_id: Option<String>,
        quote_url: Option<String>,
        attachments: Vec<StagedMedia>,
    },
    FetchMedia {
        url: String,
    },
    TranslateTweet {
        tweet_id: String,
        text: String,
    },
    SearchLocal {
        query: String,
        request_id: u64,
    },
    SaveDraft {
        key: String,
        text: String,
    },
}

#[derive(Clone, Debug)]
pub enum WorkerEvent {
    CachedBootstrap {
        feeds: Vec<(FeedKind, Vec<Tweet>)>,
        media_paths: Vec<(String, PathBuf)>,
        drafts: Vec<(String, String)>,
    },
    BridgeStatus {
        connected: bool,
        signed_in: bool,
        viewer: Option<Viewer>,
        latency_ms: Option<u64>,
        message: Option<String>,
    },
    FeedLoaded {
        feed: FeedKind,
        tweets: Vec<Tweet>,
        bottom_cursor: Option<String>,
        profile: Option<UserProfile>,
        append: bool,
    },
    ThreadLoaded {
        focal_id: String,
        tweets: Vec<Tweet>,
        bottom_cursor: Option<String>,
        append: bool,
    },
    LikeConfirmed {
        tweet_id: String,
        favorited: bool,
    },
    LikeFailed {
        tweet_id: String,
        revert_to: bool,
        error: String,
    },
    BookmarkConfirmed {
        tweet_id: String,
        bookmarked: bool,
    },
    BookmarkFailed {
        tweet_id: String,
        revert_to: bool,
        error: String,
    },
    RetweetConfirmed {
        tweet_id: String,
        retweeted: bool,
    },
    RetweetFailed {
        tweet_id: String,
        revert_to: bool,
        error: String,
    },
    TweetPosted {
        tweet: Option<Tweet>,
        reply_to_id: Option<String>,
    },
    PostFailed {
        error: String,
    },
    MediaReady {
        url: String,
        path: PathBuf,
    },
    MediaFailed {
        url: String,
        error: String,
    },
    TweetTranslated {
        tweet_id: String,
        translation: String,
        source: String,
    },
    LocalSearchResults {
        query: String,
        request_id: u64,
        tweets: Vec<Tweet>,
    },
    Error(String),
}
