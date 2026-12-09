//! Bounded Lua 5.5 declarative configuration (`config.lua`) and keybinding metadata.

use std::path::Path;

use anyhow::{Context as _, Result};
use mlua::{Lua, LuaSerdeExt, StdLib};
use serde::Deserialize;

use crate::{sidebar, transcript};

const MAX_LUA_BYTES: usize = 64 * 1024;
const MAX_LUA_MEMORY: usize = 8 * 1024 * 1024;

pub const DEFAULT_CONFIG_LUA: &str = r#"-- TermX declarative configuration. Reload live in the app with `:reload`.
return {
  ghost_text = "Enter 唤起官方发帖框 · Ctrl-J 换行 · Esc 保存草稿返回",
  nerd_font = false,
  auto_translate = true,
  sidebar = { width = 24, time_color = "cyan", unread_color = "yellow" },
  messages = { spacing = 0, alternating = true, images = "inline" },
  -- Pin extra feeds in the left sidebar ("@handle" for users, or any search query):
  feeds = {
    -- "@OpenAI",
    -- "rust ratatui",
  },
}
"#;

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UserConfig {
    pub ghost_text: String,
    pub nerd_font: bool,
    pub sidebar: sidebar::Configuration,
    pub messages: transcript::Configuration,
    pub statusline: crate::statusline::Configuration,
    pub feeds: Vec<String>,
    pub enter_sends: bool,
    pub auto_translate: bool,
}

impl Default for UserConfig {
    fn default() -> Self {
        Self {
            ghost_text: "Enter 唤起官方发帖框 · Ctrl-J 换行 · Esc 保存草稿返回".to_owned(),
            nerd_font: false,
            sidebar: sidebar::Configuration {
                width: 24,
                ..sidebar::Configuration::default()
            },
            messages: transcript::Configuration::default(),
            statusline: crate::statusline::Configuration::default(),
            feeds: Vec::new(),
            enter_sends: true,
            auto_translate: true,
        }
    }
}

impl UserConfig {
    pub fn seed(path: &Path) -> Result<()> {
        if path.exists() {
            return Ok(());
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, DEFAULT_CONFIG_LUA)?;
        Ok(())
    }

    pub fn load(path: &Path) -> Result<Self> {
        if !path.is_file() {
            return Ok(Self::default());
        }
        let source = std::fs::read_to_string(path)
            .with_context(|| format!("Could not read {}", path.display()))?;
        anyhow::ensure!(
            source.len() <= MAX_LUA_BYTES,
            "config.lua exceeds the 64 KiB limit"
        );
        let lua = Lua::new_with(
            StdLib::TABLE | StdLib::STRING | StdLib::UTF8 | StdLib::MATH,
            mlua::LuaOptions::default(),
        )?;
        lua.set_memory_limit(MAX_LUA_MEMORY)?;
        lua.set_hook(
            mlua::HookTriggers::new().every_nth_instruction(100_000),
            |_lua, _debug| {
                Err(mlua::Error::RuntimeError(
                    "config.lua exceeded instruction budget".to_owned(),
                ))
            },
        )?;
        let value: mlua::Value = lua.load(&source).set_name("config.lua").eval()?;
        let cfg: Self = if matches!(value, mlua::Value::Nil) {
            Self::default()
        } else {
            lua.from_value(value)?
        };
        cfg.sidebar.validate()?;
        cfg.messages.validate()?;
        cfg.statusline.validate()?;
        Ok(cfg)
    }
}

pub struct BindingHelp {
    pub context: &'static str,
    pub keys: &'static str,
    pub description: &'static str,
}

