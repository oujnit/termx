//! Ratatui three-pane adaptive interface: Sidebar + Timeline + Right Thread Detail Pane.

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect, Size},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, Paragraph},
};
use unicode_width::UnicodeWidthStr;

use crate::app::{AppState, ComposeTarget, Focus, Overlay, matching_commands};
use crate::keymap::HELP_ENTRIES;
use crate::media::{MediaSlot, MediaSource, PreviewRenderer};
use crate::model::{Tweet, UserProfile, format_compact_count, sanitize_terminal_line};
use crate::sidebar::MIN_SPLIT_WIDTH;
use crate::wrapping::wrap_cells;

const ACCENT: Color = Color::Cyan;
const MUTED: Color = Color::DarkGray;
const WARNING: Color = Color::Yellow;
const LIKE_COLOR: Color = Color::LightRed;
const RETWEET_COLOR: Color = Color::LightGreen;
const BOOKMARK_COLOR: Color = Color::Yellow;
const TRANSLATION_COLOR: Color = Color::LightCyan;
const INLINE_IMG_HEIGHT: u16 = 10;
const MIN_THREAD_SPLIT_WIDTH: u16 = 86;
const TIMELINE_COLLAPSE_LINES: usize = 10;
const TIMELINE_QUOTE_COLLAPSE_LINES: usize = 4;
const THREAD_REPLY_COLLAPSE_LINES: usize = 14;
const THREAD_REPLY_QUOTE_COLLAPSE_LINES: usize = 6;

pub fn render(frame: &mut Frame<'_>, app: &mut AppState) {
    app.media_slots.clear();
    app.visible_untranslated.clear();
    app.timeline_hitboxes.clear();
    app.thread_hitboxes.clear();
    app.timeline_quote_hitboxes.clear();
    app.thread_quote_hitboxes.clear();
    app.timeline_expand_hitboxes.clear();
    app.thread_expand_hitboxes.clear();
    app.sidebar_rect = Rect::default();
    app.timeline_rect = Rect::default();
    app.thread_rect = Rect::default();

    let full = frame.area();
    if full.width < 20 || full.height < 6 {
        frame.render_widget(
            Paragraph::new("窗口过小，请放大终端窗口至少 40×10"),
            full,
        );
        return;
    }

    let compose_height = compute_compose_height(app, full.width);
    let rows = Layout::vertical([
        Constraint::Min(3),
        Constraint::Length(compose_height),
        Constraint::Length(1),
    ])
    .split(full);

    let main_area = rows[0];
    app.compose_rect = rows[1];
    let status_area = rows[2];

    let emit_media = matches!(app.overlay, Overlay::None);

    let content_area = if app.sidebar_visible && main_area.width >= MIN_SPLIT_WIDTH {
        let side_w = app.config.sidebar.width_for(main_area.width);
        let cols =
            Layout::horizontal([Constraint::Length(side_w), Constraint::Min(30)]).split(main_area);
        app.sidebar_rect = cols[0];
        render_sidebar(frame, cols[0], app);
        cols[1]
    } else if app.sidebar_visible && app.focus == Focus::Sidebar {
        app.sidebar_rect = main_area;
        render_sidebar(frame, main_area, app);
        Rect::default()
    } else {
        main_area
    };

    if content_area.width > 0 && content_area.height > 0 {
        let has_thread = !app.thread_stack.is_empty();
        if has_thread && content_area.width >= MIN_THREAD_SPLIT_WIDTH {
            // Side-by-side master-detail split: Timeline on left, Thread & Replies on right!
            let split = Layout::horizontal([
                Constraint::Percentage(48),
                Constraint::Percentage(52),
            ])
            .split(content_area);
            app.timeline_rect = split[0];
            app.thread_rect = split[1];
            render_feed_pane(frame, split[0], app, emit_media);
            render_thread_pane(frame, split[1], app, emit_media);
        } else if has_thread && app.focused_is_thread() {
            app.thread_rect = content_area;
            render_thread_pane(frame, content_area, app, emit_media);
        } else {
            app.timeline_rect = content_area;
            render_feed_pane(frame, content_area, app, emit_media);
        }
    }

    render_compose_box(frame, rows[1], app);
    render_statusline(frame, status_area, app);

    if !matches!(app.overlay, Overlay::None) {
        render_overlay(frame, full, app);
    }
}

fn compute_compose_height(app: &AppState, width: u16) -> u16 {
    if app.focus != Focus::Compose && app.compose_input.is_empty() && app.compose_media.is_empty() {
        return 3;
    }
    let inner_w = usize::from(width.saturating_sub(4)).max(10);
    let wrapped = wrap_cells(app.compose_input.value(), inner_w);
    let content_lines = u16::try_from(wrapped.len().clamp(1, 5)).unwrap_or(1);
    let context_extra = u16::from(!matches!(app.compose_target, ComposeTarget::NewPost));
    let media_extra = u16::from(!app.compose_media.is_empty());
    content_lines + 2 + context_extra + media_extra
}

fn render_sidebar(frame: &mut Frame<'_>, area: Rect, app: &AppState) {
    let focused = app.focus == Focus::Sidebar && matches!(app.overlay, Overlay::None);
    let border_style = if focused {
        Style::default().fg(ACCENT)
    } else {
        Style::default().fg(MUTED)
    };
    let block = Block::new()
        .title(" Feeds ")
        .borders(Borders::ALL)
        .border_style(border_style);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let mut items = Vec::with_capacity(app.feeds.len());
    for (idx, kind) in app.feeds.iter().enumerate() {
        let is_active = idx == app.active_feed;
        let is_cursor = focused && idx == app.sidebar_cursor;
        let count = app.feed_views.get(kind).map_or(0, |v| v.tweets.len());
        let loading = app
            .feed_views
            .get(kind)
            .is_some_and(|v| v.loading || v.loading_more);

        let prefix = if is_cursor {
            "▸ "
        } else if is_active {
            "• "
        } else {
            "  "
        };
        let mut title = kind.title();
        let right = if loading {
            app.spinner_char().to_owned()
        } else if count > 0 {
            count.to_string()
        } else {
            String::new()
        };

        let avail = usize::from(inner.width).saturating_sub(prefix.width() + right.width() + 1);
        title = truncate_cells(&title, avail);
        let pad = avail.saturating_sub(title.width());

        let row_style = if is_cursor {
            Style::default()
                .fg(Color::Black)
                .bg(ACCENT)
                .add_modifier(Modifier::BOLD)
        } else if is_active {
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        };
        let count_style = if is_cursor {
            row_style
        } else {
            Style::default().fg(app.config.sidebar.time_color.color())
        };

        items.push(ListItem::new(Line::from(vec![
            Span::styled(format!("{prefix}{title}{}", " ".repeat(pad)), row_style),
            Span::styled(
                if right.is_empty() {
                    String::new()
                } else {
                    format!(" {right}")
                },
                count_style,
            ),
        ])));
    }

    frame.render_widget(List::new(items), inner);
}

