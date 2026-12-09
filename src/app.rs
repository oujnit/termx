//! Single-owner TUI application state machine and action reducer.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use ratatui::layout::Rect;
use yazi_term::event::{
    KeyCode, KeyEvent, KeyEventKind, Modifiers, MouseButton, MouseEvent, MouseEventKind,
};
use yazi_tty::{TTY, sequence::SetClipboard};

use crate::input::TextInput;
use crate::keymap::UserConfig;
use crate::media::{MediaSlot, MediaSource};
use crate::model::{
    BridgeCommand, FeedKind, StagedMedia, Tweet, UserProfile, Viewer, WorkerEvent,
    sanitize_terminal_line,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Focus {
    Sidebar,
    Timeline,
    Thread,
    Compose,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ComposeTarget {
    NewPost,
    Reply {
        tweet_id: String,
        author_handle: String,
        excerpt: String,
    },
    Quote {
        tweet_id: String,
        author_handle: String,
        permalink: String,
        excerpt: String,
    },
}

impl ComposeTarget {
    #[must_use]
    pub fn draft_key(&self) -> String {
        match self {
            Self::NewPost => "post:root".to_owned(),
            Self::Reply { tweet_id, .. } => format!("reply:{tweet_id}"),
            Self::Quote { tweet_id, .. } => format!("quote:{tweet_id}"),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct FeedView {
    pub tweets: Vec<Tweet>,
    pub bottom_cursor: Option<String>,
    pub loading: bool,
    pub loading_more: bool,
    pub force_top_on_load: bool,
    pub selected: usize,
    pub scroll_top: usize,
    pub scroll_line_offset: u16,
    pub last_viewport_height: u16,
    pub selected_card_height: u16,
    pub profile: Option<UserProfile>,
}

#[derive(Clone, Debug, Default)]
pub struct ThreadView {
    pub focal_id: String,
    pub tweets: Vec<Tweet>,
    pub bottom_cursor: Option<String>,
    pub loading: bool,
    pub loading_more: bool,
    pub selected: usize,
    pub scroll_top: usize,
    pub scroll_line_offset: u16,
    pub last_viewport_height: u16,
    pub selected_card_height: u16,
}

#[derive(Clone, Debug)]
pub enum Overlay {
    None,
    Command {
        input: TextInput,
        candidate_idx: usize,
    },
    LocalSearch {
        input: TextInput,
        editing: bool,
        results: Vec<Tweet>,
        selected: usize,
        scroll_top: usize,
        request_id: u64,
    },
    ImagePreview {
        sources: Vec<MediaSource>,
        index: usize,
        title_prefix: String,
        staged_mode: bool,
    },
    Help {
        filter: TextInput,
        editing: bool,
        scroll: u16,
    },
    Status,
}

pub const COMMAND_SPECS: &[(&str, &str)] = &[
    ("search ", "搜索 X 全网实时推文，例如 :search rust tui"),
    ("user ", "查看指定用户主页，例如 :user @karpathy"),
    ("post", "撰写新推文并通过 X 官方预填页发布"),
    ("reply", "回复当前选中推文并通过 X 官方预填回复框发布"),
    ("quote", "引用转发当前选中推文并通过 X 官方预填页发布"),
    ("intent", "重新在浏览器唤起上一次提交的 X 官方预填发帖或回复框"),
    ("paste", "将系统剪贴板里的截图或图片粘贴到待发框"),
    ("attach ", "添加本地图片文件至待发框，例如 :attach ~/pic.png"),
    ("clear-media", "清空当前待发框中的所有已挂载图片"),
    ("like", "点赞或取消点赞选中推文"),
    ("bookmark", "收藏或取消收藏选中推文"),
    ("retweet", "转推或取消转推选中推文"),
    ("translate", "翻译选中推文，或输入 :translate auto 切换全局自动翻译"),
    ("expand", "在当前位置展开或收起长推文与引用推文的完整全文"),
    ("sensitive", "显示或重新隐藏当前推文的敏感图片警告遮罩"),
    ("quoted", "在右侧分栏展开选中推文内部的被引用原帖"),
    ("video", "调用本机 IINA 播放器直接播放推文高清视频"),
    ("img", "复制当前推文的高清配图原图到系统剪贴板"),
    ("shot", "生成当前推文或回复连同上文原帖的 2x Retina 卡片截图并复制到剪贴板"),
    ("link", "复制当前选中帖子的 https://x.com/... 链接"),
    ("copy", "复制当前选中帖子的纯文本正文"),
    ("open", "在系统浏览器打开当前选中推文"),
    ("refresh", "回到顶部并刷新当前主页流或评论串"),
    ("home", "一键回到 For You 主页顶部并重新加载最新推荐流"),
    ("likes", "打开我点赞过的帖子列表"),
    ("liked", "查看别人对我的帖子点赞的通知流"),
    ("status", "查看 Chrome 桥接、登录账号与终端图形协议状态"),
    ("reload", "重新加载 config.lua 配置文件"),
    ("help", "打开快捷键与命令帮助"),
    ("quit", "退出 TermX"),
];

pub struct AppState {
    pub should_quit: bool,
    pub focus: Focus,
    pub last_content_focus: Focus,
    pub sidebar_visible: bool,
    pub feeds: Vec<FeedKind>,
    pub active_feed: usize,
    pub sidebar_cursor: usize,
    pub feed_views: BTreeMap<FeedKind, FeedView>,
    pub thread_stack: Vec<ThreadView>,
    pub overlay: Overlay,

    pub compose_target: ComposeTarget,
    pub compose_input: TextInput,
    pub compose_media: Vec<StagedMedia>,
    pub posting: bool,
    pub drafts: HashMap<String, String>,

    pub config: UserConfig,
    pub config_path: Option<PathBuf>,
    pub config_error: Option<String>,
    pub reload_requested: bool,

    pub bridge_connected: bool,
    pub signed_in: bool,
    pub viewer: Option<Viewer>,
    pub bridge_latency_ms: Option<u64>,
    pub status_message: Option<(String, Instant)>,

    pub terminal_bg: Option<[u8; 3]>,
    pub media_slots: Vec<MediaSlot>,
    pub media_paths: BTreeMap<String, PathBuf>,
    pub media_failures: BTreeMap<String, String>,

    pub auto_translate: bool,
    pub visible_untranslated: Vec<(String, String)>,
    pub requested_translations: HashSet<String>,
    pub hidden_translations: HashSet<String>,
    pub expanded_tweets: HashSet<String>,
    pub hydrating_tweets: HashSet<String>,
    pub hydrated_tweets: HashSet<String>,
    pub revealed_sensitive_media: HashSet<String>,

    pub sidebar_rect: Rect,
    pub timeline_rect: Rect,
    pub thread_rect: Rect,
    pub compose_rect: Rect,
    pub timeline_hitboxes: Vec<(Rect, usize)>,
    pub thread_hitboxes: Vec<(Rect, usize)>,
    pub timeline_quote_hitboxes: Vec<(Rect, usize)>,
    pub thread_quote_hitboxes: Vec<(Rect, usize)>,
    pub timeline_expand_hitboxes: Vec<(Rect, usize)>,
    pub thread_expand_hitboxes: Vec<(Rect, usize)>,
    pub timeline_sensitive_hitboxes: Vec<(Rect, usize)>,
    pub thread_sensitive_hitboxes: Vec<(Rect, usize)>,

    count_prefix: u32,
    pending_g: Option<Instant>,
    next_search_id: u64,
    spinner_step: usize,
    pending_copy_image_url: Option<String>,
    pending_card_tweet_id: Option<String>,
    last_intent_url: Option<String>,
    known_context_tweets: HashMap<String, Tweet>,
    tweet_ancestors: HashMap<String, Vec<String>>,
}

impl AppState {
    #[must_use]
    pub fn new(config: UserConfig, config_path: Option<PathBuf>) -> Self {
        let mut feeds = vec![
            FeedKind::ForYou,
            FeedKind::Following,
            FeedKind::Bookmarks,
            FeedKind::Likes,
            FeedKind::LikedMe,
            FeedKind::Mentions,
        ];
        for custom in &config.feeds {
            let trimmed = custom.trim();
            if trimmed.is_empty() {
                continue;
            }
            let kind = if trimmed.starts_with('@') {
                FeedKind::User(trimmed.trim_start_matches('@').to_owned())
            } else {
                FeedKind::Search(trimmed.to_owned())
            };
            if !feeds.contains(&kind) {
                feeds.push(kind);
            }
        }

        let mut feed_views = BTreeMap::new();
        for f in &feeds {
            let mut view = FeedView::default();
            if *f == FeedKind::ForYou {
                view.loading = true;
            }
            feed_views.insert(f.clone(), view);
        }

        let auto_translate = config.auto_translate;
        Self {
            should_quit: false,
            focus: Focus::Timeline,
            last_content_focus: Focus::Timeline,
            sidebar_visible: true,
            feeds,
            active_feed: 0,
            sidebar_cursor: 0,
            feed_views,
            thread_stack: Vec::new(),
            overlay: Overlay::None,
            compose_target: ComposeTarget::NewPost,
            compose_input: TextInput::new(),
            compose_media: Vec::new(),
            posting: false,
            drafts: HashMap::new(),
            config,
            config_path,
            config_error: None,
            reload_requested: false,
            bridge_connected: false,
            signed_in: false,
            viewer: None,
            bridge_latency_ms: None,
            status_message: None,
            terminal_bg: None,
            media_slots: Vec::new(),
            media_paths: BTreeMap::new(),
            media_failures: BTreeMap::new(),
            auto_translate,
            visible_untranslated: Vec::new(),
            requested_translations: HashSet::new(),
            hidden_translations: HashSet::new(),
            expanded_tweets: HashSet::new(),
            hydrating_tweets: HashSet::new(),
            hydrated_tweets: HashSet::new(),
            revealed_sensitive_media: HashSet::new(),
            sidebar_rect: Rect::default(),
            timeline_rect: Rect::default(),
            thread_rect: Rect::default(),
            compose_rect: Rect::default(),
            timeline_hitboxes: Vec::new(),
            thread_hitboxes: Vec::new(),
            timeline_quote_hitboxes: Vec::new(),
            thread_quote_hitboxes: Vec::new(),
            timeline_expand_hitboxes: Vec::new(),
            thread_expand_hitboxes: Vec::new(),
            timeline_sensitive_hitboxes: Vec::new(),
            thread_sensitive_hitboxes: Vec::new(),
            count_prefix: 0,
            pending_g: None,
            next_search_id: 1,
            spinner_step: 0,
            pending_copy_image_url: None,
            pending_card_tweet_id: None,
            last_intent_url: None,
            known_context_tweets: HashMap::new(),
            tweet_ancestors: HashMap::new(),
        }
    }

    #[must_use]
    pub fn current_feed_kind(&self) -> &FeedKind {
        &self.feeds[self.active_feed.min(self.feeds.len().saturating_sub(1))]
    }

    #[must_use]
    pub fn timeline_tweets(&self) -> &[Tweet] {
        self.feed_views
            .get(self.current_feed_kind())
            .map_or(&[], |v| v.tweets.as_slice())
    }

    #[must_use]
    pub fn timeline_selected(&self) -> usize {
        self.feed_views
            .get(self.current_feed_kind())
            .map_or(0, |v| v.selected)
    }

    #[must_use]
    pub fn focused_is_thread(&self) -> bool {
        !self.thread_stack.is_empty()
            && (self.focus == Focus::Thread
                || (self.focus == Focus::Compose && self.last_content_focus == Focus::Thread))
    }

    #[must_use]
    pub fn active_tweets(&self) -> &[Tweet] {
        if self.focused_is_thread()
            && let Some(thread) = self.thread_stack.last()
        {
            return &thread.tweets;
        }
        self.timeline_tweets()
    }

    #[must_use]
    pub fn selected_index(&self) -> usize {
        if self.focused_is_thread()
            && let Some(thread) = self.thread_stack.last()
        {
            return thread.selected;
        }
        self.timeline_selected()
    }

    #[must_use]
    pub fn selected_tweet(&self) -> Option<&Tweet> {
        let list = self.active_tweets();
        list.get(self.selected_index())
    }

    #[must_use]
    pub fn needs_animation(&self) -> bool {
        if self.posting || !self.hydrating_tweets.is_empty() {
            return true;
        }
        if self
            .thread_stack
            .last()
            .is_some_and(|t| t.loading || t.loading_more)
        {
            return true;
        }
        self.feed_views
            .get(self.current_feed_kind())
            .is_some_and(|v| v.loading || v.loading_more)
    }

    pub fn tick_animation(&mut self) {
        self.spinner_step = self.spinner_step.wrapping_add(1);
        if let Some((_, ts)) = &self.status_message
            && ts.elapsed() > Duration::from_secs(6)
        {
            self.status_message = None;
        }
        if let Some(t) = self.pending_g
            && t.elapsed() > Duration::from_secs(1)
        {
            self.pending_g = None;
        }
    }

    #[must_use]
    pub fn spinner_char(&self) -> &'static str {
        const FRAMES: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
        FRAMES[self.spinner_step % FRAMES.len()]
    }

    pub fn set_status(&mut self, msg: impl Into<String>) {
        let clean = sanitize_terminal_line(&msg.into());
        self.status_message = Some((clean, Instant::now()));
    }

    fn set_content_focus(&mut self, target: Focus) {
        self.focus = target;
        if matches!(target, Focus::Timeline | Focus::Thread) {
            self.last_content_focus = target;
        }
    }

    pub fn apply_reloaded_config(&mut self, path: &Path) {
        match UserConfig::load(path) {
            Ok(cfg) => {
                for custom in &cfg.feeds {
                    let trimmed = custom.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let kind = if trimmed.starts_with('@') {
                        FeedKind::User(trimmed.trim_start_matches('@').to_owned())
                    } else {
                        FeedKind::Search(trimmed.to_owned())
                    };
                    if !self.feeds.contains(&kind) {
                        self.feeds.push(kind.clone());
                        self.feed_views.entry(kind).or_default();
                    }
                }
                self.auto_translate = cfg.auto_translate;
                self.config = cfg;
                self.config_error = None;
                self.set_status("已重新加载 config.lua");
            }
            Err(err) => {
                let msg = sanitize_terminal_line(&format!("{err:#}"));
                self.config_error = Some(msg.clone());
                self.set_status(format!("配置错误，已保留旧配置: {msg}"));
            }
        }
    }

    #[must_use]
    pub fn request_visible_media(&self) -> Vec<BridgeCommand> {
        let mut cmds = Vec::new();
        for slot in &self.media_slots {
            if let crate::media::MediaSource::Url(url) = &slot.source
                && !self.media_paths.contains_key(url)
                && !self.media_failures.contains_key(url)
            {
                cmds.push(BridgeCommand::FetchMedia { url: url.clone() });
            }
        }
        cmds
    }

    pub fn request_visible_translations(&mut self) -> Vec<BridgeCommand> {
        if !self.auto_translate || !self.bridge_connected {
            return Vec::new();
        }
        let mut cmds = Vec::new();
        for (id, text) in &self.visible_untranslated {
            if self.requested_translations.insert(id.clone()) {
                cmds.push(BridgeCommand::TranslateTweet {
                    tweet_id: id.clone(),
                    text: text.clone(),
                });
                if cmds.len() >= 6 {
                    break;
                }
            }
        }
        cmds
    }

    #[allow(clippy::too_many_lines)]
    pub fn handle_worker_event(&mut self, event: WorkerEvent) -> Vec<BridgeCommand> {
        let mut out = Vec::new();
        match event {
            WorkerEvent::CachedBootstrap {
                feeds,
                media_paths,
                drafts,
            } => {
                for (url, path) in media_paths {
                    self.media_paths.insert(url, path);
                }
                for (k, v) in drafts {
                    self.drafts.insert(k, v);
                }
                if let Some(saved) = self.drafts.get(&self.compose_target.draft_key())
                    && self.compose_input.is_empty()
                {
                    self.compose_input.set_value(saved.clone());
                }
                for (kind, tweets) in feeds {
                    let view = self.feed_views.entry(kind).or_default();
                    if view.tweets.is_empty() {
                        view.tweets = tweets;
                    }
                }
            }
            WorkerEvent::BridgeStatus {
                connected,
                signed_in,
                viewer,
                latency_ms,
                message,
            } => {
                let newly_ready =
                    connected && signed_in && (!self.bridge_connected || !self.signed_in);
                self.bridge_connected = connected;
                self.signed_in = signed_in;
                if viewer.is_some() {
                    self.viewer = viewer;
                }
                if latency_ms.is_some() {
                    self.bridge_latency_ms = latency_ms;
                }
                if let Some(msg) = message {
                    self.set_status(msg);
                }
                if newly_ready {
                    self.requested_translations.clear();
                    let cur_feed = self.current_feed_kind().clone();
                    if let Some(v) = self.feed_views.get_mut(&cur_feed) {
                        v.loading = true;
                    }
                    out.push(BridgeCommand::LoadFeed {
                        feed: cur_feed,
                        cursor: None,
                        append: false,
                        skip_cache: true,
                    });
                }
            }
            WorkerEvent::FeedLoaded {
                feed,
                tweets,
                bottom_cursor,
                profile,
                append,
            } => {
                let feed_title = feed.title();
                let is_active_feed = *self.current_feed_kind() == feed;
                let mut refreshed_count = None;
                {
                    let view = self.feed_views.entry(feed).or_default();
                    let was_forced_refresh = view.force_top_on_load;
                    view.loading = false;
                    view.loading_more = false;
                    view.force_top_on_load = false;
                    if profile.is_some() {
                        view.profile = profile;
                    }
                    if bottom_cursor.is_some() || append || was_forced_refresh {
                        view.bottom_cursor = bottom_cursor;
                    }
                    if append {
                        for mut tw in tweets {
                            if let Some(existing) = view.tweets.iter_mut().find(|x| x.id == tw.id) {
                                tw.preserve_richer_text_from(existing);
                                *existing = tw;
                            } else {
                                view.tweets.push(tw);
                            }
                        }
                    } else if !tweets.is_empty() || view.tweets.is_empty() {
                        let prev_selected_id = if was_forced_refresh {
                            None
                        } else {
                            view.tweets.get(view.selected).map(|t| t.id.clone())
                        };
                        let prev_map: HashMap<String, Tweet> = view
                            .tweets
                            .iter()
                            .map(|t| (t.id.clone(), t.clone()))
                            .collect();
                        let mut merged = tweets;
                        for tw in &mut merged {
                            if let Some(old) = prev_map.get(&tw.id) {
                                tw.preserve_richer_text_from(old);
                            }
                        }
                        let loaded_len = merged.len();
                        view.tweets = merged;
                        if let Some(prev_id) = prev_selected_id
                            && let Some(pos) = view.tweets.iter().position(|t| t.id == prev_id)
                        {
                            view.selected = pos;
                        } else {
                            view.selected = 0;
                            view.scroll_top = 0;
                            view.scroll_line_offset = 0;
                        }
                        if was_forced_refresh && is_active_feed {
                            refreshed_count = Some(loaded_len);
                        }
                    }
                }
                if let Some(cnt) = refreshed_count {
                    self.set_status(format!("已刷新 {feed_title} · 加载 {cnt} 条最新推文"));
                }
            }
            WorkerEvent::ThreadLoaded {
                focal_id,
                tweets,
                bottom_cursor,
                append,
            } => {
                self.hydrating_tweets.remove(&focal_id);
                self.hydrated_tweets.insert(focal_id.clone());
                self.absorb_full_tweets_everywhere(&tweets);
                if !append {
                    self.record_thread_ancestors(&focal_id, &tweets);
                }
                if let Some(thread) = self
                    .thread_stack
                    .iter_mut()
                    .rev()
                    .find(|t| t.focal_id == focal_id)
                {
                    thread.loading = false;
                    thread.loading_more = false;
                    thread.bottom_cursor = bottom_cursor;
                    if append {
                        for tw in tweets {
                            if !thread.tweets.iter().any(|x| x.id == tw.id) {
                                thread.tweets.push(tw);
                            }
                        }
                    } else if !tweets.is_empty() {
                        thread.tweets = tweets;
                        if let Some(pos) = thread.tweets.iter().position(|t| t.id == focal_id) {
                            thread.selected = pos;
                            thread.scroll_line_offset = 0;
                        }
                    }
                }
                if self.pending_card_tweet_id.is_some() {
                    out.extend(self.try_complete_pending_card());
                }
            }
            WorkerEvent::TweetHydrated { focal_id, tweets } => {
                self.hydrating_tweets.remove(&focal_id);
                self.hydrated_tweets.insert(focal_id.clone());
                self.absorb_full_tweets_everywhere(&tweets);
                self.record_thread_ancestors(&focal_id, &tweets);
                if self.pending_card_tweet_id.is_some() {
                    out.extend(self.try_complete_pending_card());
                } else {
                    self.set_status("已展开完整帖子全文 · 再按 z 可收起");
                }
            }
            WorkerEvent::LikeConfirmed {
                tweet_id: _,
                favorited,
            } => {
                self.set_status(if favorited {
                    "已点赞 ♥"
                } else {
                    "已取消点赞"
                });
            }
            WorkerEvent::LikeFailed {
                tweet_id,
                revert_to,
                error,
            } => {
                self.mutate_tweet_everywhere(&tweet_id, |tw| {
                    if tw.favorited != revert_to {
                        tw.favorited = revert_to;
                        tw.like_count = if revert_to {
                            tw.like_count.saturating_add(1)
                        } else {
                            tw.like_count.saturating_sub(1)
                        };
                    }
                });
                self.set_status(format!("点赞失败: {error}"));
            }
            WorkerEvent::BookmarkConfirmed {
                tweet_id: _,
                bookmarked,
            } => {
                self.set_status(if bookmarked {
                    "已加入云端与本地永久书签 🔖"
                } else {
                    "已移除书签"
                });
            }
            WorkerEvent::BookmarkFailed {
                tweet_id,
                revert_to,
                error,
            } => {
                self.mutate_tweet_everywhere(&tweet_id, |tw| {
                    tw.bookmarked = revert_to;
                });
                self.set_status(format!("云端书签同步失败: {error}"));
            }
            WorkerEvent::RetweetConfirmed {
                tweet_id: _,
                retweeted,
            } => {
                self.set_status(if retweeted {
                    "已转推 🔁"
                } else {
                    "已取消转推"
                });
            }
            WorkerEvent::RetweetFailed {
                tweet_id,
                revert_to,
                error,
            } => {
                self.mutate_tweet_everywhere(&tweet_id, |tw| {
                    if tw.retweeted != revert_to {
                        tw.retweeted = revert_to;
                        tw.retweet_count = if revert_to {
                            tw.retweet_count.saturating_add(1)
                        } else {
                            tw.retweet_count.saturating_sub(1)
                        };
                    }
                });
                self.set_status(format!("转推失败: {error}"));
            }
            WorkerEvent::TweetPosted {
                tweet,
                reply_to_id,
            } => {
                self.posting = false;
                let draft_key = self.compose_target.draft_key();
                self.compose_input.clear();
                self.compose_media.clear();
                self.drafts.remove(&draft_key);
                out.push(BridgeCommand::SaveDraft {
                    key: draft_key,
                    text: String::new(),
                });
                self.compose_target = ComposeTarget::NewPost;
                let return_focus = if !self.thread_stack.is_empty() && reply_to_id.is_some() {
                    Focus::Thread
                } else {
                    self.last_content_focus
                };
                self.set_content_focus(return_focus);

                if let Some(created) = tweet {
                    if let Some(parent_id) = &reply_to_id {
                        self.mutate_tweet_everywhere(parent_id, |tw| {
                            tw.reply_count = tw.reply_count.saturating_add(1);
                        });
                        if let Some(thread) = self.thread_stack.last_mut() {
                            thread.tweets.push(created);
                            thread.selected = thread.tweets.len().saturating_sub(1);
                        }
                        self.set_status("回复已发布 ✓");
                    } else {
                        for kind in [FeedKind::ForYou, FeedKind::Following] {
                            if let Some(view) = self.feed_views.get_mut(&kind) {
                                view.tweets.insert(0, created.clone());
                            }
                        }
                        self.set_status("推文已发布 ✓");
                    }
                } else {
                    self.set_status("发布成功 ✓");
                }
            }
            WorkerEvent::PostFailed { error } => {
                self.posting = false;
                self.set_status(format!("发布失败: {error}"));
            }
            WorkerEvent::MediaReady { url, path } => {
                self.media_failures.remove(&url);
                self.media_paths.insert(url.clone(), path.clone());
                if self.pending_copy_image_url.as_deref() == Some(url.as_str()) {
                    self.pending_copy_image_url = None;
                    match crate::share_card::copy_image_file_to_clipboard(&path) {
                        Ok((w, h)) => {
                            self.set_status(format!(
                                "原图加载完成，已自动复制到剪贴板 · {w}x{h}"
                            ));
                        }
                        Err(err) => {
                            self.set_status(format!("复制图片失败: {err}"));
                        }
                    }
                }
                if self.pending_card_tweet_id.is_some() {
                    out.extend(self.try_complete_pending_card());
                }
            }
            WorkerEvent::MediaFailed { url, error } => {
                if self.pending_copy_image_url.as_deref() == Some(url.as_str()) {
                    self.pending_copy_image_url = None;
                    self.set_status(format!("原图下载失败，无法复制: {error}"));
                }
                self.media_failures.insert(url, error);
                if self.pending_card_tweet_id.is_some() {
                    out.extend(self.try_complete_pending_card());
                }
            }
            WorkerEvent::TweetTranslated {
                tweet_id,
                translation,
                source,
            } => {
                self.apply_translation_everywhere(&tweet_id, &translation, &source);
            }
            WorkerEvent::LocalSearchResults {
                query: _,
                request_id,
                tweets,
            } => {
                if let Overlay::LocalSearch {
                    results,
                    selected,
                    scroll_top,
                    request_id: active_req,
                    ..
                } = &mut self.overlay
                    && *active_req == request_id
                {
                    *results = tweets;
                    *selected = 0;
                    *scroll_top = 0;
                }
            }
            WorkerEvent::Error(err) => {
                for v in self.feed_views.values_mut() {
                    v.loading = false;
                    v.loading_more = false;
                }
                for t in &mut self.thread_stack {
                    t.loading = false;
                    t.loading_more = false;
                }
                self.hydrating_tweets.clear();
                self.set_status(err);
                if let Some(pending_id) = self.pending_card_tweet_id.clone() {
                    self.hydrated_tweets.insert(pending_id);
                    out.extend(self.try_complete_pending_card());
                }
            }
        }
        out
    }

    fn mutate_tweet_everywhere<F>(&mut self, tweet_id: &str, mut f: F)
    where
        F: FnMut(&mut Tweet),
    {
        for view in self.feed_views.values_mut() {
            for tw in &mut view.tweets {
                if tw.id == tweet_id {
                    f(tw);
                }
            }
        }
        for thread in &mut self.thread_stack {
            for tw in &mut thread.tweets {
                if tw.id == tweet_id {
                    f(tw);
                }
            }
        }
        if let Overlay::LocalSearch { results, .. } = &mut self.overlay {
            for tw in results {
                if tw.id == tweet_id {
                    f(tw);
                }
            }
        }
        if let Some(tw) = self.known_context_tweets.get_mut(tweet_id) {
            f(tw);
        }
    }

    fn absorb_full_tweets_everywhere(&mut self, incoming: &[Tweet]) {
        for full in incoming {
            self.hydrated_tweets.insert(full.id.clone());
            self.hydrating_tweets.remove(&full.id);
            self.apply_single_full_tweet(full);
            if let Some(full_q) = &full.quoted {
                self.apply_single_full_tweet(full_q);
            }
        }
    }

    fn apply_single_full_tweet(&mut self, full: &Tweet) {
        let mut grew_ids = Vec::new();
        let mut upgrade_one = |target: &mut Tweet| {
            if target.id == full.id && target.upgrade_from_fuller(full) {
                grew_ids.push(target.id.clone());
            }
            if let Some(q) = target.quoted.as_mut()
                && q.id == full.id
                && q.upgrade_from_fuller(full)
            {
                grew_ids.push(q.id.clone());
            }
        };

        for view in self.feed_views.values_mut() {
            for tw in &mut view.tweets {
                upgrade_one(tw);
            }
        }
        for thread in &mut self.thread_stack {
            for tw in &mut thread.tweets {
                upgrade_one(tw);
            }
        }
        if let Overlay::LocalSearch { results, .. } = &mut self.overlay {
            for tw in results {
                upgrade_one(tw);
            }
        }
        for tw in self.known_context_tweets.values_mut() {
            upgrade_one(tw);
        }
        for id in grew_ids {
            self.requested_translations.remove(&id);
        }
    }

    fn apply_translation_everywhere(&mut self, tweet_id: &str, translation: &str, source: &str) {
        let assign = |tw: &mut Tweet| {
            if tw.id == tweet_id {
                tw.translation = Some(translation.to_owned());
                tw.translation_source = Some(source.to_owned());
            }
            if let Some(q) = tw.quoted.as_mut()
                && q.id == tweet_id
            {
                q.translation = Some(translation.to_owned());
                q.translation_source = Some(source.to_owned());
            }
        };
        for view in self.feed_views.values_mut() {
            for tw in &mut view.tweets {
                assign(tw);
            }
        }
        for thread in &mut self.thread_stack {
            for tw in &mut thread.tweets {
                assign(tw);
            }
        }
        if let Overlay::LocalSearch { results, .. } = &mut self.overlay {
            for tw in results {
                assign(tw);
            }
        }
        for tw in self.known_context_tweets.values_mut() {
            assign(tw);
        }
    }

    fn toggle_or_trigger_selected_translation(&mut self) -> Vec<BridgeCommand> {
        let Some(tw) = self.selected_tweet().cloned() else {
            return Vec::new();
        };
        let has_main_tr = tw.translation.as_ref().is_some_and(|t| !t.is_empty());
        let has_quote_tr = tw
            .quoted
            .as_ref()
            .and_then(|q| q.translation.as_ref())
            .is_some_and(|t| !t.is_empty());

        if has_main_tr || has_quote_tr {
            if self.hidden_translations.contains(&tw.id) {
                self.hidden_translations.remove(&tw.id);
                if let Some(q) = &tw.quoted {
                    self.hidden_translations.remove(&q.id);
                }
                self.set_status("已切换为译文显示");
            } else {
                self.hidden_translations.insert(tw.id);
                if let Some(q) = &tw.quoted {
                    self.hidden_translations.insert(q.id.clone());
                }
                self.set_status("已切换为原文显示 · 再按 x 切回译文");
            }
            return Vec::new();
        }

        let mut cmds = Vec::new();
        if !tw.text.trim().is_empty() {
            self.hidden_translations.remove(&tw.id);
            self.requested_translations.insert(tw.id.clone());
            cmds.push(BridgeCommand::TranslateTweet {
                tweet_id: tw.id,
                text: tw.text,
            });
        }
        if let Some(q) = tw.quoted
            && !q.text.trim().is_empty()
        {
            self.hidden_translations.remove(&q.id);
            self.requested_translations.insert(q.id.clone());
            cmds.push(BridgeCommand::TranslateTweet {
                tweet_id: q.id,
                text: q.text,
            });
        }
        if !cmds.is_empty() {
            self.set_status("正在请求翻译…");
        }
        cmds
    }

    pub fn handle_paste(&mut self, text: &str) -> Vec<BridgeCommand> {
        let clean = crate::model::sanitize_terminal_text(text);
        match &mut self.overlay {
            Overlay::Command { input, .. } => {
                input.insert_str(&clean.replace('\n', " "));
                return Vec::new();
            }
            Overlay::LocalSearch {
                input,
                editing: true,
                request_id,
                ..
            } => {
                input.insert_str(&clean.replace('\n', " "));
                self.next_search_id = self.next_search_id.wrapping_add(1);
                *request_id = self.next_search_id;
                return vec![BridgeCommand::SearchLocal {
                    query: input.value().to_owned(),
                    request_id: *request_id,
                }];
            }
            Overlay::Help {
                filter,
                editing: true,
                ..
            } => {
                filter.insert_str(&clean.replace('\n', " "));
                return Vec::new();
            }
            Overlay::None => {}
            _ => return Vec::new(),
        }

        // Check if the pasted payload (e.g. Finder drag-and-drop or Cmd-C file paste)
        // resolves to one or more existing local image files!
        let image_paths = extract_pasted_image_paths(text);
        if !image_paths.is_empty() {
            if self.focus != Focus::Compose {
                if self.selected_tweet().is_some() {
                    self.begin_reply();
                } else {
                    self.begin_new_post();
                }
            }
            let mut added = 0_usize;
            for p in image_paths {
                if self.attach_local_image(&p).is_ok() {
                    added += 1;
                }
            }
            if added > 0 {
                self.set_status(format!(
                    "已添加 {added} 张图片 ({}/4) · Ctrl-O 预览 · Ctrl-D 移除",
                    self.compose_media.len()
                ));
            }
            return Vec::new();
        }

        if self.focus == Focus::Compose {
            self.compose_input.insert_str(&clean);
            return self.persist_active_draft();
        }
        Vec::new()
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent) -> Vec<BridgeCommand> {
        if !matches!(self.overlay, Overlay::None) {
            match mouse.kind {
                MouseEventKind::ScrollDown => return self.scroll_overlay(3),
                MouseEventKind::ScrollUp => return self.scroll_overlay(-3),
                _ => return Vec::new(),
            }
        }

        let col = mouse.column;
        let row = mouse.row;
        let in_rect = |r: Rect| {
            r.width > 0
                && r.height > 0
                && col >= r.x
                && col < r.x.saturating_add(r.width)
                && row >= r.y
                && row < r.y.saturating_add(r.height)
        };

        match mouse.kind {
            MouseEventKind::ScrollDown => {
                if self.sidebar_visible && in_rect(self.sidebar_rect) {
                    self.move_sidebar(1);
                    return Vec::new();
                }
                if in_rect(self.thread_rect) {
                    self.set_content_focus(Focus::Thread);
                    return self.move_active_selection(2);
                }
                if in_rect(self.timeline_rect) {
                    self.set_content_focus(Focus::Timeline);
                    return self.move_active_selection(2);
                }
            }
            MouseEventKind::ScrollUp => {
                if self.sidebar_visible && in_rect(self.sidebar_rect) {
                    self.move_sidebar(-1);
                    return Vec::new();
                }
                if in_rect(self.thread_rect) {
                    self.set_content_focus(Focus::Thread);
                    return self.move_active_selection(-2);
                }
                if in_rect(self.timeline_rect) {
                    self.set_content_focus(Focus::Timeline);
                    return self.move_active_selection(-2);
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if in_rect(self.compose_rect) {
                    self.focus = Focus::Compose;
                    return Vec::new();
                }
                if self.sidebar_visible && in_rect(self.sidebar_rect) {
                    self.focus = Focus::Sidebar;
                    let clicked_idx = usize::from(row.saturating_sub(self.sidebar_rect.y + 1));
                    if clicked_idx < self.feeds.len() {
                        self.sidebar_cursor = clicked_idx;
                        return self.activate_sidebar_selection();
                    }
                    return Vec::new();
                }
                if in_rect(self.thread_rect) {
                    self.set_content_focus(Focus::Thread);
                    if let Some((_, hit_idx)) = self
                        .thread_sensitive_hitboxes
                        .iter()
                        .copied()
                        .find(|(srect, _)| in_rect(*srect))
                    {
                        self.set_selected_index(hit_idx);
                        self.toggle_selected_sensitive_media();
                        return Vec::new();
                    }
                    if let Some((_, hit_idx)) = self
                        .thread_expand_hitboxes
                        .iter()
                        .copied()
                        .find(|(erect, _)| in_rect(*erect))
                    {
                        self.set_selected_index(hit_idx);
                        return self.toggle_expand_selected_tweet();
                    }
                    if let Some((_, hit_idx)) = self
                        .thread_quote_hitboxes
                        .iter()
                        .copied()
                        .find(|(qrect, _)| in_rect(*qrect))
                    {
                        self.set_selected_index(hit_idx);
                        return self.open_quoted_tweet_of_selected();
                    }
                    for (rect, idx) in self.thread_hitboxes.clone() {
                        if col >= rect.x
                            && col < rect.x.saturating_add(rect.width)
                            && row >= rect.y
                            && row < rect.y.saturating_add(rect.height)
                        {
                            self.set_selected_index(idx);
                            break;
                        }
                    }
                    return Vec::new();
                }
                if in_rect(self.timeline_rect) {
                    if row == self.timeline_rect.y {
                        return self.refresh_timeline_feed();
                    }
                    if let Some((_, hit_idx)) = self
                        .timeline_sensitive_hitboxes
                        .iter()
                        .copied()
                        .find(|(srect, _)| in_rect(*srect))
                    {
                        self.set_content_focus(Focus::Timeline);
                        self.set_timeline_selected(hit_idx);
                        self.toggle_selected_sensitive_media();
                        return Vec::new();
                    }
                    if let Some((_, hit_idx)) = self
                        .timeline_expand_hitboxes
                        .iter()
                        .copied()
                        .find(|(erect, _)| in_rect(*erect))
                    {
                        self.set_content_focus(Focus::Timeline);
                        self.set_timeline_selected(hit_idx);
                        return self.toggle_expand_selected_tweet();
                    }
                    if let Some((_, hit_idx)) = self
                        .timeline_quote_hitboxes
                        .iter()
                        .copied()
                        .find(|(qrect, _)| in_rect(*qrect))
                    {
                        self.set_content_focus(Focus::Timeline);
                        self.set_timeline_selected(hit_idx);
                        return self.open_quoted_tweet_of_selected();
                    }
                    let was_timeline = self.focus == Focus::Timeline;
                    let prev_sel = self.timeline_selected();
                    self.set_content_focus(Focus::Timeline);
                    let mut clicked_card = None;
                    for (rect, idx) in &self.timeline_hitboxes {
                        if col >= rect.x
                            && col < rect.x.saturating_add(rect.width)
                            && row >= rect.y
                            && row < rect.y.saturating_add(rect.height)
                        {
                            clicked_card = Some(*idx);
                            break;
                        }
                    }
                    if let Some(idx) = clicked_card {
                        self.set_timeline_selected(idx);
                        // Clicking an already-selected timeline tweet (or clicking while the
                        // right thread pane is already open) immediately opens/updates its thread!
                        if (was_timeline && prev_sel == idx) || !self.thread_stack.is_empty() {
                            return self.open_timeline_tweet_in_thread_pane();
                        }
                    }
                }
            }
            MouseEventKind::Down(MouseButton::Right) => {
                if in_rect(self.thread_rect) {
                    self.set_content_focus(Focus::Thread);
                    for (rect, idx) in &self.thread_hitboxes {
                        if col >= rect.x
                            && col < rect.x.saturating_add(rect.width)
                            && row >= rect.y
                            && row < rect.y.saturating_add(rect.height)
                        {
                            if let Some(thread) = self.thread_stack.last_mut() {
                                thread.selected = *idx;
                            }
                            self.begin_reply();
                            break;
                        }
                    }
                } else if in_rect(self.timeline_rect) {
                    self.set_content_focus(Focus::Timeline);
                    for (rect, idx) in &self.timeline_hitboxes {
                        if col >= rect.x
                            && col < rect.x.saturating_add(rect.width)
                            && row >= rect.y
                            && row < rect.y.saturating_add(rect.height)
                        {
                            self.set_timeline_selected(*idx);
                            self.begin_reply();
                            break;
                        }
                    }
                }
            }
            _ => {}
        }
        Vec::new()
    }

    #[allow(clippy::too_many_lines)]
    pub fn handle_key(&mut self, key: KeyEvent) -> Vec<BridgeCommand> {
        if key.kind == KeyEventKind::Release {
            return Vec::new();
        }

        if key.modifiers.contains(Modifiers::CONTROL) && matches!(key.code, KeyCode::Char('c' | 'C'))
        {
            if !matches!(self.overlay, Overlay::None) {
                self.overlay = Overlay::None;
                return Vec::new();
            }
            if self.focus == Focus::Compose {
                let cmds = self.persist_active_draft();
                self.focus = self.last_content_focus;
                return cmds;
            }
            self.should_quit = true;
            return Vec::new();
        }

        if key.code == KeyCode::Fn(4) {
            self.sidebar_visible = !self.sidebar_visible;
            if !self.sidebar_visible && self.focus == Focus::Sidebar {
                self.set_content_focus(Focus::Timeline);
            }
            return Vec::new();
        }

        if !matches!(self.overlay, Overlay::None) {
            return self.handle_overlay_key(key);
        }

        if self.focus == Focus::Compose {
            return self.handle_compose_key(key);
        }

        if key.modifiers.contains(Modifiers::CONTROL) && matches!(key.code, KeyCode::Char('r' | 'R'))
        {
            return self.refresh_active_view();
        }
        if key.modifiers.contains(Modifiers::CONTROL) && matches!(key.code, KeyCode::Char('f' | 'F'))
        {
            self.open_local_search();
            return Vec::new();
        }
        if (key.modifiers.contains(Modifiers::CONTROL)
            || key.modifiers.contains(Modifiers::SUPER)
            || key.modifiers.contains(Modifiers::ALT))
            && matches!(key.code, KeyCode::Char('v' | 'V'))
        {
            return self.paste_system_clipboard();
        }

        let mut utf8_buf = [0_u8; 4];
        let literal_char = key.text(&mut utf8_buf).and_then(|s| {
            let mut chars = s.chars();
            let first = chars.next()?;
            chars.next().is_none().then_some(first)
        });

        if self.pending_g.take().is_some() {
            if literal_char == Some('g') {
                self.count_prefix = 0;
                self.set_selected_index(0);
                return Vec::new();
            }
            if key.code == KeyCode::Escape {
                return Vec::new();
            }
        }

        if let Some(ch) = literal_char
            && ch.is_ascii_digit()
            && (ch != '0' || self.count_prefix > 0)
        {
            self.count_prefix = self
                .count_prefix
                .saturating_mul(10)
                .saturating_add(ch.to_digit(10).unwrap_or(0))
                .min(999);
            return Vec::new();
        }

        let count = self.take_count();

        match (key.code, literal_char) {
            (KeyCode::Tab, _) => {
                self.cycle_pane_focus();
                return Vec::new();
            }
            (_, Some(':')) => {
                self.overlay = Overlay::Command {
                    input: TextInput::new(),
                    candidate_idx: 0,
                };
                return Vec::new();
            }
            (_, Some('?')) => {
                self.overlay = Overlay::Help {
                    filter: TextInput::new(),
                    editing: false,
                    scroll: 0,
                };
                return Vec::new();
            }
            (_, Some('/')) => {
                self.open_local_search();
                return Vec::new();
            }
            (_, Some('[')) => {
                return self.cycle_feed(-1);
            }
            (_, Some(']')) => {
                return self.cycle_feed(1);
            }
            (KeyCode::Fn(5), _) => {
                return self.refresh_timeline_feed();
            }
            (_, Some('R')) => {
                return self.refresh_active_view();
            }
            (_, Some('c')) => {
                self.begin_new_post();
                return Vec::new();
            }
            (_, Some('q')) => {
                self.should_quit = true;
                return Vec::new();
            }
            _ => {}
        }

        if self.focus == Focus::Sidebar {
            return self.handle_sidebar_key(key, literal_char, count);
        }
        self.handle_content_key(key, literal_char, count)
    }

    fn cycle_pane_focus(&mut self) {
        let has_thread = !self.thread_stack.is_empty();
        let next = match (self.focus, self.sidebar_visible, has_thread) {
            (Focus::Sidebar, _, _) => Focus::Timeline,
            (Focus::Timeline, _, true) => Focus::Thread,
            (Focus::Timeline, true, false) => {
                self.sidebar_cursor = self.active_feed;
                Focus::Sidebar
            }
            (Focus::Timeline, false, false) => Focus::Timeline,
            (Focus::Thread, true, _) => {
                self.sidebar_cursor = self.active_feed;
                Focus::Sidebar
            }
            (Focus::Thread, false, _) => Focus::Timeline,
            (Focus::Compose, _, _) => self.last_content_focus,
        };
        self.set_content_focus(next);
    }

    fn handle_sidebar_key(
        &mut self,
        key: KeyEvent,
        literal: Option<char>,
        count: i32,
    ) -> Vec<BridgeCommand> {
        match (key.code, literal) {
            (KeyCode::Down, _) | (_, Some('j')) => {
                self.move_sidebar(count);
                Vec::new()
            }
            (KeyCode::Up, _) | (_, Some('k')) => {
                self.move_sidebar(-count);
                Vec::new()
            }
            (_, Some('G')) | (KeyCode::End, _) => {
                self.sidebar_cursor = self.feeds.len().saturating_sub(1);
                Vec::new()
            }
            (_, Some('g')) => {
                self.pending_g = Some(Instant::now());
                Vec::new()
            }
            (KeyCode::Home, _) => {
                self.sidebar_cursor = 0;
                Vec::new()
            }
            (KeyCode::Enter | KeyCode::Right, _) | (_, Some('l')) => {
                self.activate_sidebar_selection()
            }
            (_, Some('x' | 'd')) => {
                if let Some(kind) = self.feeds.get(self.sidebar_cursor)
                    && !kind.is_builtin()
                    && self.feeds.len() > 1
                {
                    let removed = self.feeds.remove(self.sidebar_cursor);
                    self.feed_views.remove(&removed);
                    if self.sidebar_cursor >= self.feeds.len() {
                        self.sidebar_cursor = self.feeds.len() - 1;
                    }
                    if self.active_feed >= self.feeds.len() {
                        self.active_feed = self.feeds.len() - 1;
                    }
                    self.set_status(format!("已关闭信息流 {}", removed.title()));
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    #[allow(clippy::too_many_lines)]
    fn handle_content_key(
        &mut self,
        key: KeyEvent,
        literal: Option<char>,
        count: i32,
    ) -> Vec<BridgeCommand> {
        match (key.code, literal) {
            (KeyCode::Down, _) | (_, Some('j')) => self.move_active_selection(count),
            (KeyCode::Up, _) | (_, Some('k')) => self.move_active_selection(-count),
            (KeyCode::PageDown, _) => self.move_active_selection(5),
            (KeyCode::PageUp, _) => self.move_active_selection(-5),
            (KeyCode::End, _) | (_, Some('G')) => {
                let last = self.active_tweets().len().saturating_sub(1);
                self.set_selected_index(last);
                self.maybe_load_more()
            }
            (KeyCode::Home, _) => {
                self.set_selected_index(0);
                Vec::new()
            }
            (_, Some('g')) => {
                self.pending_g = Some(Instant::now());
                Vec::new()
            }
            (KeyCode::Left, _) | (_, Some('h')) => {
                if self.focus == Focus::Thread {
                    if self.thread_stack.len() > 1 {
                        self.thread_stack.pop();
                    } else {
                        // Move focus back to center timeline while keeping right thread pane open!
                        self.set_content_focus(Focus::Timeline);
                    }
                } else if self.sidebar_visible {
                    self.sidebar_cursor = self.active_feed;
                    self.focus = Focus::Sidebar;
                }
                Vec::new()
            }
            (KeyCode::Escape, _) => {
                if self.focus == Focus::Thread {
                    self.thread_stack.pop();
                    if self.thread_stack.is_empty() {
                        self.set_content_focus(Focus::Timeline);
                    }
                } else if !self.thread_stack.is_empty() {
                    self.thread_stack.clear();
                } else if self.sidebar_visible {
                    self.sidebar_cursor = self.active_feed;
                    self.focus = Focus::Sidebar;
                }
                Vec::new()
            }
            (KeyCode::Enter | KeyCode::Right, _) => {
                if self.focus == Focus::Timeline {
                    self.open_timeline_tweet_in_thread_pane()
                } else {
                    self.drill_down_thread_reply()
                }
            }
            // Lowercase `l`, uppercase `L`, or `Space` all toggle Like!
            (_, Some('l' | 'L' | ' ')) => self.toggle_selected_like(),
            (_, Some('x')) => self.toggle_or_trigger_selected_translation(),
            (_, Some('X')) => {
                self.auto_translate = !self.auto_translate;
                self.set_status(if self.auto_translate {
                    "已开启外语推文自动双语翻译"
                } else {
                    "已关闭自动翻译 · 仍可按 x 单条翻译"
                });
                Vec::new()
            }
            (_, Some('b')) => self.toggle_selected_bookmark(),
            (_, Some('t')) => self.toggle_selected_retweet(),
            (_, Some('r' | 'i')) => {
                if self.selected_tweet().is_some() {
                    self.begin_reply();
                } else {
                    self.begin_new_post();
                }
                Vec::new()
            }
            (_, Some('Q')) => {
                self.begin_quote();
                Vec::new()
            }
            (_, Some('u')) => {
                if let Some(tw) = self.selected_tweet() {
                    let handle = tw.author_handle.clone();
                    if !handle.is_empty() {
                        return self.open_or_switch_feed(FeedKind::User(handle));
                    }
                }
                Vec::new()
            }
            (_, Some('e')) => self.open_quoted_tweet_of_selected(),
            (_, Some('z')) => self.toggle_expand_selected_tweet(),
            (_, Some('m' | 'M')) => {
                self.toggle_selected_sensitive_media();
                Vec::new()
            }
            (_, Some('v')) => {
                self.play_selected_video();
                Vec::new()
            }
            (_, Some('o')) => {
                self.open_image_preview();
                Vec::new()
            }
            (_, Some('O')) => self.reveal_selected_media_in_finder(),
            (_, Some('p')) => self.copy_selected_media_to_clipboard(),
            (_, Some('s' | 'S')) => self.copy_selected_tweet_card_to_clipboard(),
            // `w` opens the original tweet or video URL in the system browser
            (_, Some('w')) => {
                self.open_selected_in_browser();
                Vec::new()
            }
            (_, Some('y')) => {
                if let Some(tw) = self.selected_tweet() {
                    let showing_tr = !self.hidden_translations.contains(&tw.id)
                        && tw
                            .translation
                            .as_ref()
                            .is_some_and(|t| !t.trim().is_empty());
                    let text = if showing_tr {
                        tw.translation.clone().unwrap_or_else(|| tw.text.clone())
                    } else {
                        tw.text.clone()
                    };
                    copy_text_to_clipboard(&text);
                    self.set_status(if showing_tr {
                        "已复制当前译文到剪贴板"
                    } else {
                        "已复制推文原文到剪贴板"
                    });
                }
                Vec::new()
            }
            (_, Some('Y')) => {
                if let Some(tw) = self.selected_tweet() {
                    let url = tw.permalink();
                    copy_text_to_clipboard(&url);
                    self.set_status(format!("已复制链接: {url}"));
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn handle_compose_key(&mut self, key: KeyEvent) -> Vec<BridgeCommand> {
        if key.code == KeyCode::Escape {
            let cmds = self.persist_active_draft();
            if !matches!(self.compose_target, ComposeTarget::NewPost)
                && self.compose_input.is_empty()
                && self.compose_media.is_empty()
            {
                self.compose_target = ComposeTarget::NewPost;
            }
            self.focus = self.last_content_focus;
            self.set_status("已退出编辑并保留草稿");
            return cmds;
        }

        // Ctrl-V / Cmd-V / Alt-V reads system clipboard (images, file paths, or text)
        if (key.modifiers.contains(Modifiers::CONTROL)
            || key.modifiers.contains(Modifiers::SUPER)
            || key.modifiers.contains(Modifiers::ALT))
            && matches!(key.code, KeyCode::Char('v' | 'V'))
        {
            return self.paste_system_clipboard();
        }

        // Ctrl-O opens fullscreen HD preview of staged attachments
        if key.modifiers.contains(Modifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('o' | 'O'))
        {
            self.open_staged_media_preview();
            return Vec::new();
        }

        // Ctrl-D removes the last staged image attachment
        if key.modifiers.contains(Modifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('d' | 'D'))
        {
            self.pop_staged_media();
            return Vec::new();
        }

        if (key.modifiers.contains(Modifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('j' | 'J')))
            || (key.code == KeyCode::Enter && key.modifiers.contains(Modifiers::SHIFT))
        {
            self.compose_input.insert('\n');
            return self.persist_active_draft();
        }

        if (key.modifiers.contains(Modifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('s' | 'S')))
            || (key.code == KeyCode::Enter && self.config.enter_sends)
        {
            return self.submit_compose();
        }

        if key.code == KeyCode::Enter && !self.config.enter_sends {
            self.compose_input.insert('\n');
            return self.persist_active_draft();
        }

        apply_text_edit_key(&mut self.compose_input, &key);
        self.persist_active_draft()
    }

    #[allow(clippy::too_many_lines)]
    fn handle_overlay_key(&mut self, key: KeyEvent) -> Vec<BridgeCommand> {
        match &mut self.overlay {
            Overlay::None => Vec::new(),
            Overlay::Status => {
                if matches!(key.code, KeyCode::Escape | KeyCode::Enter)
                    || matches!(key.code, KeyCode::Char('q'))
                {
                    self.overlay = Overlay::None;
                }
                Vec::new()
            }
            Overlay::Help {
                filter,
                editing,
                scroll,
            } => {
                if *editing {
                    match key.code {
                        KeyCode::Escape => {
                            if !filter.is_empty() {
                                filter.clear();
                            }
                            *editing = false;
                        }
                        KeyCode::Enter => {
                            *editing = false;
                        }
                        _ => {
                            apply_text_edit_key(filter, &key);
                            *scroll = 0;
                        }
                    }
                    return Vec::new();
                }
                match key.code {
                    KeyCode::Escape | KeyCode::Char('q' | '?') => {
                        if !filter.is_empty() && key.code == KeyCode::Escape {
                            filter.clear();
                        } else {
                            self.overlay = Overlay::None;
                        }
                    }
                    KeyCode::Char('/') => {
                        *editing = true;
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        *scroll = scroll.saturating_add(1);
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        *scroll = scroll.saturating_sub(1);
                    }
                    KeyCode::PageDown => {
                        *scroll = scroll.saturating_add(8);
                    }
                    KeyCode::PageUp => {
                        *scroll = scroll.saturating_sub(8);
                    }
                    _ => {}
                }
                Vec::new()
            }
            Overlay::ImagePreview {
                sources,
                index,
                title_prefix: _,
                staged_mode,
            } => {
                let is_staged = *staged_mode;
                match key.code {
                    KeyCode::Escape | KeyCode::Char('q' | 'o') => {
                        self.overlay = Overlay::None;
                    }
                    KeyCode::Right | KeyCode::Char(']' | 'l' | 'j') => {
                        if *index + 1 < sources.len() {
                            *index += 1;
                        }
                    }
                    KeyCode::Left | KeyCode::Char('[' | 'h' | 'k') => {
                        *index = index.saturating_sub(1);
                    }
                    KeyCode::Char('d' | 'D') if is_staged => {
                        let remove_idx = (*index).min(self.compose_media.len().saturating_sub(1));
                        if remove_idx < self.compose_media.len() {
                            let removed = self.compose_media.remove(remove_idx);
                            if removed.is_temp {
                                let _ = std::fs::remove_file(&removed.path);
                            }
                            if self.compose_media.is_empty() {
                                self.overlay = Overlay::None;
                            } else {
                                sources.remove(remove_idx);
                                if *index >= sources.len() {
                                    *index = sources.len() - 1;
                                }
                            }
                            self.set_status("已移除该待发图片");
                        }
                    }
                    KeyCode::Char('p' | 'y') => {
                        let total = sources.len();
                        let cur_idx = *index;
                        if let Some(src) = sources.get(cur_idx).cloned() {
                            match src {
                                MediaSource::File(path) => {
                                    match crate::share_card::copy_image_file_to_clipboard(&path) {
                                        Ok((w, h)) => self.set_status(format!(
                                            "已复制第 {}/{total} 张图片到剪贴板 · {w}x{h}",
                                            cur_idx + 1
                                        )),
                                        Err(err) => {
                                            self.set_status(format!("复制图片失败: {err}"));
                                        }
                                    }
                                }
                                MediaSource::Url(url) => {
                                    return self.copy_media_url_to_clipboard(
                                        &url,
                                        cur_idx + 1,
                                        total,
                                    );
                                }
                            }
                        }
                    }
                    KeyCode::Char('O') => {
                        if let Some(src) = sources.get(*index).cloned() {
                            match src {
                                MediaSource::Url(url) => return self.reveal_url_in_finder(&url),
                                MediaSource::File(path) => {
                                    reveal_path(&path);
                                    self.set_status(format!(
                                        "已在文件管理器中定位: {}",
                                        path.display()
                                    ));
                                }
                            }
                        }
                    }
                    _ => {}
                }
                Vec::new()
            }
            Overlay::Command {
                input,
                candidate_idx,
            } => {
                match key.code {
                    KeyCode::Escape => {
                        self.overlay = Overlay::None;
                    }
                    KeyCode::Tab | KeyCode::Down => {
                        let matches = matching_commands(input.value());
                        if !matches.is_empty() {
                            let idx = *candidate_idx % matches.len();
                            input.set_value(matches[idx].0.to_owned());
                            *candidate_idx = (idx + 1) % matches.len();
                        }
                    }
                    KeyCode::Up => {
                        let matches = matching_commands(input.value());
                        if !matches.is_empty() {
                            *candidate_idx = candidate_idx
                                .checked_sub(1)
                                .unwrap_or(matches.len() - 1);
                            input.set_value(matches[*candidate_idx].0.to_owned());
                        }
                    }
                    KeyCode::Enter => {
                        let raw = input.value().trim().to_owned();
                        self.overlay = Overlay::None;
                        return self.execute_colon_command(&raw);
                    }
                    _ => {
                        apply_text_edit_key(input, &key);
                        *candidate_idx = 0;
                    }
                }
                Vec::new()
            }
            Overlay::LocalSearch {
                input,
                editing,
                results,
                selected,
                scroll_top: _,
                request_id,
            } => {
                if *editing {
                    match key.code {
                        KeyCode::Escape => {
                            if results.is_empty() {
                                self.overlay = Overlay::None;
                            } else {
                                *editing = false;
                            }
                        }
                        KeyCode::Enter | KeyCode::Down => {
                            if !results.is_empty() {
                                *editing = false;
                            }
                        }
                        _ => {
                            apply_text_edit_key(input, &key);
                            let q = input.value().to_owned();
                            self.next_search_id = self.next_search_id.wrapping_add(1);
                            *request_id = self.next_search_id;
                            let req_id = *request_id;
                            return vec![BridgeCommand::SearchLocal {
                                query: q,
                                request_id: req_id,
                            }];
                        }
                    }
                    return Vec::new();
                }

                match key.code {
                    KeyCode::Escape | KeyCode::Char('q') => {
                        self.overlay = Overlay::None;
                    }
                    KeyCode::Char('/' | 'i') => {
                        *editing = true;
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if *selected + 1 < results.len() {
                            *selected += 1;
                        }
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        *selected = selected.saturating_sub(1);
                    }
                    KeyCode::Enter => {
                        if let Some(tw) = results.get(*selected).cloned() {
                            self.overlay = Overlay::None;
                            return self.open_root_thread(tw);
                        }
                    }
                    _ => {}
                }
                Vec::new()
            }
        }
    }

    fn execute_colon_command(&mut self, raw: &str) -> Vec<BridgeCommand> {
        let cmd = raw.trim().trim_start_matches(':').trim();
        if cmd.is_empty() {
            return Vec::new();
        }
        if cmd == "q" || cmd == "quit" {
            self.should_quit = true;
            return Vec::new();
        }
        if cmd == "h" || cmd == "help" {
            self.overlay = Overlay::Help {
                filter: TextInput::new(),
                editing: false,
                scroll: 0,
            };
            return Vec::new();
        }
        if cmd == "status" {
            self.overlay = Overlay::Status;
            return vec![BridgeCommand::Ping];
        }
        if cmd == "reload" || cmd == "config reload" {
            self.reload_requested = true;
            return Vec::new();
        }
        if cmd == "refresh" || cmd == "r" {
            return self.refresh_active_view();
        }
        if cmd == "home" {
            self.active_feed = 0;
            self.sidebar_cursor = 0;
            return self.refresh_timeline_feed();
        }
        if cmd == "likes" {
            return self.open_or_switch_feed(FeedKind::Likes);
        }
        if cmd == "liked" || cmd == "liked-me" || cmd == "notifications" {
            return self.open_or_switch_feed(FeedKind::LikedMe);
        }
        if cmd == "post" {
            self.begin_new_post();
            return Vec::new();
        }
        if cmd == "reply" {
            self.begin_reply();
            return Vec::new();
        }
        if cmd == "quote" {
            self.begin_quote();
            return Vec::new();
        }
        if cmd == "intent" {
            if let Some(url) = self.last_intent_url.clone() {
                match try_open_url_in_system(&url) {
                    Ok(()) => {
                        self.set_status("已在浏览器重新打开上一次的 X 官方预填发帖框");
                    }
                    Err(err) => {
                        self.set_status(format!("打开浏览器失败: {err}"));
                    }
                }
            } else {
                self.set_status("暂无最近提交的预填发帖记录");
            }
            return Vec::new();
        }
        if cmd == "paste" {
            return self.paste_system_clipboard();
        }
        if cmd == "clear-media" {
            self.clear_all_staged_media();
            return Vec::new();
        }
        if cmd == "preview" {
            if !self.compose_media.is_empty() {
                self.open_staged_media_preview();
            } else {
                self.open_image_preview();
            }
            return Vec::new();
        }
        if cmd == "expand" {
            return self.toggle_expand_selected_tweet();
        }
        if cmd == "sensitive" || cmd == "nsfw" || cmd == "spoiler" {
            self.toggle_selected_sensitive_media();
            return Vec::new();
        }
        if let Some(rest) = cmd.strip_prefix("attach ") {
            let raw_path = rest.trim();
            if !raw_path.is_empty() {
                if self.focus != Focus::Compose {
                    if self.selected_tweet().is_some() {
                        self.begin_reply();
                    } else {
                        self.begin_new_post();
                    }
                }
                let expanded = expand_tilde_path(raw_path);
                match self.attach_local_image(&expanded) {
                    Ok(()) => self.set_status(format!(
                        "已挂载图片 ({}/4) · Ctrl-O 预览 · Ctrl-D 移除",
                        self.compose_media.len()
                    )),
                    Err(err) => self.set_status(format!("挂载图片失败: {err}")),
                }
            }
            return Vec::new();
        }
        if cmd == "like" {
            return self.toggle_selected_like();
        }
        if cmd == "bookmark" {
            return self.toggle_selected_bookmark();
        }
        if cmd == "retweet" {
            return self.toggle_selected_retweet();
        }
        if cmd == "open" {
            self.open_selected_in_browser();
            return Vec::new();
        }
        if cmd == "quoted" || cmd == "expand" {
            return self.open_quoted_tweet_of_selected();
        }
        if cmd == "video" || cmd == "play" {
            self.play_selected_video();
            return Vec::new();
        }
        if cmd == "img" || cmd == "copy-image" || cmd == "copy image" {
            return self.copy_selected_media_to_clipboard();
        }
        if cmd == "shot" || cmd == "card" || cmd == "screenshot" {
            return self.copy_selected_tweet_card_to_clipboard();
        }
        if cmd == "link" || cmd == "copy link" {
            if let Some(tw) = self.selected_tweet() {
                let url = tw.permalink();
                copy_text_to_clipboard(&url);
                self.set_status(format!("已复制帖子链接: {url}"));
            }
            return Vec::new();
        }
        if cmd == "copy" || cmd == "copy text" {
            if let Some(tw) = self.selected_tweet() {
                let text = tw.text.clone();
                copy_text_to_clipboard(&text);
                self.set_status("已复制推文正文到剪贴板");
            }
            return Vec::new();
        }
        if cmd == "translate" {
            return self.toggle_or_trigger_selected_translation();
        }
        if cmd == "translate auto" {
            self.auto_translate = !self.auto_translate;
            self.set_status(if self.auto_translate {
                "已开启外语推文自动双语翻译"
            } else {
                "已关闭自动翻译 · 仍可按 x 单条翻译"
            });
            return Vec::new();
        }
        if let Some(rest) = cmd.strip_prefix("search ") {
            let q = rest.trim();
            if !q.is_empty() {
                return self.open_or_switch_feed(FeedKind::Search(q.to_owned()));
            }
        }
        if let Some(rest) = cmd.strip_prefix("user ") {
            let h = rest.trim().trim_start_matches('@');
            if !h.is_empty() {
                return self.open_or_switch_feed(FeedKind::User(h.to_owned()));
            }
        }
        if let Some(h) = cmd.strip_prefix('@') {
            let clean = h.trim();
            if !clean.is_empty() {
                return self.open_or_switch_feed(FeedKind::User(clean.to_owned()));
            }
        }
        self.set_status(format!("未知命令: :{cmd}"));
        Vec::new()
    }

    fn take_count(&mut self) -> i32 {
        let n = if self.count_prefix == 0 {
            1
        } else {
            i32::try_from(self.count_prefix).unwrap_or(1)
        };
        self.count_prefix = 0;
        n
    }

    fn move_sidebar(&mut self, delta: i32) {
        if self.feeds.is_empty() {
            return;
        }
        let cur = i32::try_from(self.sidebar_cursor).unwrap_or(0);
        let max_idx = i32::try_from(self.feeds.len() - 1).unwrap_or(0);
        self.sidebar_cursor = usize::try_from((cur + delta).clamp(0, max_idx)).unwrap_or(0);
    }

    fn activate_sidebar_selection(&mut self) -> Vec<BridgeCommand> {
        let was_already_active = self.active_feed == self.sidebar_cursor;
        let kind = self.feeds[self.sidebar_cursor].clone();
        self.active_feed = self.sidebar_cursor;
        self.thread_stack.clear();
        self.set_content_focus(Focus::Timeline);
        let has_tweets = self
            .feed_views
            .get(&kind)
            .is_some_and(|v| !v.tweets.is_empty());
        if was_already_active && has_tweets {
            return self.refresh_timeline_feed();
        }
        let view = self.feed_views.entry(kind.clone()).or_default();
        if view.tweets.is_empty() && !view.loading {
            view.loading = true;
            return vec![BridgeCommand::LoadFeed {
                feed: kind,
                cursor: None,
                append: false,
                skip_cache: false,
            }];
        }
        Vec::new()
    }

    fn cycle_feed(&mut self, delta: i32) -> Vec<BridgeCommand> {
        if self.feeds.is_empty() {
            return Vec::new();
        }
        let len = i32::try_from(self.feeds.len()).unwrap_or(1);
        let cur = i32::try_from(self.active_feed).unwrap_or(0);
        let next = usize::try_from((cur + delta).rem_euclid(len)).unwrap_or(0);
        self.active_feed = next;
        self.sidebar_cursor = next;
        self.thread_stack.clear();
        if self.focus == Focus::Thread {
            self.set_content_focus(Focus::Timeline);
        }
        let kind = self.feeds[next].clone();
        let view = self.feed_views.entry(kind.clone()).or_default();
        if view.tweets.is_empty() && !view.loading {
            view.loading = true;
            return vec![BridgeCommand::LoadFeed {
                feed: kind,
                cursor: None,
                append: false,
                skip_cache: false,
            }];
        }
        Vec::new()
    }

    fn open_or_switch_feed(&mut self, kind: FeedKind) -> Vec<BridgeCommand> {
        let idx = if let Some(pos) = self.feeds.iter().position(|f| *f == kind) {
            pos
        } else {
            self.feeds.push(kind.clone());
            self.feeds.len() - 1
        };
        self.active_feed = idx;
        self.sidebar_cursor = idx;
        self.thread_stack.clear();
        self.set_content_focus(Focus::Timeline);
        let view = self.feed_views.entry(kind.clone()).or_default();
        view.loading = true;
        view.force_top_on_load = true;
        view.selected = 0;
        view.scroll_top = 0;
        view.scroll_line_offset = 0;
        vec![BridgeCommand::LoadFeed {
            feed: kind,
            cursor: None,
            append: false,
            skip_cache: false,
        }]
    }

    fn move_active_selection(&mut self, delta: i32) -> Vec<BridgeCommand> {
        let len = self.active_tweets().len();
        if len == 0 || delta == 0 {
            return Vec::new();
        }

        let step_lines = u16::try_from(delta.unsigned_abs().saturating_mul(4))
            .unwrap_or(4)
            .clamp(3, 24);

        if self.focused_is_thread() {
            if let Some(thread) = self.thread_stack.last_mut()
                && thread.last_viewport_height > 0
                && thread.selected_card_height > thread.last_viewport_height
            {
                let max_off = thread
                    .selected_card_height
                    .saturating_sub(thread.last_viewport_height);
                if delta > 0 && thread.scroll_line_offset < max_off {
                    thread.scroll_line_offset =
                        (thread.scroll_line_offset + step_lines).min(max_off);
                    return Vec::new();
                }
                if delta < 0 && thread.scroll_line_offset > 0 {
                    thread.scroll_line_offset =
                        thread.scroll_line_offset.saturating_sub(step_lines);
                    return Vec::new();
                }
            }
        } else {
            let kind = self.current_feed_kind().clone();
            if let Some(view) = self.feed_views.get_mut(&kind)
                && view.last_viewport_height > 0
                && view.selected_card_height > view.last_viewport_height
            {
                let max_off = view
                    .selected_card_height
                    .saturating_sub(view.last_viewport_height);
                if delta > 0 && view.scroll_line_offset < max_off {
                    view.scroll_line_offset = (view.scroll_line_offset + step_lines).min(max_off);
                    return Vec::new();
                }
                if delta < 0 && view.scroll_line_offset > 0 {
                    view.scroll_line_offset = view.scroll_line_offset.saturating_sub(step_lines);
                    return Vec::new();
                }
            }
        }

        let cur = i32::try_from(self.selected_index()).unwrap_or(0);
        let max_idx = i32::try_from(len - 1).unwrap_or(0);
        let next = usize::try_from((cur + delta).clamp(0, max_idx)).unwrap_or(0);
        self.set_selected_index(next);
        if delta > 0 {
            return self.maybe_load_more();
        }
        Vec::new()
    }

    pub fn set_timeline_selected(&mut self, idx: usize) {
        if let Some(view) = self.feed_views.get_mut(&self.current_feed_kind().clone())
            && !view.tweets.is_empty()
        {
            let clamped = idx.min(view.tweets.len() - 1);
            if view.selected != clamped {
                view.selected = clamped;
                view.scroll_line_offset = 0;
            }
        }
    }

    pub fn set_selected_index(&mut self, idx: usize) {
        if self.focused_is_thread() {
            if let Some(thread) = self.thread_stack.last_mut()
                && !thread.tweets.is_empty()
            {
                let clamped = idx.min(thread.tweets.len() - 1);
                if thread.selected != clamped {
                    thread.selected = clamped;
                    thread.scroll_line_offset = 0;
                }
            }
        } else {
            self.set_timeline_selected(idx);
        }
    }

    fn maybe_load_more(&mut self) -> Vec<BridgeCommand> {
        if self.focused_is_thread() {
            if let Some(thread) = self.thread_stack.last_mut()
                && !thread.loading
                && !thread.loading_more
                && thread.selected + 4 >= thread.tweets.len()
                && let Some(cursor) = thread.bottom_cursor.clone()
            {
                thread.loading_more = true;
                return vec![BridgeCommand::LoadThread {
                    focal_id: thread.focal_id.clone(),
                    cursor: Some(cursor),
                    append: true,
                }];
            }
            return Vec::new();
        }

        let kind = self.current_feed_kind().clone();
        if let Some(view) = self.feed_views.get_mut(&kind)
            && !view.loading
            && !view.loading_more
            && view.selected + 5 >= view.tweets.len()
            && let Some(cursor) = view.bottom_cursor.clone()
        {
            view.loading_more = true;
            return vec![BridgeCommand::LoadFeed {
                feed: kind,
                cursor: Some(cursor),
                append: true,
                skip_cache: true,
            }];
        }
        Vec::new()
    }

    fn refresh_active_view(&mut self) -> Vec<BridgeCommand> {
        if self.focused_is_thread()
            && let Some(thread) = self.thread_stack.last_mut()
        {
            thread.loading = true;
            thread.loading_more = false;
            thread.selected = 0;
            thread.scroll_top = 0;
            thread.scroll_line_offset = 0;
            let focal_id = thread.focal_id.clone();
            self.set_status("正在刷新当前帖子最新评论…");
            return vec![BridgeCommand::LoadThread {
                focal_id,
                cursor: None,
                append: false,
            }];
        }
        self.refresh_timeline_feed()
    }

    fn refresh_timeline_feed(&mut self) -> Vec<BridgeCommand> {
        self.thread_stack.clear();
        self.set_content_focus(Focus::Timeline);
        let kind = self.current_feed_kind().clone();
        if let Some(view) = self.feed_views.get_mut(&kind) {
            view.loading = true;
            view.loading_more = false;
            view.force_top_on_load = true;
            view.selected = 0;
            view.scroll_top = 0;
            view.scroll_line_offset = 0;
        }
        if !self.bridge_connected {
            self.set_status("当前未连接 Chrome 桥接，正在尝试自动重连…");
            return vec![
                BridgeCommand::Ping,
                BridgeCommand::LoadFeed {
                    feed: kind,
                    cursor: None,
                    append: false,
                    skip_cache: true,
                },
            ];
        }
        self.set_status(format!("正在刷新 {}，重新加载最新推文…", kind.title()));
        vec![BridgeCommand::LoadFeed {
            feed: kind,
            cursor: None,
            append: false,
            skip_cache: true,
        }]
    }

    fn open_timeline_tweet_in_thread_pane(&mut self) -> Vec<BridgeCommand> {
        let Some(tw) = self.timeline_tweets().get(self.timeline_selected()).cloned() else {
            return Vec::new();
        };
        if self.thread_stack.len() == 1 && self.thread_stack[0].focal_id == tw.id {
            self.set_content_focus(Focus::Thread);
            return Vec::new();
        }
        self.open_root_thread(tw)
    }

    fn open_root_thread(&mut self, tw: Tweet) -> Vec<BridgeCommand> {
        let focal_id = tw.id.clone();
        self.thread_stack.clear();
        self.thread_stack.push(ThreadView {
            focal_id: focal_id.clone(),
            tweets: vec![tw],
            loading: true,
            ..ThreadView::default()
        });
        self.set_content_focus(Focus::Thread);
        vec![BridgeCommand::LoadThread {
            focal_id,
            cursor: None,
            append: false,
        }]
    }

    fn drill_down_thread_reply(&mut self) -> Vec<BridgeCommand> {
        let Some(tw) = self
            .thread_stack
            .last()
            .and_then(|t| t.tweets.get(t.selected))
            .cloned()
        else {
            return Vec::new();
        };
        if self
            .thread_stack
            .last()
            .is_some_and(|t| t.focal_id == tw.id)
        {
            // Pressing Enter again on the focal tweet itself drills straight into its quoted tweet!
            if let Some(quoted) = tw.quoted {
                return self.push_subthread(*quoted);
            }
            return Vec::new();
        }
        self.push_subthread(tw)
    }

    fn push_subthread(&mut self, tw: Tweet) -> Vec<BridgeCommand> {
        if self
            .thread_stack
            .last()
            .is_some_and(|t| t.focal_id == tw.id)
        {
            self.set_content_focus(Focus::Thread);
            return Vec::new();
        }
        let focal_id = tw.id.clone();
        self.thread_stack.push(ThreadView {
            focal_id: focal_id.clone(),
            tweets: vec![tw],
            loading: true,
            ..ThreadView::default()
        });
        self.set_content_focus(Focus::Thread);
        vec![BridgeCommand::LoadThread {
            focal_id,
            cursor: None,
            append: false,
        }]
    }

    fn toggle_expand_selected_tweet(&mut self) -> Vec<BridgeCommand> {
        let Some(tw) = self.selected_tweet().cloned() else {
            return Vec::new();
        };

        let is_focal_in_thread = self.focused_is_thread()
            && self
                .thread_stack
                .last()
                .is_some_and(|t| t.focal_id == tw.id);

        if is_focal_in_thread {
            if self.bridge_connected && !self.hydrated_tweets.contains(&tw.id) {
                self.hydrating_tweets.insert(tw.id.clone());
                self.set_status("正在拉取完整原帖全文…");
                return vec![BridgeCommand::HydrateTweet { tweet_id: tw.id }];
            }
            self.set_status("当前详情原帖与引用内容已完整展开 · 按 j/k 可滚动阅读");
            return Vec::new();
        }

        if self.expanded_tweets.contains(&tw.id) {
            self.expanded_tweets.remove(&tw.id);
            if self.focused_is_thread() {
                if let Some(t) = self.thread_stack.last_mut() {
                    t.scroll_line_offset = 0;
                }
            } else if let Some(v) = self.feed_views.get_mut(&self.current_feed_kind().clone()) {
                v.scroll_line_offset = 0;
            }
            self.set_status("已收起长文");
            return Vec::new();
        }

        self.expanded_tweets.insert(tw.id.clone());
        let may_need_remote_full = tw.is_truncated
            || tw.quoted.as_ref().is_some_and(|q| q.is_truncated)
            || (!self.hydrated_tweets.contains(&tw.id)
                && (tw.text.chars().count() >= 130
                    || tw
                        .quoted
                        .as_ref()
                        .is_some_and(|q| q.text.chars().count() >= 130)));

        if self.bridge_connected
            && may_need_remote_full
            && !self.hydrating_tweets.contains(&tw.id)
        {
            self.hydrating_tweets.insert(tw.id.clone());
            self.set_status("已展开并正在同步完整全文…");
            return vec![BridgeCommand::HydrateTweet { tweet_id: tw.id }];
        }

        self.set_status("已展开完整内容 · 再按 z 收起");
        Vec::new()
    }

    fn open_quoted_tweet_of_selected(&mut self) -> Vec<BridgeCommand> {
        let Some(tw) = self.selected_tweet().cloned() else {
            return Vec::new();
        };
        let Some(quoted) = tw.quoted.clone() else {
            self.set_status("当前推文不包含引用推文");
            return Vec::new();
        };
        // If opened from the center timeline and the outer tweet isn't in thread_stack yet,
        // seed the outer tweet at depth #1 so pressing Left/Esc returns to the outer tweet!
        if self.focus == Focus::Timeline && self.thread_stack.is_empty() {
            self.thread_stack.push(ThreadView {
                focal_id: tw.id.clone(),
                tweets: vec![tw],
                ..ThreadView::default()
            });
        }
        self.set_status(format!("正在展开 @{} 的被引用原帖…", quoted.author_handle));
        self.push_subthread(*quoted)
    }

    fn play_selected_video(&mut self) {
        let Some(tw) = self.selected_tweet() else {
            return;
        };
        let found = tw
            .media
            .iter()
            .find_map(|m| m.video_url.as_ref().map(|u| (u.as_str(), m.kind.as_str(), tw.author_handle.as_str())))
            .or_else(|| {
                tw.quoted.as_ref().and_then(|q| {
                    q.media.iter().find_map(|m| {
                        m.video_url
                            .as_ref()
                            .map(|u| (u.as_str(), m.kind.as_str(), q.author_handle.as_str()))
                    })
                })
            });

        let Some((video_url, kind, author)) = found else {
            self.set_status("当前推文不包含可播放的视频或 GIF 动图");
            return;
        };

        let is_gif = kind == "gif";
        match launch_local_video_player(video_url, author, is_gif) {
            Ok(player_name) => {
                self.set_status(format!("已调用 {player_name} 硬件解码播放 @{author} 的视频"));
            }
            Err(err) => {
                open_url_in_system(video_url);
                self.set_status(format!("{err} · 已回退使用浏览器播放"));
            }
        }
    }

    fn toggle_selected_like(&mut self) -> Vec<BridgeCommand> {
        let Some(tw) = self.selected_tweet().cloned() else {
            return Vec::new();
        };
        let tweet_id = tw.id.clone();
        let next_like = !tw.favorited;
        self.mutate_tweet_everywhere(&tweet_id, |item| {
            item.favorited = next_like;
            item.like_count = if next_like {
                item.like_count.saturating_add(1)
            } else {
                item.like_count.saturating_sub(1)
            };
        });

        let mut updated_tw = tw;
        updated_tw.favorited = next_like;
        updated_tw.like_count = if next_like {
            updated_tw.like_count.saturating_add(1)
        } else {
            updated_tw.like_count.saturating_sub(1)
        };
        if let Some(likes_view) = self.feed_views.get_mut(&FeedKind::Likes)
            && !likes_view.tweets.is_empty()
        {
            if next_like {
                if !likes_view.tweets.iter().any(|x| x.id == tweet_id) {
                    likes_view.tweets.insert(0, updated_tw);
                }
            } else {
                likes_view.tweets.retain(|x| x.id != tweet_id);
                if likes_view.selected >= likes_view.tweets.len() && !likes_view.tweets.is_empty() {
                    likes_view.selected = likes_view.tweets.len() - 1;
                }
            }
        }

        vec![BridgeCommand::ToggleLike {
            tweet_id,
            like: next_like,
        }]
    }

    fn toggle_selected_bookmark(&mut self) -> Vec<BridgeCommand> {
        let Some(tw) = self.selected_tweet().cloned() else {
            return Vec::new();
        };
        let tweet_id = tw.id.clone();
        let next_bm = !tw.bookmarked;
        self.mutate_tweet_everywhere(&tweet_id, |item| {
            item.bookmarked = next_bm;
        });

        let mut updated_tw = tw;
        updated_tw.bookmarked = next_bm;
        if let Some(bm_view) = self.feed_views.get_mut(&FeedKind::Bookmarks) {
            if next_bm {
                if !bm_view.tweets.iter().any(|x| x.id == tweet_id) {
                    bm_view.tweets.insert(0, updated_tw.clone());
                }
            } else {
                bm_view.tweets.retain(|x| x.id != tweet_id);
                if bm_view.selected >= bm_view.tweets.len() && !bm_view.tweets.is_empty() {
                    bm_view.selected = bm_view.tweets.len() - 1;
                }
            }
        }

        vec![BridgeCommand::ToggleBookmark {
            tweet: Box::new(updated_tw),
            bookmark: next_bm,
        }]
    }

    fn toggle_selected_retweet(&mut self) -> Vec<BridgeCommand> {
        let Some(tw) = self.selected_tweet() else {
            return Vec::new();
        };
        let tweet_id = tw.id.clone();
        let next_rt = !tw.retweeted;
        self.mutate_tweet_everywhere(&tweet_id, |item| {
            item.retweeted = next_rt;
            item.retweet_count = if next_rt {
                item.retweet_count.saturating_add(1)
            } else {
                item.retweet_count.saturating_sub(1)
            };
        });
        vec![BridgeCommand::ToggleRetweet {
            tweet_id,
            retweet: next_rt,
        }]
    }

    fn switch_compose_target(&mut self, target: ComposeTarget) {
        if matches!(self.focus, Focus::Timeline | Focus::Thread) {
            self.last_content_focus = self.focus;
        }
        let prev_key = self.compose_target.draft_key();
        let prev_val = self.compose_input.value().to_owned();
        if prev_val.is_empty() {
            self.drafts.remove(&prev_key);
        } else {
            self.drafts.insert(prev_key, prev_val);
        }

        let new_key = target.draft_key();
        let saved = self.drafts.get(&new_key).cloned().unwrap_or_default();
        self.compose_target = target;
        self.compose_input.set_value(saved);
        self.focus = Focus::Compose;
    }

    fn begin_new_post(&mut self) {
        self.switch_compose_target(ComposeTarget::NewPost);
    }

    fn begin_reply(&mut self) {
        let Some(tw) = self.selected_tweet().cloned() else {
            return;
        };
        let excerpt = sanitize_terminal_line(&tw.text);
        self.switch_compose_target(ComposeTarget::Reply {
            tweet_id: tw.id,
            author_handle: tw.author_handle,
            excerpt,
        });
    }

    fn begin_quote(&mut self) {
        let Some(tw) = self.selected_tweet().cloned() else {
            return;
        };
        let excerpt = sanitize_terminal_line(&tw.text);
        let permalink = tw.permalink();
        self.switch_compose_target(ComposeTarget::Quote {
            tweet_id: tw.id,
            author_handle: tw.author_handle,
            permalink,
            excerpt,
        });
    }

    fn persist_active_draft(&mut self) -> Vec<BridgeCommand> {
        let key = self.compose_target.draft_key();
        let text = self.compose_input.value().to_owned();
        if text.is_empty() {
            self.drafts.remove(&key);
        } else {
            self.drafts.insert(key.clone(), text.clone());
        }
        vec![BridgeCommand::SaveDraft { key, text }]
    }

    fn submit_compose(&mut self) -> Vec<BridgeCommand> {
        if self.posting {
            return Vec::new();
        }
        let text = self.compose_input.value().trim().to_owned();
        if text.is_empty() && self.compose_media.is_empty() {
            self.set_status("内容为空，请输入文字或粘贴图片后再发送");
            return Vec::new();
        }

        let media_count = self.compose_media.len();
        let mut copied_first_image = false;
        if let Some(first_media) = self.compose_media.first() {
            match crate::share_card::copy_image_file_to_clipboard(&first_media.path) {
                Ok(_) => {
                    copied_first_image = true;
                }
                Err(err) => {
                    self.set_status(format!("待发图片写入剪贴板失败: {err}"));
                    return Vec::new();
                }
            }
        }

        let intent_url = build_x_web_intent_url(&self.compose_target, &text);
        if let Err(err) = try_open_url_in_system(&intent_url) {
            self.set_status(format!("无法唤起系统浏览器打开发帖框: {err}"));
            return Vec::new();
        }

        self.last_intent_url = Some(intent_url);
        let is_reply = matches!(self.compose_target, ComposeTarget::Reply { .. });
        let draft_key = self.compose_target.draft_key();
        self.compose_input.clear();
        self.compose_media.clear();
        self.drafts.remove(&draft_key);
        self.compose_target = ComposeTarget::NewPost;

        let return_focus = if !self.thread_stack.is_empty() && is_reply {
            Focus::Thread
        } else {
            self.last_content_focus
        };
        self.set_content_focus(return_focus);

        if copied_first_image {
            if media_count > 1 {
                self.set_status(
                    "已唤起 X 官方预填框并将首张图片写入剪贴板 · 在网页按 Cmd-V 贴图后 Cmd-Enter 发送",
                );
            } else {
                self.set_status(
                    "已唤起 X 官方预填框并将图片写入剪贴板 · 在网页按 Cmd-V 贴图后 Cmd-Enter 发送",
                );
            }
        } else if is_reply {
            self.set_status(
                "已在浏览器唤起 X 官方预填回复框 · 按 Cmd-Enter 即可发出 · 误关可输 :intent 重开",
            );
        } else {
            self.set_status(
                "已在浏览器唤起 X 官方预填发帖框 · 按 Cmd-Enter 即可发出 · 误关可输 :intent 重开",
            );
        }

        vec![BridgeCommand::SaveDraft {
            key: draft_key,
            text: String::new(),
        }]
    }

    fn paste_system_clipboard(&mut self) -> Vec<BridgeCommand> {
        let Ok(mut cb) = arboard::Clipboard::new() else {
            self.set_status("无法访问系统剪贴板");
            return Vec::new();
        };

        // 1. Priority: Native bitmap image in clipboard (e.g. screenshot)
        if let Ok(img) = cb.get_image() {
            if self.compose_media.len() >= 4 {
                self.set_status("单条推文最多只能附带 4 张图片");
                return Vec::new();
            }
            match save_clipboard_rgba_image(img.width, img.height, img.bytes.into_owned()) {
                Ok(staged) => {
                    if self.focus != Focus::Compose {
                        if self.selected_tweet().is_some() {
                            self.begin_reply();
                        } else {
                            self.begin_new_post();
                        }
                    }
                    self.compose_media.push(staged);
                    self.set_status(format!(
                        "已粘贴剪贴板截图 ({}/4) · Ctrl-O 预览 · Ctrl-D 移除",
                        self.compose_media.len()
                    ));
                }
                Err(err) => {
                    self.set_status(format!("处理剪贴板图片失败: {err}"));
                }
            }
            return Vec::new();
        }

        // 2. Fallback: Clipboard text (check for copied image paths first, else plain text)
        if let Ok(text) = cb.get_text() {
            let paths = extract_pasted_image_paths(&text);
            if !paths.is_empty() {
                if self.focus != Focus::Compose {
                    if self.selected_tweet().is_some() {
                        self.begin_reply();
                    } else {
                        self.begin_new_post();
                    }
                }
                let mut added = 0_usize;
                for p in paths {
                    if self.attach_local_image(&p).is_ok() {
                        added += 1;
                    }
                }
                if added > 0 {
                    self.set_status(format!(
                        "已粘贴 {added} 张图片 ({}/4) · Ctrl-O 预览 · Ctrl-D 移除",
                        self.compose_media.len()
                    ));
                }
                return Vec::new();
            }

            if self.focus == Focus::Compose {
                let clean = crate::model::sanitize_terminal_text(&text);
                self.compose_input.insert_str(&clean);
                return self.persist_active_draft();
            }
        }

        self.set_status("剪贴板中没有检测到图片或文字");
        Vec::new()
    }

    fn attach_local_image(&mut self, path: &Path) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.compose_media.len() < 4,
            "单条推文最多支持 4 张图片"
        );
        anyhow::ensure!(path.is_file(), "文件不存在: {}", path.display());
        let meta = std::fs::metadata(path)?;
        let mime = guess_supported_image_mime(path)
            .ok_or_else(|| anyhow::anyhow!("仅支持 PNG / JPG / WebP / GIF 图片格式"))?;
        let max_size = if mime == "image/gif" {
            15 * 1024 * 1024
        } else {
            5 * 1024 * 1024
        };
        if meta.len() > max_size && mime != "image/gif" {
            // Transparently transcode oversized static images (>5 MiB) to JPEG so upload succeeds!
            let transcoded = transcode_oversized_image_to_jpeg(path)?;
            self.compose_media.push(transcoded);
            return Ok(());
        }
        anyhow::ensure!(
            meta.len() <= max_size,
            "图片大小超过 X 上限 ({} MiB)",
            max_size / (1024 * 1024)
        );
        let label = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("image")
            .to_owned();
        self.compose_media.push(StagedMedia {
            path: path.to_path_buf(),
            mime: mime.to_owned(),
            label,
            size_bytes: meta.len(),
            is_temp: false,
        });
        Ok(())
    }

    fn pop_staged_media(&mut self) {
        if let Some(removed) = self.compose_media.pop() {
            if removed.is_temp {
                let _ = std::fs::remove_file(&removed.path);
            }
            self.set_status(format!(
                "已移除图片 {} · 剩余 {}/4",
                removed.label,
                self.compose_media.len()
            ));
        } else {
            self.set_status("当前没有待发图片");
        }
    }

    fn clear_all_staged_media(&mut self) {
        for item in self.compose_media.drain(..) {
            if item.is_temp {
                let _ = std::fs::remove_file(&item.path);
            }
        }
        self.set_status("已清空所有待发图片");
    }

    fn open_staged_media_preview(&mut self) {
        if self.compose_media.is_empty() {
            self.set_status("当前没有待发图片可预览");
            return;
        }
        let sources = self
            .compose_media
            .iter()
            .map(|m| MediaSource::File(m.path.clone()))
            .collect();
        self.overlay = Overlay::ImagePreview {
            sources,
            index: 0,
            title_prefix: "待发图片预览".to_owned(),
            staged_mode: true,
        };
    }

    fn open_local_search(&mut self) {
        self.overlay = Overlay::LocalSearch {
            input: TextInput::new(),
            editing: true,
            results: Vec::new(),
            selected: 0,
            scroll_top: 0,
            request_id: self.next_search_id,
        };
    }

    fn open_image_preview(&mut self) {
        let Some(tw) = self.selected_tweet().cloned() else {
            return;
        };
        if let Some((owner_id, _)) = tw.effective_sensitive_media() {
            self.revealed_sensitive_media.insert(owner_id.to_owned());
        }
        let mut urls: Vec<String> = tw.media.iter().map(|m| m.url.clone()).collect();
        if urls.is_empty()
            && let Some(q) = &tw.quoted
        {
            urls = q.media.iter().map(|m| m.url.clone()).collect();
        }
        if urls.is_empty() {
            self.set_status("当前推文不包含图片或媒体封面");
            return;
        }
        self.overlay = Overlay::ImagePreview {
            sources: urls.into_iter().map(MediaSource::Url).collect(),
            index: 0,
            title_prefix: format!("@{}", tw.author_handle),
            staged_mode: false,
        };
    }

    fn reveal_selected_media_in_finder(&mut self) -> Vec<BridgeCommand> {
        let Some(tw) = self.selected_tweet() else {
            return Vec::new();
        };
        let url = tw
            .media
            .first()
            .map(|m| m.url.clone())
            .or_else(|| {
                tw.quoted
                    .as_ref()
                    .and_then(|q| q.media.first().map(|m| m.url.clone()))
            });
        let Some(url) = url else {
            self.set_status("当前推文没有可定位的媒体文件");
            return Vec::new();
        };
        self.reveal_url_in_finder(&url)
    }

    fn reveal_url_in_finder(&mut self, url: &str) -> Vec<BridgeCommand> {
        if let Some(path) = self.media_paths.get(url).cloned()
            && path.is_file()
        {
            reveal_path(&path);
            self.set_status(format!("已在文件管理器中定位: {}", path.display()));
            return Vec::new();
        }
        self.set_status("正在下载原图缓存，下载完成后再按 O 定位");
        vec![BridgeCommand::FetchMedia {
            url: url.to_owned(),
        }]
    }

    fn copy_selected_media_to_clipboard(&mut self) -> Vec<BridgeCommand> {
        let Some(tw) = self.selected_tweet() else {
            return Vec::new();
        };
        let urls: Vec<String> = if !tw.media.is_empty() {
            tw.media.iter().map(|m| m.url.clone()).collect()
        } else if let Some(q) = &tw.quoted {
            q.media.iter().map(|m| m.url.clone()).collect()
        } else {
            Vec::new()
        };
        let Some(first_url) = urls.first() else {
            self.set_status("当前推文不包含可复制的图片");
            return Vec::new();
        };
        self.copy_media_url_to_clipboard(first_url, 1, urls.len())
    }

    fn copy_media_url_to_clipboard(
        &mut self,
        url: &str,
        one_based_index: usize,
        total: usize,
    ) -> Vec<BridgeCommand> {
        if let Some(path) = self.media_paths.get(url).cloned()
            && path.is_file()
        {
            match crate::share_card::copy_image_file_to_clipboard(&path) {
                Ok((w, h)) => {
                    if total > 1 && matches!(self.overlay, Overlay::None) {
                        self.set_status(format!(
                            "已复制第 {one_based_index}/{total} 张高清图片 · {w}x{h} · 按 o 翻页后按 p 可复制指定单张"
                        ));
                    } else if total > 1 {
                        self.set_status(format!(
                            "已复制第 {one_based_index}/{total} 张高清图片 · {w}x{h}"
                        ));
                    } else {
                        self.set_status(format!("已复制高清图片到剪贴板 · {w}x{h}"));
                    }
                }
                Err(err) => {
                    self.set_status(format!("复制图片失败: {err}"));
                }
            }
            return Vec::new();
        }

        self.pending_copy_image_url = Some(url.to_owned());
        self.set_status("正在加载原图，完成后将自动复制到剪贴板…");
        vec![BridgeCommand::FetchMedia {
            url: url.to_owned(),
        }]
    }

    fn find_tweet_by_id(&self, tweet_id: &str) -> Option<Tweet> {
        if let Some(cur) = self.selected_tweet()
            && cur.id == tweet_id
        {
            return Some(cur.clone());
        }
        for thread in self.thread_stack.iter().rev() {
            if let Some(tw) = thread.tweets.iter().find(|t| t.id == tweet_id) {
                return Some(tw.clone());
            }
        }
        for view in self.feed_views.values() {
            if let Some(tw) = view.tweets.iter().find(|t| t.id == tweet_id) {
                return Some(tw.clone());
            }
        }
        if let Some(tw) = self.known_context_tweets.get(tweet_id) {
            return Some(tw.clone());
        }
        None
    }

    fn record_thread_ancestors(&mut self, focal_id: &str, tweets: &[Tweet]) {
        for tw in tweets {
            self.known_context_tweets
                .entry(tw.id.clone())
                .and_modify(|existing| {
                    existing.upgrade_from_fuller(tw);
                    if existing.translation.is_none() && tw.translation.is_some() {
                        existing.translation.clone_from(&tw.translation);
                        existing.translation_source.clone_from(&tw.translation_source);
                    }
                })
                .or_insert_with(|| tw.clone());
        }
        if let Some(fp) = tweets.iter().position(|t| t.id == focal_id) {
            for idx in 1..=fp {
                let anc_ids: Vec<String> = tweets[..idx].iter().map(|t| t.id.clone()).collect();
                self.tweet_ancestors.insert(tweets[idx].id.clone(), anc_ids);
            }
            if fp == 0 {
                self.tweet_ancestors.entry(focal_id.to_owned()).or_default();
            }
        }
    }

    /// Resolves the chronological ancestor chain above `tw` and returns `(ancestors, needs_remote_hydration)`.
    fn resolve_reply_ancestors(&self, tw: &Tweet) -> (Vec<Tweet>, bool) {
        if let Some(anc_ids) = self.tweet_ancestors.get(&tw.id) {
            let chain: Vec<Tweet> = anc_ids
                .iter()
                .filter_map(|id| self.find_tweet_by_id(id))
                .collect();
            return (chain, false);
        }

        // Check if `tw` currently resides inside an open thread pane
        for thread in self.thread_stack.iter().rev() {
            let Some(pos) = thread.tweets.iter().position(|t| t.id == tw.id) else {
                continue;
            };
            let focal_pos = thread.tweets.iter().position(|t| t.id == thread.focal_id);
            match focal_pos {
                Some(fp) if pos == fp => {
                    if pos > 0 {
                        return (thread.tweets[..pos].to_vec(), false);
                    }
                    let wait_for_load = thread.loading && tw.in_reply_to_id.is_some();
                    return (Vec::new(), wait_for_load);
                }
                Some(fp) if pos < fp => {
                    return (thread.tweets[..pos].to_vec(), false);
                }
                Some(fp) => {
                    // `pos > fp`: `tw` is a reply comment below the focal post in the thread pane
                    let mut rev_chain: Vec<Tweet> = Vec::new();
                    let mut visited: HashSet<String> = HashSet::from([tw.id.clone()]);
                    let mut cur_parent_id = tw.in_reply_to_id.clone();
                    let mut complete = cur_parent_id.is_none();

                    while let Some(pid) = cur_parent_id {
                        if !visited.insert(pid.clone()) || rev_chain.len() >= 32 {
                            complete = true;
                            break;
                        }
                        if let Some(k) = thread.tweets[..=fp].iter().position(|t| t.id == pid) {
                            let mut full_chain = thread.tweets[..=k].to_vec();
                            rev_chain.reverse();
                            full_chain.extend(rev_chain);
                            return (full_chain, false);
                        }
                        let found = thread.tweets[..pos]
                            .iter()
                            .find(|t| t.id == pid)
                            .cloned()
                            .or_else(|| self.find_tweet_by_id(&pid));
                        if let Some(parent_tw) = found {
                            if let Some(cached_anc_ids) = self.tweet_ancestors.get(&parent_tw.id) {
                                let mut full_chain: Vec<Tweet> = cached_anc_ids
                                    .iter()
                                    .filter_map(|id| self.find_tweet_by_id(id))
                                    .collect();
                                full_chain.push(parent_tw);
                                rev_chain.reverse();
                                full_chain.extend(rev_chain);
                                return (full_chain, false);
                            }
                            cur_parent_id = parent_tw.in_reply_to_id.clone();
                            if cur_parent_id.is_none() {
                                complete = true;
                            }
                            rev_chain.push(parent_tw);
                        } else {
                            break;
                        }
                    }
                    rev_chain.reverse();
                    if complete {
                        return (rev_chain, false);
                    }
                    if self.bridge_connected && !self.hydrated_tweets.contains(&tw.id) {
                        return (rev_chain, true);
                    }
                    let mut fallback = thread.tweets[..=fp].to_vec();
                    for item in rev_chain {
                        if !fallback.iter().any(|x| x.id == item.id) {
                            fallback.push(item);
                        }
                    }
                    return (fallback, false);
                }
                None => {}
            }
        }

        // Timeline / Likes / Mentions / Search tweet outside any matching thread pane
        if tw.in_reply_to_id.is_none() {
            return (Vec::new(), false);
        }

        let mut rev_chain: Vec<Tweet> = Vec::new();
        let mut visited: HashSet<String> = HashSet::from([tw.id.clone()]);
        let mut cur_parent_id = tw.in_reply_to_id.clone();
        let mut complete = false;

        while let Some(pid) = cur_parent_id {
            if !visited.insert(pid.clone()) || rev_chain.len() >= 32 {
                complete = true;
                break;
            }
            if let Some(parent_tw) = self.find_tweet_by_id(&pid) {
                if let Some(cached_anc_ids) = self.tweet_ancestors.get(&parent_tw.id) {
                    let mut full_chain: Vec<Tweet> = cached_anc_ids
                        .iter()
                        .filter_map(|id| self.find_tweet_by_id(id))
                        .collect();
                    full_chain.push(parent_tw);
                    rev_chain.reverse();
                    full_chain.extend(rev_chain);
                    return (full_chain, false);
                }
                cur_parent_id = parent_tw.in_reply_to_id.clone();
                if cur_parent_id.is_none() {
                    complete = true;
                }
                rev_chain.push(parent_tw);
            } else {
                break;
            }
        }
        rev_chain.reverse();
        if complete {
            (rev_chain, false)
        } else {
            let should_hydrate = self.bridge_connected && !self.hydrated_tweets.contains(&tw.id);
            (rev_chain, should_hydrate)
        }
    }

    fn copy_selected_tweet_card_to_clipboard(&mut self) -> Vec<BridgeCommand> {
        let Some(tw) = self.selected_tweet().cloned() else {
            return Vec::new();
        };
        let is_reply = tw.in_reply_to_id.is_some();
        self.pending_card_tweet_id = Some(tw.id.clone());
        let cmds = self.try_complete_pending_card();
        if !cmds.is_empty() || self.pending_card_tweet_id.is_some() {
            if is_reply {
                self.set_status("正在补齐上文原帖与高清配图，就绪后自动复制对话卡片截图…");
            } else {
                self.set_status("正在补齐完整长文与高清配图，就绪后自动复制卡片截图…");
            }
        }
        cmds
    }

    fn toggle_selected_sensitive_media(&mut self) {
        let Some(tw) = self.selected_tweet().cloned() else {
            return;
        };
        let Some((owner_id, _)) = tw.effective_sensitive_media() else {
            self.set_status("当前推文未标记敏感媒体");
            return;
        };
        let owner_owned = owner_id.to_owned();
        if self.revealed_sensitive_media.remove(&owner_owned) {
            self.set_status("已重新折叠隐藏敏感媒体 · 按 m 或点击可再次显示");
        } else {
            self.revealed_sensitive_media.insert(owner_owned);
            self.set_status("已揭开敏感媒体警告 · 正在加载原图 · 再按 m 可隐藏");
        }
    }

    fn try_complete_pending_card(&mut self) -> Vec<BridgeCommand> {
        let Some(target_id) = self.pending_card_tweet_id.clone() else {
            return Vec::new();
        };
        let Some(tw) = self.find_tweet_by_id(&target_id) else {
            self.pending_card_tweet_id = None;
            return Vec::new();
        };

        let (ancestors, needs_ancestor_hydration) = self.resolve_reply_ancestors(&tw);
        let mut needed_cmds = Vec::new();
        let mut waiting_hydration = false;

        if (tw.is_truncated || needs_ancestor_hydration)
            && !self.hydrated_tweets.contains(&tw.id)
            && self.bridge_connected
        {
            if self.hydrating_tweets.insert(tw.id.clone()) {
                needed_cmds.push(BridgeCommand::HydrateTweet {
                    tweet_id: tw.id.clone(),
                });
            }
            waiting_hydration = true;
        } else if self.hydrating_tweets.contains(&tw.id) {
            waiting_hydration = true;
        }

        let (visible_ancestors, _) = crate::share_card::select_visible_ancestors(&ancestors);
        for anc in &visible_ancestors {
            if anc.is_truncated
                && !self.hydrated_tweets.contains(&anc.id)
                && self.bridge_connected
            {
                if self.hydrating_tweets.insert(anc.id.clone()) {
                    needed_cmds.push(BridgeCommand::HydrateTweet {
                        tweet_id: anc.id.clone(),
                    });
                }
                waiting_hydration = true;
            } else if self.hydrating_tweets.contains(&anc.id) {
                waiting_hydration = true;
            }
        }

        if waiting_hydration {
            return needed_cmds;
        }

        let mut missing_urls = Vec::new();
        let mut collect_tweet_media = |item: &Tweet| {
            let mut push_missing = |u: &str| {
                if !u.is_empty()
                    && !self.media_paths.contains_key(u)
                    && !self.media_failures.contains_key(u)
                    && !missing_urls.iter().any(|existing| existing == u)
                {
                    missing_urls.push(u.to_owned());
                }
            };
            push_missing(&item.author_avatar_url);
            let reveal_sens = self.revealed_sensitive_media.contains(&item.id);
            let sens_hidden = !item.media.is_empty() && item.possibly_sensitive && !reveal_sens;
            if !sens_hidden {
                for m in item.media.iter().take(4) {
                    push_missing(&m.url);
                }
            }
            if let Some(q) = &item.quoted {
                push_missing(&q.author_avatar_url);
                let reveal_q_sens = self.revealed_sensitive_media.contains(&q.id);
                let q_sens_hidden = !q.media.is_empty() && q.possibly_sensitive && !reveal_q_sens;
                if !q_sens_hidden && let Some(qm) = q.media.first() {
                    push_missing(&qm.url);
                }
            }
        };

        for anc in &visible_ancestors {
            collect_tweet_media(anc);
        }
        collect_tweet_media(&tw);

        if self.bridge_connected && !missing_urls.is_empty() {
            for u in missing_urls {
                needed_cmds.push(BridgeCommand::FetchMedia { url: u });
            }
        }

        if !needed_cmds.is_empty() {
            return needed_cmds;
        }

        self.pending_card_tweet_id = None;
        let has_context = !ancestors.is_empty();

        match crate::share_card::copy_tweet_card_to_clipboard(
            &tw,
            &ancestors,
            &self.hidden_translations,
            &self.revealed_sensitive_media,
            &self.media_paths,
        ) {
            Ok((w, h)) => {
                if has_context {
                    self.set_status(format!(
                        "已复制含上文原帖的高清对话卡片截图 · {w}x{h} · 可直接 Cmd-V 粘贴"
                    ));
                } else {
                    self.set_status(format!(
                        "已复制高清推文卡片截图到剪贴板 · {w}x{h} · 可直接 Cmd-V 粘贴"
                    ));
                }
            }
            Err(err) => {
                self.set_status(format!("生成推文卡片截图失败: {err}"));
            }
        }
        Vec::new()
    }

    fn open_selected_in_browser(&mut self) {
        let Some(tw) = self.selected_tweet() else {
            return;
        };
        let target = tw.urls.first().cloned().unwrap_or_else(|| tw.permalink());
        open_url_in_system(&target);
        self.set_status(format!("已在浏览器打开: {target}"));
    }

    fn scroll_overlay(&mut self, delta: i32) -> Vec<BridgeCommand> {
        match &mut self.overlay {
            Overlay::Help { scroll, .. } => {
                if delta >= 0 {
                    *scroll = scroll.saturating_add(u16::try_from(delta).unwrap_or(1));
                } else {
                    *scroll = scroll.saturating_sub(u16::try_from(-delta).unwrap_or(1));
                }
            }
            Overlay::LocalSearch {
                results, selected, ..
            } => {
                if !results.is_empty() {
                    let cur = i32::try_from(*selected).unwrap_or(0);
                    let max_idx = i32::try_from(results.len() - 1).unwrap_or(0);
                    *selected = usize::try_from((cur + delta).clamp(0, max_idx)).unwrap_or(0);
                }
            }
            _ => {}
        }
        Vec::new()
    }
}

#[must_use]
pub fn matching_commands(prefix: &str) -> Vec<(&'static str, &'static str)> {
    let trimmed = prefix.trim_start();
    COMMAND_SPECS
        .iter()
        .copied()
        .filter(|(cmd, _)| trimmed.is_empty() || cmd.starts_with(trimmed))
        .collect()
}

fn apply_text_edit_key(input: &mut TextInput, key: &KeyEvent) {
    if key.modifiers.contains(Modifiers::CONTROL) {
        match key.code {
            KeyCode::Char('u' | 'U') => {
                input.clear();
                return;
            }
            KeyCode::Char('w' | 'W') => {
                input.delete_word_before();
                return;
            }
            KeyCode::Char('a' | 'A') => {
                input.move_home();
                return;
            }
            KeyCode::Char('e' | 'E') => {
                input.move_end();
                return;
            }
            _ => {}
        }
    }

    match key.code {
        KeyCode::Backspace => {
            input.backspace();
        }
        KeyCode::Delete => {
            input.delete();
        }
        KeyCode::Left => {
            input.move_left();
        }
        KeyCode::Right => {
            input.move_right();
        }
        KeyCode::Home => {
            input.move_home();
        }
        KeyCode::End => {
            input.move_end();
        }
        _ => {
            let mut buf = [0_u8; 4];
            if let Some(txt) = key.text(&mut buf) {
                input.insert_str(txt);
            }
        }
    }
}

fn copy_text_to_clipboard(text: &str) {
    if let Ok(mut cb) = arboard::Clipboard::new()
        && cb.set_text(text.to_owned()).is_ok()
    {
        return;
    }
    let _ = write!(TTY.writer(), "{}", SetClipboard(text.as_bytes()));
    let _ = TTY.writer().flush();
}

fn reveal_path(path: &Path) {
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open").arg("-R").arg(path).spawn();
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(parent) = path.parent() {
            let _ = Command::new("xdg-open").arg(parent).spawn();
        }
    }
}

fn percent_encode_query_component(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len() * 3);
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            out.push('%');
            out.push(char::from(HEX[usize::from(b >> 4)]));
            out.push(char::from(HEX[usize::from(b & 0x0F)]));
        }
    }
    out
}

#[must_use]
pub fn build_x_web_intent_url(target: &ComposeTarget, text: &str) -> String {
    let mut params: Vec<String> = Vec::new();
    match target {
        ComposeTarget::NewPost => {
            if !text.is_empty() {
                params.push(format!("text={}", percent_encode_query_component(text)));
            }
        }
        ComposeTarget::Reply { tweet_id, .. } => {
            if !tweet_id.is_empty() {
                params.push(format!(
                    "in_reply_to={}",
                    percent_encode_query_component(tweet_id)
                ));
            }
            if !text.is_empty() {
                params.push(format!("text={}", percent_encode_query_component(text)));
            }
        }
        ComposeTarget::Quote { permalink, .. } => {
            if !text.is_empty() {
                params.push(format!("text={}", percent_encode_query_component(text)));
            }
            if !permalink.is_empty() {
                params.push(format!("url={}", percent_encode_query_component(permalink)));
            }
        }
    }
    if params.is_empty() {
        "https://x.com/intent/post".to_owned()
    } else {
        format!("https://x.com/intent/post?{}", params.join("&"))
    }
}

fn try_open_url_in_system(url: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        url.starts_with("https://") || url.starts_with("http://"),
        "仅支持打开 http 或 https 链接"
    );
    #[cfg(target_os = "macos")]
    {
        Command::new("open").arg(url).spawn()?;
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    {
        Command::new("xdg-open").arg(url).spawn()?;
        return Ok(());
    }
    #[allow(unreachable_code)]
    anyhow::bail!("当前系统不支持自动唤起默认浏览器")
}

fn open_url_in_system(url: &str) {
    let _ = try_open_url_in_system(url);
}

fn guess_supported_image_mime(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        _ => None,
    }
}

fn staged_temp_dir() -> anyhow::Result<PathBuf> {
    let base = crate::bridge::app_data_dir().unwrap_or_else(|_| std::env::temp_dir());
    let dir = base.join("staged");
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn save_clipboard_rgba_image(
    width: usize,
    height: usize,
    rgba_bytes: Vec<u8>,
) -> anyhow::Result<StagedMedia> {
    let w = u32::try_from(width)?;
    let h = u32::try_from(height)?;
    let rgba = image::RgbaImage::from_raw(w, h, rgba_bytes)
        .ok_or_else(|| anyhow::anyhow!("无效的剪贴板 RGBA 缓冲区尺寸"))?;
    let dyn_img = image::DynamicImage::ImageRgba8(rgba);

    let mut encoded = Vec::new();
    dyn_img.write_to(
        &mut std::io::Cursor::new(&mut encoded),
        image::ImageFormat::Png,
    )?;

    let (ext, mime, final_bytes) = if encoded.len() <= 4_800_000 {
        ("png", "image/png", encoded)
    } else {
        let mut jpg = Vec::new();
        image::DynamicImage::ImageRgb8(dyn_img.to_rgb8()).write_to(
            &mut std::io::Cursor::new(&mut jpg),
            image::ImageFormat::Jpeg,
        )?;
        ("jpg", "image/jpeg", jpg)
    };

    let dir = staged_temp_dir()?;
    let stamp = chrono::Utc::now().timestamp_millis();
    let filename = format!("clip-{stamp}.{ext}");
    let path = dir.join(&filename);
    std::fs::write(&path, &final_bytes)?;
    let size_bytes = u64::try_from(final_bytes.len()).unwrap_or(0);

    Ok(StagedMedia {
        path,
        mime: mime.to_owned(),
        label: format!("剪贴板截图 ({w}×{h})"),
        size_bytes,
        is_temp: true,
    })
}

fn transcode_oversized_image_to_jpeg(path: &Path) -> anyhow::Result<StagedMedia> {
    let img = image::open(path)?;
    let mut jpg = Vec::new();
    image::DynamicImage::ImageRgb8(img.to_rgb8()).write_to(
        &mut std::io::Cursor::new(&mut jpg),
        image::ImageFormat::Jpeg,
    )?;
    anyhow::ensure!(
        jpg.len() <= 5 * 1024 * 1024,
        "图片转码后仍超过 5 MiB 上限"
    );
    let dir = staged_temp_dir()?;
    let stamp = chrono::Utc::now().timestamp_millis();
    let out_path = dir.join(format!("scaled-{stamp}.jpg"));
    std::fs::write(&out_path, &jpg)?;
    let orig_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("image.jpg");
    Ok(StagedMedia {
        path: out_path,
        mime: "image/jpeg".to_owned(),
        label: orig_name.to_owned(),
        size_bytes: u64::try_from(jpg.len()).unwrap_or(0),
        is_temp: true,
    })
}

fn expand_tilde_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim().trim_matches('\'').trim_matches('"');
    if let Some(rest) = trimmed.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME")
    {
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(trimmed)
}

fn extract_pasted_image_paths(raw: &str) -> Vec<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 4096 {
        return Vec::new();
    }
    let mut candidates = Vec::new();
    for line in trimmed.lines() {
        let token = line.trim();
        if token.is_empty() {
            continue;
        }
        let path = if token.starts_with("file://") {
            url::Url::parse(token)
                .ok()
                .and_then(|u| u.to_file_path().ok())
        } else if (token.starts_with('\'') && token.ends_with('\''))
            || (token.starts_with('"') && token.ends_with('"'))
        {
            Some(expand_tilde_path(&token[1..token.len() - 1]))
        } else {
            // Unescape macOS shell-escaped spaces (e.g. Finder drag-and-drop into Ghostty)
            let unescaped = token.replace("\\ ", " ");
            Some(expand_tilde_path(&unescaped))
        };

        let Some(p) = path else {
            return Vec::new();
        };
        if p.is_file() && guess_supported_image_mime(&p).is_some() {
            candidates.push(p);
        } else {
            return Vec::new();
        }
    }
    candidates
}

fn detect_local_http_proxy() -> Option<String> {
    for var in [
        "TERMX_PROXY",
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
    ] {
        if let Ok(val) = std::env::var(var) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        if let Ok(out) = Command::new("scutil").arg("--proxy").output()
            && out.status.success()
        {
            let text = String::from_utf8_lossy(&out.stdout);
            let mut enabled = false;
            let mut host = None;
            let mut port = None;
            for line in text.lines() {
                let parts: Vec<&str> = line.split(':').map(str::trim).collect();
                if parts.len() == 2 {
                    match parts[0] {
                        "HTTPEnable" => enabled = parts[1] == "1",
                        "HTTPProxy" => host = Some(parts[1].to_owned()),
                        "HTTPPort" => port = Some(parts[1].to_owned()),
                        _ => {}
                    }
                }
            }
            if enabled
                && let (Some(h), Some(p)) = (host, port)
                && !h.is_empty()
                && !p.is_empty()
            {
                return Some(format!("http://{h}:{p}"));
            }
        }
    }

    None
}

fn player_ipc_socket_path() -> PathBuf {
    let raw_user = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_else(|_| "user".to_owned());
    let safe_user: String = raw_user
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .take(24)
        .collect();
    let tag = if safe_user.is_empty() { "user" } else { &safe_user };
    PathBuf::from(format!("/tmp/termx-player-{tag}.sock"))
}

#[cfg(unix)]
fn try_reuse_running_player_ipc(
    sock_path: &Path,
    video_url: &str,
    title: &str,
    is_gif: bool,
) -> bool {
    use std::os::unix::net::UnixStream;

    let Ok(mut stream) = UnixStream::connect(sock_path) else {
        return false;
    };
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
    let loop_val = if is_gif { "inf" } else { "no" };
    let cmds = [
        serde_json::json!({ "command": ["set_property", "force-media-title", title] }),
        serde_json::json!({ "command": ["set_property", "loop-file", loop_val] }),
        serde_json::json!({ "command": ["loadfile", video_url, "replace"] }),
        serde_json::json!({ "command": ["set_property", "pause", false] }),
    ];
    let mut payload = String::new();
    for c in &cmds {
        payload.push_str(&c.to_string());
        payload.push('\n');
    }
    if stream.write_all(payload.as_bytes()).is_err() {
        return false;
    }

    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("osascript")
            .args(["-e", "tell application id \"com.colliderli.iina\" to activate"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }
    true
}

fn launch_local_video_player(video_url: &str, author: &str, is_gif: bool) -> anyhow::Result<&'static str> {
    let proxy = detect_local_http_proxy();
    let title = format!("@{author} · TermX");
    let sock_path = player_ipc_socket_path();
    let sock_str = sock_path.to_string_lossy().into_owned();

    #[cfg(unix)]
    if try_reuse_running_player_ipc(&sock_path, video_url, &title, is_gif) {
        return Ok("IINA");
    }

    let _ = std::fs::remove_file(&sock_path);

    #[cfg(target_os = "macos")]
    {
        // Clean up any windowless shell IINA left behind from a previous closed TermX video window
        let _ = Command::new("pkill")
            .args(["-f", &format!("IINA.*--mpv-input-ipc-server={sock_str}")])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();

        let mut iina_candidates = vec![PathBuf::from("/Applications/IINA.app/Contents/MacOS/iina-cli")];
        if let Some(home) = std::env::var_os("HOME") {
            iina_candidates.push(PathBuf::from(home).join("Applications/IINA.app/Contents/MacOS/iina-cli"));
        }
        for bin in iina_candidates {
            if bin.is_file() {
                let mut cmd = Command::new(bin);
                cmd.arg("--no-stdin")
                    .arg(format!("--mpv-input-ipc-server={sock_str}"))
                    .arg(format!("--mpv-force-media-title={title}"));
                if is_gif {
                    cmd.arg("--mpv-loop-file=inf");
                }
                if let Some(px) = &proxy {
                    cmd.arg(format!("--mpv-http-proxy={px}"));
                    cmd.env("http_proxy", px).env("https_proxy", px);
                }
                cmd.arg(video_url)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null());
                if cmd.spawn().is_ok() {
                    return Ok("IINA");
                }
            }
        }
    }

    // Fallback 1: mpv in PATH
    {
        let mut cmd = Command::new("mpv");
        cmd.arg(format!("--input-ipc-server={sock_str}"))
            .arg(format!("--force-media-title={title}"));
        if is_gif {
            cmd.arg("--loop-file=inf");
        }
        if let Some(px) = &proxy {
            cmd.arg(format!("--http-proxy={px}"));
            cmd.env("http_proxy", px).env("https_proxy", px);
        }
        cmd.arg(video_url)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        if cmd.spawn().is_ok() {
            return Ok("mpv");
        }
    }

    // Fallback 2: ffplay in PATH
    {
        let mut cmd = Command::new("ffplay");
        cmd.arg("-autoexit").arg("-window_title").arg(&title);
        if is_gif {
            cmd.arg("-loop").arg("0");
        }
        if let Some(px) = &proxy {
            cmd.env("http_proxy", px).env("https_proxy", px);
        }
        cmd.arg(video_url)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        if cmd.spawn().is_ok() {
            return Ok("ffplay");
        }
    }

    anyhow::bail!("未找到可用的本地播放器")
}

#[cfg(test)]
mod reply_context_tests {
    use super::*;

    fn stub_tweet(id: &str, handle: &str, reply_to: Option<(&str, &str)>, text: &str) -> Tweet {
        Tweet {
            id: id.to_owned(),
            author_name: handle.to_owned(),
            author_handle: handle.to_owned(),
            in_reply_to_id: reply_to.map(|(pid, _)| pid.to_owned()),
            in_reply_to_handle: reply_to.map(|(_, ph)| ph.to_owned()),
            text: text.to_owned(),
            ..Tweet::default()
        }
    }

    #[test]
    fn resolves_ancestors_in_drilled_and_comment_thread_views() {
        let mut app = AppState::new(UserConfig::default(), None);
        let root = stub_tweet("100", "AGQNLZS", None, "原帖内容");
        let reply1 = stub_tweet("200", "paK1QhNxMo5J745", Some(("100", "AGQNLZS")), "一级神回复");
        let reply2 = stub_tweet("300", "reader_b", Some(("200", "paK1QhNxMo5J745")), "二级楼中楼");

        // Case 1: Drilled into `reply1` as focal_id with `root` as ancestor context above it
        app.thread_stack.push(ThreadView {
            focal_id: "200".to_owned(),
            tweets: vec![root.clone(), reply1.clone()],
            selected: 1,
            ..ThreadView::default()
        });
        let (anc_drilled, need_hyd) = app.resolve_reply_ancestors(&reply1);
        assert!(!need_hyd);
        assert_eq!(anc_drilled.len(), 1);
        assert_eq!(anc_drilled[0].id, "100");

        // Case 2: Viewing `root` thread pane and selecting `reply1` or nested `reply2` below it
        app.thread_stack.clear();
        app.thread_stack.push(ThreadView {
            focal_id: "100".to_owned(),
            tweets: vec![root.clone(), reply1.clone(), reply2.clone()],
            selected: 2,
            ..ThreadView::default()
        });
        let (anc_r1, need1) = app.resolve_reply_ancestors(&reply1);
        assert!(!need1);
        assert_eq!(anc_r1.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), vec!["100"]);

        let (anc_r2, need2) = app.resolve_reply_ancestors(&reply2);
        assert!(!need2);
        assert_eq!(
            anc_r2.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            vec!["100", "200"]
        );
    }

    #[test]
    fn hydrates_missing_parent_for_timeline_reply_before_card_render() {
        let mut app = AppState::new(UserConfig::default(), None);
        app.bridge_connected = true;
        let root = stub_tweet("100", "AGQNLZS", None, "原帖正文");
        let reply = stub_tweet("200", "paK1QhNxMo5J745", Some(("100", "AGQNLZS")), "回复正文");

        app.feed_views
            .get_mut(&FeedKind::ForYou)
            .expect("for you feed")
            .tweets = vec![reply.clone()];

        let (_, needs_remote) = app.resolve_reply_ancestors(&reply);
        assert!(needs_remote);

        app.record_thread_ancestors("200", &[root, reply.clone()]);
        let (anc_after, needs_after) = app.resolve_reply_ancestors(&reply);
        assert!(!needs_after);
        assert_eq!(anc_after.len(), 1);
        assert_eq!(anc_after[0].id, "100");
        assert_eq!(anc_after[0].text, "原帖正文");
    }

    #[test]
    fn builds_official_x_web_intent_urls_for_post_reply_and_quote() {
        let post_url = build_x_web_intent_url(&ComposeTarget::NewPost, "你好 X & Rust!");
        assert_eq!(
            post_url,
            "https://x.com/intent/post?text=%E4%BD%A0%E5%A5%BD%20X%20%26%20Rust%21"
        );

        let reply_target = ComposeTarget::Reply {
            tweet_id: "2130012343073702185".to_owned(),
            author_handle: "DevinSoto".to_owned(),
            excerpt: "excerpt".to_owned(),
        };
        let reply_url = build_x_web_intent_url(&reply_target, "第一行\n第二行");
        assert_eq!(
            reply_url,
            "https://x.com/intent/post?in_reply_to=2130012343073702185&text=%E7%AC%AC%E4%B8%80%E8%A1%8C%0A%E7%AC%AC%E4%BA%8C%E8%A1%8C"
        );

        let quote_target = ComposeTarget::Quote {
            tweet_id: "99".to_owned(),
            author_handle: "karpathy".to_owned(),
            permalink: "https://x.com/karpathy/status/99".to_owned(),
            excerpt: "excerpt".to_owned(),
        };
        let quote_url = build_x_web_intent_url(&quote_target, "同意");
        assert_eq!(
            quote_url,
            "https://x.com/intent/post?text=%E5%90%8C%E6%84%8F&url=https%3A%2F%2Fx.com%2Fkarpathy%2Fstatus%2F99"
        );
    }
}
