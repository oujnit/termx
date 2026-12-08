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
    pub avatar_url: String,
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
    pub author_avatar_url: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub lang: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub is_truncated: bool,
    #[serde(default)]
    pub possibly_sensitive: bool,
    #[serde(default)]
    pub sensitive_reason: Option<String>,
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
    pub liked_by_summary: Option<String>,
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
    pub fn formatted_local_time(&self) -> String {
        if self.created_at.is_empty() {
            return String::new();
        }
        let Ok(parsed) = DateTime::parse_from_str(&self.created_at, "%a %b %d %H:%M:%S %z %Y")
        else {
            return String::new();
        };
        parsed
            .with_timezone(&chrono::Local)
            .format("%Y-%m-%d %H:%M")
            .to_string()
    }

    #[must_use]
    pub fn translation_label(&self) -> String {
        let raw_src = self.translation_source.as_deref().unwrap_or("Grok").trim();
        let (engine, explicit_lang) = match raw_src.split_once(':') {
            Some((e, l)) => (e.trim(), Some(l.trim())),
            None => (raw_src, None),
        };
        let lang_zh = explicit_lang
            .and_then(resolve_language_name_zh)
            .or_else(|| resolve_language_name_zh(&self.lang))
            .or_else(|| detect_script_language_zh(&self.text));

        let is_grok = engine.is_empty()
            || engine.eq_ignore_ascii_case("grok")
            || engine.eq_ignore_ascii_case("x");

        match (is_grok, lang_zh) {
            (true, Some(l)) => format!("由 Grok 翻译自{l}"),
            (true, None) => "由 Grok 翻译".to_owned(),
            (false, Some(l)) => format!("翻译自{l}"),
            (false, None) => "自动翻译".to_owned(),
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

    #[must_use]
    pub fn effective_sensitive_media(&self) -> Option<(&str, Option<&str>)> {
        if !self.media.is_empty() && self.possibly_sensitive {
            return Some((self.id.as_str(), self.sensitive_reason.as_deref()));
        }
        if self.media.is_empty()
            && let Some(q) = &self.quoted
            && !q.media.is_empty()
            && q.possibly_sensitive
        {
            return Some((q.id.as_str(), q.sensitive_reason.as_deref()));
        }
        None
    }

    pub fn upgrade_from_fuller(&mut self, incoming: &Self) -> bool {
        let mut changed = false;
        if incoming.possibly_sensitive && !self.possibly_sensitive {
            self.possibly_sensitive = true;
            changed = true;
        }
        if self.sensitive_reason.is_none() && incoming.sensitive_reason.is_some() {
            self.sensitive_reason = incoming.sensitive_reason.clone();
            changed = true;
        }
        if self.author_avatar_url.is_empty() && !incoming.author_avatar_url.is_empty() {
            self.author_avatar_url = incoming.author_avatar_url.clone();
            changed = true;
        }
        let cur_len = self.text.chars().count();
        let new_len = incoming.text.chars().count();
        if new_len > cur_len || (self.is_truncated && !incoming.is_truncated && new_len > 0) {
            let much_longer = new_len > cur_len + 16;
            self.text = incoming.text.clone();
            self.is_truncated = incoming.is_truncated;
            if incoming.urls.len() > self.urls.len() {
                self.urls = incoming.urls.clone();
            }
            if incoming.media.len() > self.media.len() {
                self.media = incoming.media.clone();
            }
            if incoming
                .translation
                .as_ref()
                .is_some_and(|t| !t.trim().is_empty())
            {
                self.translation = incoming.translation.clone();
                self.translation_source = incoming.translation_source.clone();
            } else if much_longer {
                self.translation = None;
                self.translation_source = None;
            }
            changed = true;
        }
        match (&mut self.quoted, &incoming.quoted) {
            (Some(cur_q), Some(new_q)) if cur_q.id == new_q.id => {
                if cur_q.upgrade_from_fuller(new_q) {
                    changed = true;
                }
            }
            (None, Some(new_q)) => {
                self.quoted = Some(new_q.clone());
                changed = true;
            }
            _ => {}
        }
        changed
    }

    pub fn preserve_richer_text_from(&mut self, existing: &Self) {
        if self.author_avatar_url.is_empty() && !existing.author_avatar_url.is_empty() {
            self.author_avatar_url = existing.author_avatar_url.clone();
        }
        if self.liked_by_summary.is_none() && existing.liked_by_summary.is_some() {
            self.liked_by_summary = existing.liked_by_summary.clone();
        }
        if existing.possibly_sensitive {
            self.possibly_sensitive = true;
        }
        if self.sensitive_reason.is_none() && existing.sensitive_reason.is_some() {
            self.sensitive_reason = existing.sensitive_reason.clone();
        }
        if !existing.is_truncated && existing.text.chars().count() > self.text.chars().count() {
            self.text = existing.text.clone();
            self.is_truncated = false;
            if existing.urls.len() > self.urls.len() {
                self.urls = existing.urls.clone();
            }
            if existing.media.len() > self.media.len() {
                self.media = existing.media.clone();
            }
            if existing
                .translation
                .as_ref()
                .is_some_and(|t| !t.trim().is_empty())
            {
                self.translation = existing.translation.clone();
                self.translation_source = existing.translation_source.clone();
            }
        }
        if let (Some(self_q), Some(ex_q)) = (&mut self.quoted, &existing.quoted)
            && self_q.id == ex_q.id
        {
            self_q.preserve_richer_text_from(ex_q);
        }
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

    #[test]
    fn upgrades_truncated_tweets_and_preserves_full_text_on_refresh() {
        let mut short = Tweet {
            id: "42".to_owned(),
            text: "这是一段被截断的预览文本，当尝试调用 Codex 等".to_owned(),
            is_truncated: true,
            translation: Some("旧截断译文".to_owned()),
            quoted: Some(Box::new(Tweet {
                id: "99".to_owned(),
                text: "引用短预览".to_owned(),
                is_truncated: true,
                ..Tweet::default()
            })),
            ..Tweet::default()
        };

        let full = Tweet {
            id: "42".to_owned(),
            text: "这是一段被截断的预览文本，当尝试调用 Codex 等工具操作它时，完整长文后半段也被顺利拉取并展示了出来。".to_owned(),
            is_truncated: false,
            quoted: Some(Box::new(Tweet {
                id: "99".to_owned(),
                text: "引用短预览之后完整的被引用长推文全部内容。".to_owned(),
                is_truncated: false,
                ..Tweet::default()
            })),
            ..Tweet::default()
        };

        assert!(short.upgrade_from_fuller(&full));
        assert!(!short.is_truncated);
        assert_eq!(short.text, full.text);
        assert!(short.translation.is_none());
        assert_eq!(short.quoted.as_ref().unwrap().text, full.quoted.as_ref().unwrap().text);

        let mut incoming_short = Tweet {
            id: "42".to_owned(),
            text: "这是一段被截断的预览文本".to_owned(),
            is_truncated: true,
            ..Tweet::default()
        };
        incoming_short.preserve_richer_text_from(&short);
        assert_eq!(incoming_short.text, full.text);
        assert!(!incoming_short.is_truncated);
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
    Likes,
    LikedMe,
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
            Self::Likes => "feed:likes".to_owned(),
            Self::LikedMe => "feed:liked_me".to_owned(),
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
            Self::Likes => "Likes".to_owned(),
            Self::LikedMe => "Liked Me".to_owned(),
            Self::Mentions => "Mentions".to_owned(),
            Self::Search(q) => format!("? {q}"),
            Self::User(u) => format!("@{}", u.trim_start_matches('@')),
        }
    }

    #[must_use]
    pub const fn is_builtin(&self) -> bool {
        matches!(
            self,
            Self::ForYou
                | Self::Following
                | Self::Bookmarks
                | Self::Likes
                | Self::LikedMe
                | Self::Mentions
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
        skip_cache: bool,
    },
    LoadThread {
        focal_id: String,
        cursor: Option<String>,
        append: bool,
    },
    HydrateTweet {
        tweet_id: String,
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
    TweetHydrated {
        focal_id: String,
        tweets: Vec<Tweet>,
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

#[must_use]
pub fn resolve_language_name_zh(code: &str) -> Option<&'static str> {
    let trimmed = code.trim();
    if trimmed.is_empty() {
        return None;
    }
    // If X already returned a localized Chinese language label, match common ones or pass through
    let lower = trimmed.to_ascii_lowercase();
    let base = lower.split(['-', '_']).next().unwrap_or(lower.as_str());
    match lower.as_str() {
        "und" | "zxx" | "art" | "qme" | "qam" | "qct" | "qht" | "qst" | "zh" | "zh-cn"
        | "zh-tw" | "zh-hans" | "zh-hant" | "zh-hk" => return None,
        "英语" | "英文" => return Some("英语"),
        "日语" | "日文" => return Some("日语"),
        "韩语" | "韩文" | "朝鲜语" => return Some("韩语"),
        "法语" | "法文" => return Some("法语"),
        "德语" | "德文" => return Some("德语"),
        "西班牙语" => return Some("西班牙语"),
        "俄语" | "俄文" => return Some("俄语"),
        "葡萄牙语" => return Some("葡萄牙语"),
        "意大利语" => return Some("意大利语"),
        "阿拉伯语" => return Some("阿拉伯语"),
        _ => {}
    }

    match base {
        "en" => Some("英语"),
        "ja" | "jp" => Some("日语"),
        "ko" | "kr" => Some("韩语"),
        "fr" => Some("法语"),
        "de" => Some("德语"),
        "es" => Some("西班牙语"),
        "ru" => Some("俄语"),
        "pt" => Some("葡萄牙语"),
        "it" => Some("意大利语"),
        "ar" => Some("阿拉伯语"),
        "tr" => Some("土耳其语"),
        "vi" => Some("越南语"),
        "th" => Some("泰语"),
        "id" | "in" => Some("印尼语"),
        "ms" => Some("马来语"),
        "hi" => Some("印地语"),
        "nl" => Some("荷兰语"),
        "pl" => Some("波兰语"),
        "uk" => Some("乌克兰语"),
        "he" | "iw" => Some("希伯来语"),
        "fa" => Some("波斯语"),
        "sv" => Some("瑞典语"),
        "da" => Some("丹麦语"),
        "no" | "nb" | "nn" => Some("挪威语"),
        "fi" => Some("芬兰语"),
        "cs" => Some("捷克语"),
        "el" => Some("希腊语"),
        "hu" => Some("匈牙利语"),
        "ro" => Some("罗马尼亚语"),
        "bg" => Some("保加利亚语"),
        "tl" | "fil" => Some("菲律宾语"),
        "ur" => Some("乌尔都语"),
        "bn" => Some("孟加拉语"),
        "ta" => Some("泰米尔语"),
        "ca" => Some("加泰罗尼亚语"),
        "sr" => Some("塞尔维亚语"),
        "hr" => Some("克罗地亚语"),
        "sk" => Some("斯洛伐克语"),
        "lt" => Some("立陶宛语"),
        "lv" => Some("拉脱维亚语"),
        "et" => Some("爱沙尼亚语"),
        _ => None,
    }
}

fn detect_script_language_zh(text: &str) -> Option<&'static str> {
    let mut kana = 0_usize;
    let mut hangul = 0_usize;
    let mut cyrillic = 0_usize;
    let mut arabic = 0_usize;
    let mut thai = 0_usize;
    let mut hebrew = 0_usize;
    let mut devanagari = 0_usize;
    let mut greek = 0_usize;

    for ch in text.chars() {
        let u = ch as u32;
        if (0x3040..=0x30FF).contains(&u) || (0x31F0..=0x31FF).contains(&u) {
            kana += 1;
        } else if (0xAC00..=0xD7AF).contains(&u) || (0x1100..=0x11FF).contains(&u) {
            hangul += 1;
        } else if (0x0400..=0x04FF).contains(&u) {
            cyrillic += 1;
        } else if (0x0600..=0x06FF).contains(&u) {
            arabic += 1;
        } else if (0x0E00..=0x0E7F).contains(&u) {
            thai += 1;
        } else if (0x0590..=0x05FF).contains(&u) {
            hebrew += 1;
        } else if (0x0900..=0x097F).contains(&u) {
            devanagari += 1;
        } else if (0x0370..=0x03FF).contains(&u) {
            greek += 1;
        }
    }

    if kana >= 2 {
        Some("日语")
    } else if hangul >= 2 {
        Some("韩语")
    } else if cyrillic >= 3 {
        Some("俄语")
    } else if arabic >= 3 {
        Some("阿拉伯语")
    } else if thai >= 2 {
        Some("泰语")
    } else if hebrew >= 2 {
        Some("希伯来语")
    } else if devanagari >= 2 {
        Some("印地语")
    } else if greek >= 3 {
        Some("希腊语")
    } else {
        None
    }
}

#[cfg(test)]
mod lang_label_tests {
    use super::*;

    #[test]
    fn formats_grok_and_fallback_translation_source_labels() {
        let mut tw = Tweet {
            lang: "en".to_owned(),
            text: "Hello world".to_owned(),
            translation: Some("你好世界".to_owned()),
            translation_source: Some("Grok:en".to_owned()),
            ..Tweet::default()
        };
        assert_eq!(tw.translation_label(), "由 Grok 翻译自英语");

        // Legacy cached rows without `:lang` suffix fall back to `tweet.lang`
        tw.translation_source = Some("Grok".to_owned());
        tw.lang = "ja".to_owned();
        assert_eq!(tw.translation_label(), "由 Grok 翻译自日语");

        // `und` language tweets fall back to Unicode script detection
        tw.lang = "und".to_owned();
        tw.text = "おはようございます！今日もよろしくお願いします".to_owned();
        assert_eq!(tw.translation_label(), "由 Grok 翻译自日语");

        // Non-Grok fallback translation source
        tw.translation_source = Some("译:fr".to_owned());
        tw.text = "Bonjour tout le monde".to_owned();
        assert_eq!(tw.translation_label(), "翻译自法语");
    }
}