fn render_feed_pane(frame: &mut Frame<'_>, area: Rect, app: &mut AppState, emit_media: bool) {
    let focused = app.focus == Focus::Timeline && matches!(app.overlay, Overlay::None);
    let border_style = if focused {
        Style::default().fg(ACCENT)
    } else {
        Style::default().fg(MUTED)
    };

    let kind = app.current_feed_kind().clone();
    let (
        is_loading,
        is_loading_more,
        profile_header,
        tweets,
        selected,
        mut scroll_top,
        mut scroll_line_offset,
        prev_vp_h,
        prev_sel_h,
    ) = {
        let view = app.feed_views.get(&kind);
        (
            view.is_some_and(|v| v.loading),
            view.is_some_and(|v| v.loading_more),
            view.and_then(|v| v.profile.clone()),
            view.map_or_else(Vec::new, |v| v.tweets.clone()),
            view.map_or(0, |v| v.selected),
            view.map_or(0, |v| v.scroll_top),
            view.map_or(0, |v| v.scroll_line_offset),
            view.map_or(0, |v| v.last_viewport_height),
            view.map_or(0, |v| v.selected_card_height),
        )
    };

    let bottom_badge = if is_loading {
        format!(" {} 正在同步… ", app.spinner_char())
    } else if is_loading_more {
        format!(" {} 加载更多… ", app.spinner_char())
    } else if prev_vp_h > 0 && prev_sel_h > prev_vp_h {
        let max_off = prev_sel_h.saturating_sub(prev_vp_h);
        format!(" ↕ 长文阅读 {}/{} · j/k 滚动 ", scroll_line_offset.min(max_off), max_off)
    } else {
        String::new()
    };

    let top_title = if is_loading {
        format!(" {} · {} 正在刷新… ", kind.title(), app.spinner_char())
    } else {
        format!(" {} · R 刷新 ", kind.title())
    };
    let mut block = Block::new()
        .title(top_title)
        .borders(Borders::ALL)
        .border_style(border_style);
    if !bottom_badge.is_empty() {
        block = block.title_bottom(Line::from(Span::styled(
            bottom_badge,
            Style::default().fg(WARNING),
        )));
    }
    let mut inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.width < 10 || inner.height < 2 {
        return;
    }

    if let Some(prof) = &profile_header {
        let fallback_av = tweets
            .first()
            .filter(|t| t.author_handle.eq_ignore_ascii_case(&prof.handle))
            .map_or("", |t| t.author_avatar_url.as_str());
        let mut prof_av_slot = None;
        let header_h = render_profile_banner(
            frame,
            inner,
            prof,
            fallback_av,
            app.config.messages.images.inline(),
            &mut prof_av_slot,
        );
        if emit_media && let Some(slot) = prof_av_slot {
            app.media_slots.push(slot);
        }
        inner.y = inner.y.saturating_add(header_h);
        inner.height = inner.height.saturating_sub(header_h);
        if inner.height < 2 {
            return;
        }
    }

    if tweets.is_empty() {
        let empty_msg = if is_loading {
            format!("{} 正在通过 Chrome 桥接拉取推文…", app.spinner_char())
        } else if !app.bridge_connected {
            "尚未连接 Chrome 桥接 · 请运行 `tx extension install` 并在 Chrome 加载插件".to_owned()
        } else if !app.signed_in {
            "Chrome 中尚未登录 X · 请在 Chrome 打开 https://x.com 登录账号".to_owned()
        } else {
            "当前列表暂无推文 · 按 R 刷新".to_owned()
        };
        let y_mid = inner.y + inner.height / 2;
        frame.render_widget(
            Paragraph::new(empty_msg).style(Style::default().fg(MUTED)),
            Rect::new(inner.x + 2, y_mid, inner.width.saturating_sub(4), 1),
        );
        return;
    }

    let mut hitboxes = Vec::new();
    let mut quote_hitboxes = Vec::new();
    let mut expand_hitboxes = Vec::new();
    let mut sensitive_hitboxes = Vec::new();
    let mut slots = Vec::new();
    let mut untranslated = Vec::new();
    let mut out_vp_h = 0_u16;
    let mut out_sel_h = 0_u16;
    render_tweet_list(
        frame,
        inner,
        &tweets,
        None,
        matches!(kind, crate::model::FeedKind::LikedMe),
        selected.min(tweets.len() - 1),
        focused,
        &mut scroll_top,
        &mut scroll_line_offset,
        &mut out_vp_h,
        &mut out_sel_h,
        app,
        &mut hitboxes,
        &mut quote_hitboxes,
        &mut expand_hitboxes,
        &mut sensitive_hitboxes,
        &mut slots,
        &mut untranslated,
    );
    if let Some(view) = app.feed_views.get_mut(&kind) {
        view.scroll_top = scroll_top;
        view.scroll_line_offset = scroll_line_offset;
        view.last_viewport_height = out_vp_h;
        view.selected_card_height = out_sel_h;
    }
    app.timeline_hitboxes = hitboxes;
    app.timeline_quote_hitboxes = quote_hitboxes;
    app.timeline_expand_hitboxes = expand_hitboxes;
    app.timeline_sensitive_hitboxes = sensitive_hitboxes;
    if emit_media {
        app.media_slots.extend(slots);
        app.visible_untranslated.extend(untranslated);
    }
}

fn render_thread_pane(frame: &mut Frame<'_>, area: Rect, app: &mut AppState, emit_media: bool) {
    let focused = app.focus == Focus::Thread && matches!(app.overlay, Overlay::None);
    let border_style = if focused {
        Style::default().fg(ACCENT)
    } else {
        Style::default().fg(MUTED)
    };

    let Some((
        depth,
        focal_id,
        is_loading,
        is_loading_more,
        tweets,
        selected,
        mut scroll_top,
        mut scroll_line_offset,
        prev_vp_h,
        prev_sel_h,
    )) = app.thread_stack.last().map(|t| {
        (
            app.thread_stack.len(),
            t.focal_id.clone(),
            t.loading,
            t.loading_more,
            t.tweets.clone(),
            t.selected,
            t.scroll_top,
            t.scroll_line_offset,
            t.last_viewport_height,
            t.selected_card_height,
        )
    })
    else {
        return;
    };

    let focal_author = tweets
        .iter()
        .find(|t| t.id == focal_id)
        .map(|t| format!("@{} · ", t.author_handle))
        .unwrap_or_default();

    let title = if depth > 1 {
        format!(" 引用与上下文 #{depth} · {focal_author}Left 返回上一层 · Esc 关闭 ")
    } else {
        format!(" 详情与评论 · {focal_author}Left 回列表 · Esc 关闭 ")
    };

    let bottom_badge = if is_loading {
        format!(" {} 正在加载评论… ", app.spinner_char())
    } else if is_loading_more {
        format!(" {} 加载更多回复… ", app.spinner_char())
    } else if prev_vp_h > 0 && prev_sel_h > prev_vp_h {
        let max_off = prev_sel_h.saturating_sub(prev_vp_h);
        format!(" ↕ 长文阅读 {}/{} · j/k 滚动 ", scroll_line_offset.min(max_off), max_off)
    } else {
        String::new()
    };

    let mut block = Block::new()
        .title(title)
        .borders(Borders::ALL)
        .border_style(border_style);
    if !bottom_badge.is_empty() {
        block = block.title_bottom(Line::from(Span::styled(
            bottom_badge,
            Style::default().fg(WARNING),
        )));
    }
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.width < 10 || inner.height < 2 || tweets.is_empty() {
        return;
    }

    let mut hitboxes = Vec::new();
    let mut quote_hitboxes = Vec::new();
    let mut expand_hitboxes = Vec::new();
    let mut sensitive_hitboxes = Vec::new();
    let mut slots = Vec::new();
    let mut untranslated = Vec::new();
    let mut out_vp_h = 0_u16;
    let mut out_sel_h = 0_u16;
    render_tweet_list(
        frame,
        inner,
        &tweets,
        Some(focal_id.as_str()),
        true,
        selected.min(tweets.len() - 1),
        focused,
        &mut scroll_top,
        &mut scroll_line_offset,
        &mut out_vp_h,
        &mut out_sel_h,
        app,
        &mut hitboxes,
        &mut quote_hitboxes,
        &mut expand_hitboxes,
        &mut sensitive_hitboxes,
        &mut slots,
        &mut untranslated,
    );
    if let Some(thread) = app.thread_stack.last_mut() {
        thread.scroll_top = scroll_top;
        thread.scroll_line_offset = scroll_line_offset;
        thread.last_viewport_height = out_vp_h;
        thread.selected_card_height = out_sel_h;
    }
    app.thread_hitboxes = hitboxes;
    app.thread_quote_hitboxes = quote_hitboxes;
    app.thread_expand_hitboxes = expand_hitboxes;
    app.thread_sensitive_hitboxes = sensitive_hitboxes;
    if emit_media {
        app.media_slots.extend(slots);
        app.visible_untranslated.extend(untranslated);
    }
}