pub const HELP_ENTRIES: &[BindingHelp] = &[
    BindingHelp { context: "全局", keys: "Tab / F4", description: "在侧栏、时间线、右侧评论栏间切换焦点 / 展开或收起侧栏" },
    BindingHelp { context: "全局", keys: ": / ? / q", description: "打开冒号命令栏 / 查看快捷键帮助 / 退出" },
    BindingHelp { context: "信息流栏", keys: "j / k 或 Up / Down", description: "上下选择信息流分组" },
    BindingHelp { context: "信息流栏", keys: "Enter 或 点击当前流", description: "切换到选中的信息流；若已在当前流则立即回到顶部并重新刷新最新帖子" },
    BindingHelp { context: "信息流栏", keys: "[ / ]", description: "快捷切换上一个 / 下一个信息流" },
    BindingHelp { context: "信息流栏", keys: "x", description: "关闭动态打开的搜索流或用户主页流" },
    BindingHelp { context: "推文与评论", keys: "j / k", description: "上下选择推文或评论，支持 10j 数字前缀，滑到底部自动加载更多" },
    BindingHelp { context: "推文与评论", keys: "G / g g", description: "跳到已加载底部 / 回到顶部第一条" },
    BindingHelp { context: "推文与评论", keys: "R / F5 / Ctrl-R", description: "像网页端一样立即回到顶部并重新刷新加载最新一批主页推文或最新评论" },
    BindingHelp { context: "推文与评论", keys: "Enter 或 Right", description: "在右侧分栏展开完整原帖、完整引用与评论；在主推上再按回车可下钻引用原帖" },
    BindingHelp { context: "推文与评论", keys: "z 或 点击显示更多", description: "在当前位置原位展开或收起长推文、X 专栏长文章与引用框全文" },
    BindingHelp { context: "推文与评论", keys: "e 或 点击引用框", description: "直接在右侧分栏展开内部被引用推文的完整原帖与上下文" },
    BindingHelp { context: "推文与评论", keys: "v", description: "调用本机 IINA 硬件解码直接秒播推文或引用推文中的高清视频与动图" },
    BindingHelp { context: "评论分栏", keys: "Left 或 h", description: "返回上一层子评论，或将焦点切回中间时间线继续对照浏览" },
    BindingHelp { context: "评论分栏", keys: "Esc", description: "返回上一层子评论，顶层按 Esc 收起关闭右侧评论分栏" },
    BindingHelp { context: "推文与评论", keys: "l 或 L 或 Space", description: "点赞 / 取消点赞当前选中推文或评论" },
    BindingHelp { context: "推文与评论", keys: "x / X", description: "在译文与原文之间切换 / 全局开关外语自动翻译" },
    BindingHelp { context: "推文与评论", keys: "b", description: "加入书签 / 移除书签，同步保存至本地永久 SQLite 库" },
    BindingHelp { context: "推文与评论", keys: "t", description: "转推 / 取消转推当前选中推文" },
    BindingHelp { context: "推文与评论", keys: "c", description: "进入底部输入框撰写新推文" },
    BindingHelp { context: "推文与评论", keys: "r 或 i", description: "直接评论回复当前选中的推文或评论" },
    BindingHelp { context: "推文与评论", keys: "Q", description: "引用转发当前选中的推文并配文" },
    BindingHelp { context: "推文与评论", keys: "u", description: "打开当前推文作者的个人主页与历史推文" },
    BindingHelp { context: "推文与评论", keys: "m 或 点击警告框", description: "显示或重新折叠隐藏含有敏感内容警告的配图与视频封面" },
    BindingHelp { context: "推文与评论", keys: "o / p / O", description: "全屏放大预览高清配图 / 复制高清配图到剪贴板 / 在 Finder 中定位原图" },
    BindingHelp { context: "推文与评论", keys: "s 或 :shot", description: "生成 2x Retina 高清推文段落卡片截图并直接复制到系统剪贴板" },
    BindingHelp { context: "推文与评论", keys: "y / Y / w", description: "复制推文正文 / 复制推文链接 / 用系统浏览器打开原帖或视频" },
    BindingHelp { context: "推文与评论", keys: "/ 或 Ctrl-F", description: "打开本地缓存与永久书签的极速正则搜索" },
    BindingHelp { context: "大图预览", keys: "[ / ] 或 Left / Right", description: "在同一条推文的多张高清配图之间翻页" },
    BindingHelp { context: "大图预览", keys: "p / y / O / Esc", description: "复制当前查看的高清图片 / 在 Finder 中定位原图 / 关闭大图预览" },
    BindingHelp { context: "编辑发布", keys: "Enter / Ctrl-J", description: "唤起 X 官方预填发帖或回复框，待发图片自动写入剪贴板 / 换行" },
    BindingHelp { context: "编辑发布", keys: "Ctrl-V 或 Cmd-V 或 :paste", description: "从系统剪贴板粘贴截图或图片文件，也可直接拖入图片" },
    BindingHelp { context: "编辑发布", keys: "Ctrl-O / Ctrl-D", description: "全屏高清预览待发图片 / 移除最后一张待发图片" },
    BindingHelp { context: "编辑发布", keys: "Esc", description: "退出编辑并自动保存本地草稿" },
    BindingHelp { context: "命令栏", keys: ":search <关键词>", description: "实时调用 X 搜索全网最新推文并新建搜索流" },
    BindingHelp { context: "命令栏", keys: ":user <@用户名>", description: "查找并打开任意 X 用户主页流" },
    BindingHelp { context: "命令栏", keys: ":likes / :liked / :home", description: "查看我点赞过的帖子 / 查看别人赞我的通知流 / 回顶刷新推荐主页" },
    BindingHelp { context: "命令栏", keys: ":status / :reload", description: "查看桥接连接与图形协议状态 / 热重载 config.lua" },
];