#[allow(clippy::too_many_arguments)]
fn render_tweet_list(
    frame: &mut Frame<'_>,
    inner: Rect,
    tweets: &[Tweet],
    focal_id: Option<&str>,
    show_liked_banner: bool,
    selected: usize,
    pane_focused: bool,
    scroll_top: &mut usize,
    scroll_line_offset: &mut u16,
    out_viewport_h: &mut u16,
    out_selected_h: &mut u16,
    app: &AppState,
    hitboxes: &mut Vec<(Rect, usize)>,
    quote_hitboxes: &mut Vec<(Rect, usize)>,
    expand_hitboxes: &mut Vec<(Rect, usize)>,
    sensitive_hitboxes: &mut Vec<(Rect, usize)>,
    media_slots: &mut Vec<MediaSlot>,
    untranslated: &mut Vec<(String, String)>,
) {
    let inline_images = app.config.messages.images.inline();
    let spacing = app.config.messages.spacing;
    let focal_pos = focal_id.and_then(|fid| tweets.iter().position(|t| t.id == fid));
    let in_thread_pane = focal_id.is_some();

    let card_layouts: Vec<PreparedCard> = tweets
        .iter()
        .enumerate()
        .map(|(idx, tw)| {
            let role = match focal_pos {
                Some(fp) if idx < fp => ThreadRole::AncestorContext,
                Some(fp) if idx == fp => ThreadRole::FocalPost,
                _ => ThreadRole::Normal,
            };
            prepare_card(
                tw,
                role,
                in_thread_pane,
                show_liked_banner && (!in_thread_pane || role == ThreadRole::FocalPost),
                idx == selected,
                pane_focused,
                inner.width,
                inline_images,
                &app.hidden_translations,
                &app.expanded_tweets,
                &app.hydrating_tweets,
                &app.revealed_sensitive_media,
                app.spinner_char(),
            )
        })
        .collect();

    *out_viewport_h = inner.height;
    let selected_h = card_layouts.get(selected).map_or(0, |c| c.total_height);
    *out_selected_h = selected_h;

    if selected_h > inner.height {
        *scroll_top = selected;
        let max_off = selected_h.saturating_sub(inner.height);
        *scroll_line_offset = (*scroll_line_offset).min(max_off);
    } else {
        *scroll_line_offset = 0;
        if selected < *scroll_top {
            *scroll_top = selected;
        } else {
            loop {
                let span_height: u16 = card_layouts[*scroll_top..=selected]
                    .iter()
                    .map(|c| c.total_height + spacing)
                    .sum();
                if span_height <= inner.height || *scroll_top >= selected {
                    break;
                }
                *scroll_top += 1;
            }
        }
    }

    let mut cursor_y = inner.y;
    let bottom_y = inner.y.saturating_add(inner.height);

    for (idx, card) in card_layouts.iter().enumerate().skip(*scroll_top) {
        if cursor_y >= bottom_y {
            break;
        }
        let skip_top = if idx == *scroll_top {
            *scroll_line_offset
        } else {
            0
        };
        let remaining_card_h = card.total_height.saturating_sub(skip_top);
        if remaining_card_h == 0 {
            continue;
        }
        let avail_h = bottom_y.saturating_sub(cursor_y);
        let draw_h = remaining_card_h.min(avail_h);
        let card_rect = Rect::new(inner.x, cursor_y, inner.width, draw_h);
        hitboxes.push((card_rect, idx));

        let push_span_hitbox =
            |span: Option<(u16, u16)>, target: &mut Vec<(Rect, usize)>| {
                if let Some((s_start, s_len)) = span {
                    let s_end = s_start.saturating_add(s_len);
                    if s_end > skip_top {
                        let vis_start = s_start.saturating_sub(skip_top);
                        let vis_y = cursor_y.saturating_add(vis_start);
                        if vis_y < bottom_y {
                            let vis_len = s_end
                                .saturating_sub(s_start.max(skip_top))
                                .min(bottom_y.saturating_sub(vis_y));
                            if vis_len > 0 {
                                target.push((Rect::new(inner.x, vis_y, inner.width, vis_len), idx));
                            }
                        }
                    }
                }
            };
        push_span_hitbox(card.quote_line_span, quote_hitboxes);
        push_span_hitbox(card.expand_line_span, expand_hitboxes);
        push_span_hitbox(card.sensitive_line_span, sensitive_hitboxes);

        let tw_ref = &tweets[idx];
        if !app.hidden_translations.contains(&tw_ref.id) && tw_ref.needs_chinese_translation() {
            untranslated.push((tw_ref.id.clone(), tw_ref.text.clone()));
        }
        if let Some(q) = &tw_ref.quoted
            && !app.hidden_translations.contains(&q.id)
            && q.needs_chinese_translation()
        {
            untranslated.push((q.id.clone(), q.text.clone()));
        }

        let bg = app
            .config
            .messages
            .background(idx % 2 == 1, app.terminal_bg);
        if bg != Color::Reset {
            frame.render_widget(Block::new().style(Style::default().bg(bg)), card_rect);
        }

        let mut skip = skip_top;
        let mut row_y = cursor_y;
        for line in &card.top_lines {
            if skip > 0 {
                skip -= 1;
                continue;
            }
            if row_y >= bottom_y {
                break;
            }
            frame.render_widget(
                Paragraph::new(line.clone()),
                Rect::new(inner.x, row_y, inner.width, 1),
            );
            row_y += 1;
        }

        if let Some((av_url, av_start)) = &card.focal_avatar {
            let av_w = 4_u16;
            let av_h = 2_u16;
            let av_end = av_start.saturating_add(av_h);
            if skip_top < av_end {
                let av_skip = skip_top.saturating_sub(*av_start);
                let vis_row_off = av_start.saturating_sub(skip_top);
                let av_y = cursor_y.saturating_add(vis_row_off);
                if av_y < bottom_y && inner.width > 6 {
                    let vis_h = (av_h - av_skip).min(bottom_y.saturating_sub(av_y));
                    media_slots.push(MediaSlot {
                        source: MediaSource::Url(av_url.clone()),
                        viewport: Rect::new(
                            inner.x.saturating_add(2),
                            av_y,
                            av_w.min(inner.width.saturating_sub(3)),
                            vis_h,
                        ),
                        offset: -i16::try_from(av_skip).unwrap_or(0),
                        size: Size::new(av_w, av_h),
                    });
                }
            }
        }

        if let Some((img_url, img_w, img_h)) = &card.inline_media {
            if skip >= *img_h {
                skip -= *img_h;
            } else if row_y < bottom_y {
                let img_skip = skip;
                skip = 0;
                let visible_img_h = (*img_h - img_skip).min(bottom_y.saturating_sub(row_y));
                let img_rect = Rect::new(
                    inner.x.saturating_add(2),
                    row_y,
                    (*img_w).min(inner.width.saturating_sub(3)),
                    visible_img_h,
                );
                media_slots.push(MediaSlot {
                    source: MediaSource::Url(img_url.clone()),
                    viewport: img_rect,
                    offset: -i16::try_from(img_skip).unwrap_or(0),
                    size: Size::new(img_rect.width, *img_h),
                });
                if !app.media_paths.contains_key(img_url) {
                    let msg = if let Some(err) = app.media_failures.get(img_url) {
                        format!("⚠ 图片加载失败: {err}")
                    } else {
                        "🖼 正在加载配图预览… · 按 o 放大".to_owned()
                    };
                    frame.render_widget(
                        Paragraph::new(msg).style(Style::default().fg(MUTED)),
                        Rect::new(img_rect.x, img_rect.y, img_rect.width, 1),
                    );
                }
                row_y = row_y.saturating_add(visible_img_h);
            }
        }

        for line in &card.bottom_lines {
            if skip > 0 {
                skip -= 1;
                continue;
            }
            if row_y >= bottom_y {
                break;
            }
            frame.render_widget(
                Paragraph::new(line.clone()),
                Rect::new(inner.x, row_y, inner.width, 1),
            );
            row_y += 1;
        }

        cursor_y = cursor_y
            .saturating_add(remaining_card_h)
            .saturating_add(spacing);
    }
}

fn render_profile_banner(
    frame: &mut Frame<'_>,
    area: Rect,
    prof: &UserProfile,
    fallback_avatar: &str,
    inline_images: bool,
    avatar_slot: &mut Option<MediaSlot>,
) -> u16 {
    let av_url = if !prof.avatar_url.is_empty() {
        prof.avatar_url.as_str()
    } else {
        fallback_avatar
    };
    let show_avatar = inline_images && !av_url.is_empty() && area.width >= 26 && area.height >= 4;
    let pad = if show_avatar { "        " } else { " " };
    let text_w = usize::from(area.width.saturating_sub(if show_avatar { 9 } else { 2 })).max(10);

    let mut lines = Vec::new();
    let badge = if prof.verified { " ✓" } else { "" };

    if show_avatar {
        lines.push(Line::from(vec![
            Span::raw(pad),
            Span::styled(
                sanitize_terminal_line(&prof.name),
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(" @{}{badge}", prof.handle),
                Style::default().fg(ACCENT),
            ),
        ]));
        lines.push(Line::from(vec![
            Span::raw(pad),
            Span::styled(
                format!(
                    "关注 {} · 粉丝 {}",
                    format_compact_count(prof.following_count),
                    format_compact_count(prof.followers_count)
                ),
                Style::default().fg(MUTED),
            ),
        ]));
        let bio_rows: Vec<String> = if prof.bio.trim().is_empty() {
            Vec::new()
        } else {
            wrap_cells(&sanitize_terminal_line(&prof.bio), text_w)
                .into_iter()
                .take(2)
                .collect()
        };
        if bio_rows.is_empty() {
            lines.push(Line::from(Span::raw(pad)));
        } else {
            for wrapped in bio_rows {
                lines.push(Line::from(Span::styled(
                    format!("{pad}{wrapped}"),
                    Style::default().fg(Color::Gray),
                )));
            }
        }
        *avatar_slot = Some(MediaSlot {
            source: MediaSource::Url(av_url.to_owned()),
            viewport: Rect::new(area.x.saturating_add(1), area.y, 6, 3),
            offset: 0,
            size: Size::new(6, 3),
        });
    } else {
        lines.push(Line::from(vec![
            Span::styled(
                format!(" {} ", sanitize_terminal_line(&prof.name)),
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("@{}{badge}  ", prof.handle),
                Style::default().fg(ACCENT),
            ),
            Span::styled(
                format!(
                    "关注 {} · 粉丝 {}",
                    format_compact_count(prof.following_count),
                    format_compact_count(prof.followers_count)
                ),
                Style::default().fg(MUTED),
            ),
        ]));
        if !prof.bio.trim().is_empty() {
            for wrapped in wrap_cells(&sanitize_terminal_line(&prof.bio), text_w)
                .into_iter()
                .take(2)
            {
                lines.push(Line::from(Span::styled(
                    format!(" {wrapped}"),
                    Style::default().fg(Color::Gray),
                )));
            }
        }
    }

    lines.push(Line::from(Span::styled(
        "─".repeat(usize::from(area.width)),
        Style::default().fg(MUTED),
    )));
    let h = u16::try_from(lines.len()).unwrap_or(2).min(area.height);
    frame.render_widget(
        Paragraph::new(lines),
        Rect::new(area.x, area.y, area.width, h),
    );
    h
}

struct PreparedCard {
    top_lines: Vec<Line<'static>>,
    focal_avatar: Option<(String, u16)>,
    quote_line_span: Option<(u16, u16)>,
    expand_line_span: Option<(u16, u16)>,
    sensitive_line_span: Option<(u16, u16)>,
    inline_media: Option<(String, u16, u16)>,
    bottom_lines: Vec<Line<'static>>,
    total_height: u16,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum ThreadRole {
    Normal,
    AncestorContext,
    FocalPost,
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn prepare_card(
    tw: &Tweet,
    role: ThreadRole,
    in_thread_pane: bool,
    show_liked_banner: bool,
    selected: bool,
    pane_focused: bool,
    width: u16,
    inline_images: bool,
    hidden_translations: &std::collections::HashSet<String>,
    expanded_tweets: &std::collections::HashSet<String>,
    hydrating_tweets: &std::collections::HashSet<String>,
    revealed_sensitive: &std::collections::HashSet<String>,
    spinner: &str,
) -> PreparedCard {
    let marker = if selected { "▌ " } else { "  " };
    let marker_style = if selected && pane_focused {
        Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)
    } else if selected {
        Style::default().fg(Color::Gray)
    } else {
        Style::default().fg(MUTED)
    };
    let text_width = usize::from(width.saturating_sub(3)).max(10);
    let user_expanded = expanded_tweets.contains(&tw.id);
    let auto_full = matches!(role, ThreadRole::FocalPost | ThreadRole::AncestorContext);
    let show_full = auto_full || user_expanded;
    let is_hydrating = hydrating_tweets.contains(&tw.id);

    let max_main_lines = if show_full {
        usize::MAX
    } else if in_thread_pane {
        THREAD_REPLY_COLLAPSE_LINES
    } else {
        TIMELINE_COLLAPSE_LINES
    };
    let max_quote_lines = if show_full {
        usize::MAX
    } else if in_thread_pane {
        THREAD_REPLY_QUOTE_COLLAPSE_LINES
    } else {
        TIMELINE_QUOTE_COLLAPSE_LINES
    };

    let mut top_lines = Vec::new();
    let mut expand_line_span = None;
    let mut hidden_main_lines = 0_usize;
    let mut total_main_lines = 0_usize;

    match role {
        ThreadRole::AncestorContext => {
            top_lines.push(Line::from(vec![
                Span::styled(marker.to_owned(), marker_style),
                Span::styled("↑ 上文对话脉络", Style::default().fg(WARNING)),
            ]));
        }
        ThreadRole::FocalPost => {
            top_lines.push(Line::from(vec![
                Span::styled(marker.to_owned(), marker_style),
                Span::styled(
                    "◆ 当前查看原帖",
                    Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
                ),
            ]));
        }
        ThreadRole::Normal => {}
    }

    if show_liked_banner
        && let Some(like_note) = &tw.liked_by_summary
        && !like_note.trim().is_empty()
    {
        top_lines.push(Line::from(vec![
            Span::styled(marker.to_owned(), marker_style),
            Span::styled(
                format!("♥ {}", sanitize_terminal_line(like_note)),
                Style::default().fg(LIKE_COLOR).add_modifier(Modifier::BOLD),
            ),
        ]));
    }

    if let Some(reposter) = &tw.reposted_by {
        top_lines.push(Line::from(vec![
            Span::styled(marker.to_owned(), marker_style),
            Span::styled(
                format!("🔁 {} 转推", sanitize_terminal_line(reposter)),
                Style::default().fg(RETWEET_COLOR),
            ),
        ]));
    }

    if let Some(reply_to) = &tw.in_reply_to_handle {
        top_lines.push(Line::from(vec![
            Span::styled(marker.to_owned(), marker_style),
            Span::styled(
                format!("↳ 回复 @{}", sanitize_terminal_line(reply_to)),
                Style::default().fg(MUTED),
            ),
        ]));
    }

    let rel_time = tw.relative_time();
    let verified = if tw.author_verified { " ✓" } else { "" };
    let mut focal_avatar = None;
    let show_focal_avatar = inline_images
        && role == ThreadRole::FocalPost
        && !tw.author_avatar_url.is_empty()
        && width >= 26;

    if show_focal_avatar {
        let av_start = u16::try_from(top_lines.len()).unwrap_or(0);
        top_lines.push(Line::from(vec![
            Span::styled(marker.to_owned(), marker_style),
            Span::raw("     "),
            Span::styled(
                sanitize_terminal_line(&tw.author_name),
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(verified.to_owned(), Style::default().fg(ACCENT)),
        ]));
        top_lines.push(Line::from(vec![
            Span::styled(marker.to_owned(), marker_style),
            Span::raw("     "),
            Span::styled(
                format!("@{}", sanitize_terminal_line(&tw.author_handle)),
                Style::default().fg(ACCENT),
            ),
            Span::styled(
                if rel_time.is_empty() {
                    String::new()
                } else {
                    format!(" · {rel_time}")
                },
                Style::default().fg(MUTED),
            ),
        ]));
        focal_avatar = Some((tw.author_avatar_url.clone(), av_start));
    } else {
        top_lines.push(Line::from(vec![
            Span::styled(marker.to_owned(), marker_style),
            Span::styled(
                sanitize_terminal_line(&tw.author_name),
                Style::default()
                    .fg(if selected { Color::White } else { Color::Reset })
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(" @{}{verified}", sanitize_terminal_line(&tw.author_handle)),
                Style::default().fg(ACCENT),
            ),
            Span::styled(
                if rel_time.is_empty() {
                    String::new()
                } else {
                    format!(" · {rel_time}")
                },
                Style::default().fg(MUTED),
            ),
        ]));
    }

    let shown_main_translation = !hidden_translations.contains(&tw.id)
        && tw
            .translation
            .as_ref()
            .is_some_and(|t| !t.trim().is_empty());

    if shown_main_translation && let Some(tr) = &tw.translation {
        let clean_tr = crate::model::sanitize_terminal_text(tr);
        let tr_label = tw.translation_label();
        let tr_rows = wrap_cells(&clean_tr, text_width.max(12));
        total_main_lines = tr_rows.len();
        hidden_main_lines = total_main_lines.saturating_sub(max_main_lines);
        top_lines.push(Line::from(vec![
            Span::styled(marker.to_owned(), marker_style),
            Span::styled(tr_label, Style::default().fg(MUTED)),
        ]));
        for row in tr_rows.into_iter().take(max_main_lines) {
            top_lines.push(Line::from(vec![
                Span::styled(marker.to_owned(), marker_style),
                Span::styled(row, Style::default().fg(TRANSLATION_COLOR)),
            ]));
        }
    } else {
        let clean_body = crate::model::sanitize_terminal_text(&tw.text);
        if !clean_body.is_empty() {
            let body_rows = wrap_cells(&clean_body, text_width);
            total_main_lines = body_rows.len();
            hidden_main_lines = total_main_lines.saturating_sub(max_main_lines);
            for row in body_rows.into_iter().take(max_main_lines) {
                top_lines.push(Line::from(vec![
                    Span::styled(marker.to_owned(), marker_style),
                    Span::raw(row),
                ]));
            }
        }
    }

    if is_hydrating {
        let exp_y = u16::try_from(top_lines.len()).unwrap_or(0);
        top_lines.push(Line::from(vec![
            Span::styled(marker.to_owned(), marker_style),
            Span::styled(
                format!("{spinner} 正在加载完整帖子全文…"),
                Style::default().fg(WARNING),
            ),
        ]));
        expand_line_span = Some((exp_y, 1));
    } else if !auto_full && (hidden_main_lines > 0 || tw.is_truncated) {
        let exp_y = u16::try_from(top_lines.len()).unwrap_or(0);
        let prompt = if hidden_main_lines > 0 && tw.is_truncated {
            format!("▾ 显示更多 · 余下 {hidden_main_lines}+ 行 · 按 z 或点击展开全文")
        } else if hidden_main_lines > 0 {
            format!("▾ 显示更多 · 余下 {hidden_main_lines} 行 · 按 z 或点击展开全文")
        } else {
            "▾ 显示更多 · 按 z 或点击加载完整全文".to_owned()
        };
        top_lines.push(Line::from(vec![
            Span::styled(marker.to_owned(), marker_style),
            Span::styled(
                prompt,
                Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
            ),
        ]));
        expand_line_span = Some((exp_y, 1));
    }

    let mut quote_line_span = None;
    let mut total_quote_lines = 0_usize;
    if let Some(q) = &tw.quoted {
        let q_start = u16::try_from(top_lines.len()).unwrap_or(0);
        let q_header = format!(
            "┌ {} @{}",
            sanitize_terminal_line(&q.author_name),
            sanitize_terminal_line(&q.author_handle)
        );
        top_lines.push(Line::from(vec![
            Span::styled(marker.to_owned(), marker_style),
            Span::styled(q_header, Style::default().fg(ACCENT)),
            Span::styled(" · e 或点击看原帖", Style::default().fg(MUTED)),
        ]));

        let shown_quote_translation = !hidden_translations.contains(&q.id)
            && q.translation
                .as_ref()
                .is_some_and(|t| !t.trim().is_empty());

        let hidden_quote_lines;
        if shown_quote_translation && let Some(q_tr) = &q.translation {
            let clean_qtr = crate::model::sanitize_terminal_text(q_tr);
            let q_label = q.translation_label();
            let q_rows = wrap_cells(&clean_qtr, text_width.saturating_sub(3).max(12));
            total_quote_lines = q_rows.len();
            hidden_quote_lines = total_quote_lines.saturating_sub(max_quote_lines);
            top_lines.push(Line::from(vec![
                Span::styled(marker.to_owned(), marker_style),
                Span::styled(format!("│ {q_label}"), Style::default().fg(MUTED)),
            ]));
            for q_row in q_rows.into_iter().take(max_quote_lines) {
                top_lines.push(Line::from(vec![
                    Span::styled(marker.to_owned(), marker_style),
                    Span::styled("│ ", Style::default().fg(MUTED)),
                    Span::styled(q_row, Style::default().fg(TRANSLATION_COLOR)),
                ]));
            }
        } else {
            let q_text = crate::model::sanitize_terminal_text(&q.text);
            let q_rows = wrap_cells(&q_text, text_width.saturating_sub(3));
            total_quote_lines = q_rows.len();
            hidden_quote_lines = total_quote_lines.saturating_sub(max_quote_lines);
            for q_row in q_rows.into_iter().take(max_quote_lines) {
                top_lines.push(Line::from(vec![
                    Span::styled(marker.to_owned(), marker_style),
                    Span::styled("│ ", Style::default().fg(MUTED)),
                    Span::styled(q_row, Style::default().fg(Color::Gray)),
                ]));
            }
        }
        let q_end = u16::try_from(top_lines.len()).unwrap_or(q_start);
        quote_line_span = Some((q_start, q_end.saturating_sub(q_start).max(1)));

        if !auto_full && (hidden_quote_lines > 0 || q.is_truncated) {
            let q_exp_y = u16::try_from(top_lines.len()).unwrap_or(0);
            let q_prompt = if hidden_quote_lines > 0 {
                format!("│ ▾ 引用余下 {hidden_quote_lines} 行 · 按 z 或点击展开 · 按 e 看原帖")
            } else {
                "│ ▾ 引用含更多长文 · 按 z 或点击展开 · 按 e 看原帖".to_owned()
            };
            top_lines.push(Line::from(vec![
                Span::styled(marker.to_owned(), marker_style),
                Span::styled(q_prompt, Style::default().fg(ACCENT)),
            ]));
            if expand_line_span.is_none() {
                expand_line_span = Some((q_exp_y, 1));
            }
        }
    }

    let collapse_threshold_main = if in_thread_pane {
        THREAD_REPLY_COLLAPSE_LINES
    } else {
        TIMELINE_COLLAPSE_LINES
    };
    let collapse_threshold_quote = if in_thread_pane {
        THREAD_REPLY_QUOTE_COLLAPSE_LINES
    } else {
        TIMELINE_QUOTE_COLLAPSE_LINES
    };
    if !auto_full
        && user_expanded
        && !is_hydrating
        && (total_main_lines > collapse_threshold_main
            || total_quote_lines > collapse_threshold_quote)
    {
        let col_y = u16::try_from(top_lines.len()).unwrap_or(0);
        top_lines.push(Line::from(vec![
            Span::styled(marker.to_owned(), marker_style),
            Span::styled(
                "▴ 收起全文 · 按 z 或点击折叠",
                Style::default().fg(ACCENT),
            ),
        ]));
        expand_line_span = Some((col_y, 1));
    }

    let primary_media = tw
        .media
        .first()
        .or_else(|| tw.quoted.as_ref().and_then(|q| q.media.first()));
    let media_count = if !tw.media.is_empty() {
        tw.media.len()
    } else {
        tw.quoted.as_ref().map_or(0, |q| q.media.len())
    };

    let mut inline_media = None;
    let mut sensitive_line_span = None;
    if let Some(m) = primary_media {
        let sensitive_info = tw.effective_sensitive_media();
        let is_sensitive_hidden = sensitive_info
            .as_ref()
            .is_some_and(|(owner_id, _)| !revealed_sensitive.contains(*owner_id));

        if let Some((_, sens_reason)) = sensitive_info
            && is_sensitive_hidden
        {
            let box_start = u16::try_from(top_lines.len()).unwrap_or(0);
            let box_inner_w = text_width.saturating_sub(2).clamp(20, 58);
            let border_color = Style::default().fg(WARNING);

            top_lines.push(Line::from(vec![
                Span::styled(marker.to_owned(), marker_style),
                Span::styled(format!("╭{}╮", "─".repeat(box_inner_w)), border_color),
            ]));

            let warn_title = match sens_reason {
                Some(r) if !r.trim().is_empty() => {
                    format!(" 🙈 内容警告：以下可能含有敏感内容 · {}", sanitize_terminal_line(r))
                }
                _ => " 🙈 内容警告：以下可能含有敏感内容".to_owned(),
            };
            let fitted_l1 = truncate_cells(&warn_title, box_inner_w.saturating_sub(1));
            let pad_l1 = " ".repeat(box_inner_w.saturating_sub(fitted_l1.width()));
            top_lines.push(Line::from(vec![
                Span::styled(marker.to_owned(), marker_style),
                Span::styled("│", border_color),
                Span::styled(
                    fitted_l1,
                    Style::default().fg(WARNING).add_modifier(Modifier::BOLD),
                ),
                Span::raw(pad_l1),
                Span::styled("│", border_color),
            ]));

            let btn = "▸ 显示原图 ";
            let btn_w = btn.width();
            let hint_raw = if box_inner_w > btn_w + 14 {
                "    按 m 或鼠标点击此处加载并显示媒体"
            } else {
                " 按 m 或点击显示"
            };
            let fitted_l2 = truncate_cells(hint_raw, box_inner_w.saturating_sub(btn_w + 1));
            let pad_l2 = " ".repeat(box_inner_w.saturating_sub(fitted_l2.width() + btn_w));
            top_lines.push(Line::from(vec![
                Span::styled(marker.to_owned(), marker_style),
                Span::styled("│", border_color),
                Span::styled(fitted_l2, Style::default().fg(MUTED)),
                Span::raw(pad_l2),
                Span::styled(btn, Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)),
                Span::styled("│", border_color),
            ]));

            top_lines.push(Line::from(vec![
                Span::styled(marker.to_owned(), marker_style),
                Span::styled(format!("╰{}╯", "─".repeat(box_inner_w)), border_color),
            ]));
            sensitive_line_span = Some((box_start, 4));
        } else {
            if sensitive_info.is_some() {
                let rev_y = u16::try_from(top_lines.len()).unwrap_or(0);
                top_lines.push(Line::from(vec![
                    Span::styled(marker.to_owned(), marker_style),
                    Span::styled(
                        "👁 已显示敏感媒体 · 再按 m 或点击此处可重新隐藏",
                        Style::default().fg(WARNING),
                    ),
                ]));
                sensitive_line_span = Some((rev_y, 1));
            }
            let badge = match m.kind.as_str() {
                "video" => format!(
                    "🎬 视频 · 共 {media_count} 项 · v IINA硬解播放 · o 封面 · p 复制封面"
                ),
                "gif" => "🎞 GIF 动图 · v IINA循环播放 · o 预览 · p 复制".to_owned(),
                _ if media_count > 1 => {
                    format!("🖼 共 {media_count} 张图片 · o 翻页预览 · p 复制图片 · O Finder")
                }
                _ => "🖼 图片 · o 放大 · p 复制图片 · O Finder".to_owned(),
            };
            top_lines.push(Line::from(vec![
                Span::styled(marker.to_owned(), marker_style),
                Span::styled(badge, Style::default().fg(Color::LightBlue)),
            ]));
            if inline_images && !m.url.is_empty() {
                let slot_w = width.saturating_sub(4).clamp(16, 44);
                inline_media = Some((m.url.clone(), slot_w, INLINE_IMG_HEIGHT));
            }
        }
    }

    let mut bottom_lines = Vec::new();
    let like_icon = if tw.favorited { "♥" } else { "♡" };
    let like_style = if tw.favorited {
        Style::default().fg(LIKE_COLOR).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(MUTED)
    };
    let rt_style = if tw.retweeted {
        Style::default()
            .fg(RETWEET_COLOR)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(MUTED)
    };
    let bm_label = if tw.bookmarked { " ★已收藏" } else { "" };

    let mut stat_spans = vec![
        Span::styled(marker.to_owned(), marker_style),
        Span::styled(
            format!("💬 {:<5}", format_compact_count(tw.reply_count)),
            Style::default().fg(MUTED),
        ),
        Span::styled(
            format!("🔁 {:<5}", format_compact_count(tw.retweet_count)),
            rt_style,
        ),
        Span::styled(
            format!("{like_icon} {:<5}", format_compact_count(tw.like_count)),
            like_style,
        ),
    ];
    if tw.view_count > 0 {
        stat_spans.push(Span::styled(
            format!("👁 {}", format_compact_count(tw.view_count)),
            Style::default().fg(MUTED),
        ));
    }
    if !bm_label.is_empty() {
        stat_spans.push(Span::styled(
            bm_label.to_owned(),
            Style::default()
                .fg(BOOKMARK_COLOR)
                .add_modifier(Modifier::BOLD),
        ));
    }
    bottom_lines.push(Line::from(stat_spans));
    bottom_lines.push(Line::from(Span::styled(
        "─".repeat(usize::from(width)),
        Style::default().fg(Color::DarkGray),
    )));

    let top_h = u16::try_from(top_lines.len()).unwrap_or(1);
    let img_h = inline_media.as_ref().map_or(0, |(_, _, h)| *h);
    let bot_h = u16::try_from(bottom_lines.len()).unwrap_or(1);

    PreparedCard {
        top_lines,
        focal_avatar,
        quote_line_span,
        expand_line_span,
        sensitive_line_span,
        inline_media,
        bottom_lines,
        total_height: top_h + img_h + bot_h,
    }
}

fn render_compose_box(frame: &mut Frame<'_>, area: Rect, app: &AppState) {
    let focused = app.focus == Focus::Compose && matches!(app.overlay, Overlay::None);
    let char_count = app.compose_input.grapheme_count();
    let media_tag = if app.compose_media.is_empty() {
        String::new()
    } else {
        format!(" · 📎 已附 {}/4 张图", app.compose_media.len())
    };
    let title = match &app.compose_target {
        ComposeTarget::NewPost => format!(" 发推 · {char_count}/280{media_tag} "),
        ComposeTarget::Reply { author_handle, .. } => {
            format!(" 回复 @{author_handle} · {char_count}/280{media_tag} ")
        }
        ComposeTarget::Quote { author_handle, .. } => {
            format!(" 引用 @{author_handle} · {char_count}/280{media_tag} ")
        }
    };

    let border_style = if focused {
        Style::default().fg(ACCENT)
    } else {
        Style::default().fg(MUTED)
    };
    let block = Block::new()
        .title(title)
        .borders(Borders::ALL)
        .border_style(border_style);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.height == 0 || inner.width == 0 {
        return;
    }

    let mut text_area = inner;
    match &app.compose_target {
        ComposeTarget::NewPost => {}
        ComposeTarget::Reply { excerpt, .. } | ComposeTarget::Quote { excerpt, .. } => {
            if text_area.height > 1 {
                let snippet =
                    truncate_cells(excerpt, usize::from(text_area.width.saturating_sub(4)));
                frame.render_widget(
                    Paragraph::new(format!("↳ {snippet}")).style(Style::default().fg(MUTED)),
                    Rect::new(text_area.x, text_area.y, text_area.width, 1),
                );
                text_area.y += 1;
                text_area.height -= 1;
            }
        }
    }

    if !app.compose_media.is_empty() && text_area.height > 1 {
        let names = app
            .compose_media
            .iter()
            .enumerate()
            .map(|(i, m)| format!("#{} {} ({}KB)", i + 1, m.label, (m.size_bytes / 1024).max(1)))
            .collect::<Vec<_>>()
            .join("  ");
        let summary = truncate_cells(
            &format!("🖼 {names} · Ctrl-O 预览 · Ctrl-D 移除"),
            usize::from(text_area.width.saturating_sub(1)),
        );
        frame.render_widget(
            Paragraph::new(summary).style(Style::default().fg(Color::LightBlue)),
            Rect::new(text_area.x, text_area.y, text_area.width, 1),
        );
        text_area.y += 1;
        text_area.height -= 1;
    }

    if app.posting {
        frame.render_widget(
            Paragraph::new(format!("{} 正在发布到 X…", app.spinner_char()))
                .style(Style::default().fg(WARNING)),
            text_area,
        );
        return;
    }

    if app.compose_input.is_empty() && !focused {
        let hint = if app.compose_media.is_empty() {
            "Enter 详情 · R 刷新主页 · z 展开 · l 点赞 · r 回复 · s 卡片截图 · p 复制图片 · Y 链接 · ? 帮助"
        } else {
            "草稿含待发图片 · 按 i 进入编辑框并按 Enter 唤起官方预填发帖框"
        };
        frame.render_widget(
            Paragraph::new(hint).style(Style::default().fg(MUTED)),
            text_area,
        );
        return;
    }

    if app.compose_input.is_empty() && focused {
        let ghost = if app.compose_media.is_empty() {
            format!("{} · Ctrl-V 粘贴截图", app.config.ghost_text)
        } else {
            "按 Enter 唤起 X 官方发帖框并将图片写入剪贴板 · Ctrl-O 预览 · Ctrl-D 移除".to_owned()
        };
        frame.render_widget(
            Paragraph::new(ghost).style(Style::default().fg(MUTED)),
            text_area,
        );
        frame.set_cursor_position((text_area.x, text_area.y));
        return;
    }

    let width = usize::from(text_area.width).max(1);
    let lines: Vec<Line<'static>> = wrap_cells(app.compose_input.value(), width)
        .into_iter()
        .map(Line::from)
        .collect();
    frame.render_widget(Paragraph::new(lines), text_area);

    if focused {
        let before_cursor = &app.compose_input.value()[..app.compose_input.cursor()];
        let wrapped_before = wrap_cells(before_cursor, width);
        let cur_row = u16::try_from(wrapped_before.len().saturating_sub(1))
            .unwrap_or(0)
            .min(text_area.height.saturating_sub(1));
        let cur_col = u16::try_from(
            wrapped_before
                .last()
                .map_or(0, |s| s.width())
                .min(width.saturating_sub(1)),
        )
        .unwrap_or(0);
        frame.set_cursor_position((text_area.x + cur_col, text_area.y + cur_row));
    }
}

fn render_statusline(frame: &mut Frame<'_>, area: Rect, app: &AppState) {
    let (mode_label, mode_bg) = if !matches!(app.overlay, Overlay::None) {
        (" MODAL ", Color::Magenta)
    } else if app.focus == Focus::Compose {
        (" INSERT ", Color::Green)
    } else {
        (" NORMAL ", Color::Blue)
    };

    let viewer_label = app
        .viewer
        .as_ref()
        .filter(|v| !v.handle.is_empty())
        .map_or_else(|| "未识别账号".to_owned(), |v| format!("@{}", v.handle));

    let msg_part = app
        .status_message
        .as_ref()
        .map_or_else(String::new, |(m, _)| format!(" · {m}"));

    let conn_text = if app.bridge_connected && app.signed_in {
        match app.bridge_latency_ms {
            Some(ms) => format!("● Chrome 桥接在线 {ms}ms "),
            None => "● Chrome 桥接在线 ".to_owned(),
        }
    } else if app.bridge_connected {
        "◐ 待登录 x.com ".to_owned()
    } else {
        "○ 离线缓存 ".to_owned()
    };
    let conn_color = if app.bridge_connected && app.signed_in {
        Color::Green
    } else {
        WARNING
    };

    let tr_text = if app.auto_translate {
        "译:自动 "
    } else {
        "译:手动 "
    };
    let total = app.active_tweets().len();
    let pos_text = if total > 0 {
        format!("{}/{} ", app.selected_index() + 1, total)
    } else {
        String::new()
    };

    let right_width =
        u16::try_from(tr_text.width() + conn_text.width() + pos_text.width()).unwrap_or(24);
    let cols =
        Layout::horizontal([Constraint::Min(10), Constraint::Length(right_width)]).split(area);

    let left_line = Line::from(vec![
        Span::styled(
            mode_label,
            Style::default()
                .fg(Color::Black)
                .bg(mode_bg)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            " TermX ",
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        ),
        Span::styled(viewer_label, Style::default().fg(Color::White)),
        Span::styled(msg_part, Style::default().fg(WARNING)),
    ]);
    frame.render_widget(Paragraph::new(left_line), cols[0]);

    let right_line = Line::from(vec![
        Span::styled(
            tr_text,
            Style::default().fg(if app.auto_translate { ACCENT } else { MUTED }),
        ),
        Span::styled(conn_text, Style::default().fg(conn_color)),
        Span::styled(pos_text, Style::default().fg(MUTED)),
    ]);
    frame.render_widget(Paragraph::new(right_line), cols[1]);
}

#[allow(clippy::too_many_lines)]
fn render_overlay(frame: &mut Frame<'_>, full: Rect, app: &mut AppState) {
    match &app.overlay {
        Overlay::None => {}
        Overlay::Command {
            input,
            candidate_idx,
        } => {
            let matches = matching_commands(input.value());
            let popup_h = u16::try_from(matches.len().min(8) + 3).unwrap_or(5);
            let popup_w = full.width.saturating_sub(6).clamp(30, 76);
            let x = full.x + (full.width.saturating_sub(popup_w)) / 2;
            let y = full.y + full.height.saturating_sub(popup_h + 2);
            let rect = Rect::new(x, y, popup_w, popup_h);
            frame.render_widget(Clear, rect);

            let block = Block::new()
                .title(" 命令面板 · Tab 补全 · Esc 取消 ")
                .borders(Borders::ALL)
                .border_style(Style::default().fg(ACCENT));
            let inner = block.inner(rect);
            frame.render_widget(block, rect);

            if inner.height > 0 {
                let cmd_str = format!(":{}", input.value());
                frame.render_widget(
                    Paragraph::new(cmd_str).style(Style::default().fg(Color::White)),
                    Rect::new(inner.x, inner.y, inner.width, 1),
                );
                let cx = inner
                    .x
                    .saturating_add(1 + u16::try_from(input.cursor_display_width()).unwrap_or(0))
                    .min(inner.x + inner.width.saturating_sub(1));
                frame.set_cursor_position((cx, inner.y));

                let mut items = Vec::new();
                for (i, (cmd, desc)) in matches
                    .iter()
                    .take(usize::from(inner.height.saturating_sub(1)))
                    .enumerate()
                {
                    let hi = i == (*candidate_idx % matches.len().max(1));
                    let st = if hi {
                        Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(Color::Gray)
                    };
                    items.push(ListItem::new(Line::from(vec![
                        Span::styled(format!(" :{cmd:<14}"), st),
                        Span::styled((*desc).to_owned(), Style::default().fg(MUTED)),
                    ])));
                }
                if inner.height > 1 {
                    frame.render_widget(
                        List::new(items),
                        Rect::new(inner.x, inner.y + 1, inner.width, inner.height - 1),
                    );
                }
            }
        }
        Overlay::Help {
            filter,
            editing,
            scroll,
        } => {
            let rect = centered_rect(full, 84, 82);
            frame.render_widget(Clear, rect);
            let title = if *editing || !filter.is_empty() {
                format!(" 快捷键帮助 · 筛选: {} ", filter.value())
            } else {
                " 快捷键与命令帮助 · 按 / 搜索 · Esc 关闭 ".to_owned()
            };
            let block = Block::new()
                .title(title)
                .borders(Borders::ALL)
                .border_style(Style::default().fg(ACCENT));
            let inner = block.inner(rect);
            frame.render_widget(block, rect);

            let needle = filter.value().trim().to_lowercase();
            let lines: Vec<Line<'static>> = HELP_ENTRIES
                .iter()
                .filter(|e| {
                    needle.is_empty()
                        || e.context.to_lowercase().contains(&needle)
                        || e.keys.to_lowercase().contains(&needle)
                        || e.description.to_lowercase().contains(&needle)
                })
                .map(|e| {
                    Line::from(vec![
                        Span::styled(format!(" {:<10}", e.context), Style::default().fg(WARNING)),
                        Span::styled(
                            format!(" {:<22}", e.keys),
                            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
                        ),
                        Span::raw(e.description),
                    ])
                })
                .collect();

            frame.render_widget(Paragraph::new(lines).scroll((*scroll, 0)), inner);
        }
        Overlay::Status => {
            let rect = centered_rect(full, 72, 55);
            frame.render_widget(Clear, rect);
            let block = Block::new()
                .title(" TermX 运行状态 · Esc 关闭 ")
                .borders(Borders::ALL)
                .border_style(Style::default().fg(ACCENT));
            let inner = block.inner(rect);
            frame.render_widget(block, rect);

            let viewer_str = app.viewer.as_ref().map_or_else(
                || "未检测到登录账号".to_owned(),
                |v| format!("{} · @{}", v.name, v.handle),
            );
            let cfg_path = app
                .config_path
                .as_ref()
                .map_or_else(|| "默认配置".to_owned(), |p| p.display().to_string());

            let lines = vec![
                Line::from(vec![
                    Span::styled(" 桥接连接: ", Style::default().fg(MUTED)),
                    Span::styled(
                        if app.bridge_connected {
                            "已连接 Chrome Native Messaging"
                        } else {
                            "未连接 · 运行 `tx extension install` 安装插件"
                        },
                        Style::default().fg(if app.bridge_connected {
                            Color::Green
                        } else {
                            WARNING
                        }),
                    ),
                ]),
                Line::from(vec![
                    Span::styled(" 当前账号: ", Style::default().fg(MUTED)),
                    Span::raw(viewer_str),
                ]),
                Line::from(vec![
                    Span::styled(" 图形协议: ", Style::default().fg(MUTED)),
                    Span::styled(
                        PreviewRenderer::active_protocol_name(),
                        Style::default().fg(ACCENT),
                    ),
                ]),
                Line::from(vec![
                    Span::styled(" 图片缓存: ", Style::default().fg(MUTED)),
                    Span::raw(format!("本机已就绪 {} 张高清配图", app.media_paths.len())),
                ]),
                Line::from(vec![
                    Span::styled(" 配置文件: ", Style::default().fg(MUTED)),
                    Span::raw(cfg_path),
                ]),
                Line::from(vec![
                    Span::styled(" 扩展编号: ", Style::default().fg(MUTED)),
                    Span::raw(crate::bridge::EXTENSION_ID),
                ]),
            ];
            frame.render_widget(Paragraph::new(lines), inner);
        }
        Overlay::LocalSearch {
            input,
            editing,
            results,
            selected,
            scroll_top: _,
            request_id: _,
        } => {
            let rect = centered_rect(full, 86, 80);
            frame.render_widget(Clear, rect);
            let mode_hint = if *editing {
                "输入正则实时匹配 · Enter 选结果 · Esc 关闭"
            } else {
                "j/k 选择 · Enter 在右栏打开详情 · / 重新编辑"
            };
            let block = Block::new()
                .title(format!(" 本地缓存与永久书签搜索 · {mode_hint} "))
                .borders(Borders::ALL)
                .border_style(Style::default().fg(ACCENT));
            let inner = block.inner(rect);
            frame.render_widget(block, rect);
            if inner.height < 3 {
                return;
            }

            let query_str = format!(" / {}", input.value());
            frame.render_widget(
                Paragraph::new(query_str).style(Style::default().fg(Color::White)),
                Rect::new(inner.x, inner.y, inner.width, 1),
            );
            if *editing {
                let cx = inner
                    .x
                    .saturating_add(3 + u16::try_from(input.cursor_display_width()).unwrap_or(0))
                    .min(inner.x + inner.width.saturating_sub(1));
                frame.set_cursor_position((cx, inner.y));
            }

            frame.render_widget(
                Paragraph::new("─".repeat(usize::from(inner.width)))
                    .style(Style::default().fg(MUTED)),
                Rect::new(inner.x, inner.y + 1, inner.width, 1),
            );

            let list_area = Rect::new(inner.x, inner.y + 2, inner.width, inner.height - 2);
            if results.is_empty() {
                let msg = if input.is_empty() {
                    " 输入任意关键词或正则表达式，离线秒搜本地缓存推文与永久书签"
                } else {
                    " 本地缓存中未找到匹配推文 · 如需搜索全网请输入 :search 关键词"
                };
                frame.render_widget(
                    Paragraph::new(msg).style(Style::default().fg(MUTED)),
                    list_area,
                );
                return;
            }

            let max_rows = usize::from(list_area.height);
            let start = selected.saturating_sub(max_rows.saturating_sub(1));
            let mut items = Vec::new();
            for (idx, tw) in results.iter().enumerate().skip(start).take(max_rows) {
                let hi = idx == *selected;
                let bm = if tw.bookmarked { "★ " } else { "  " };
                let line_text = truncate_cells(
                    &format!(
                        "{bm}@{}  {}",
                        tw.author_handle,
                        sanitize_terminal_line(&tw.text)
                    ),
                    usize::from(list_area.width.saturating_sub(2)),
                );
                let style = if hi {
                    Style::default()
                        .fg(Color::Black)
                        .bg(ACCENT)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                };
                items.push(ListItem::new(Line::from(Span::styled(
                    format!(" {line_text}"),
                    style,
                ))));
            }
            frame.render_widget(List::new(items), list_area);
        }
        Overlay::ImagePreview {
            sources,
            index,
            title_prefix,
            staged_mode,
        } => {
            let sources = sources.clone();
            let idx = (*index).min(sources.len().saturating_sub(1));
            let prefix = title_prefix.clone();
            let is_staged = *staged_mode;
            frame.render_widget(Clear, full);
            let rows = Layout::vertical([Constraint::Min(2), Constraint::Length(1)]).split(full);
            let title = format!(" {prefix} · 图片 {}/{} ", idx + 1, sources.len());
            let block = Block::new()
                .title(title)
                .borders(Borders::ALL)
                .border_style(Style::default().fg(ACCENT));
            let inner = block.inner(rows[0]);
            frame.render_widget(block, rows[0]);

            if let Some(src) = sources.get(idx) {
                app.media_slots.push(MediaSlot {
                    source: src.clone(),
                    viewport: inner,
                    offset: 0,
                    size: Size::new(inner.width, inner.height),
                });
                if let MediaSource::Url(url) = src
                    && !app.media_paths.contains_key(url)
                {
                    frame.render_widget(
                        Paragraph::new("正在加载原图…").style(Style::default().fg(MUTED)),
                        inner,
                    );
                }
            }

            let footer_hint = if is_staged {
                " [ / ] 切换待发图片 · p/y 复制当前图 · d 移除当前图片 · O Finder 定位 · Esc 返回编辑框"
            } else {
                " [ / ] 切换多图 · p/y 复制当前高清图 · O Finder 定位原图 · Esc 关闭"
            };
            frame.render_widget(
                Paragraph::new(footer_hint).style(Style::default().fg(MUTED)),
                rows[1],
            );
        }
    }
}

fn centered_rect(area: Rect, percent_x: u16, percent_y: u16) -> Rect {
    let w = (area.width.saturating_mul(percent_x) / 100).clamp(28, area.width);
    let h = (area.height.saturating_mul(percent_y) / 100).clamp(8, area.height);
    let x = area.x + (area.width.saturating_sub(w)) / 2;
    let y = area.y + (area.height.saturating_sub(h)) / 2;
    Rect::new(x, y, w, h)
}

fn truncate_cells(text: &str, max_width: usize) -> String {
    if text.width() <= max_width {
        return text.to_owned();
    }
    if max_width <= 1 {
        return "…".to_owned();
    }
    let mut out = String::new();
    let mut used = 0_usize;
    for ch in text.chars() {
        let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + cw + 1 > max_width {
            out.push('…');
            break;
        }
        out.push(ch);
        used += cw;
    }
    out
}
