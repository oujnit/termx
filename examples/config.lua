-- TermX 声明式配置文件，保存为 config.lua 后可在程序内用 :reload 实时生效
return {
  ghost_text = "Enter 发送 · Ctrl-J 换行 · Esc 保存草稿返回",
  nerd_font = false,
  enter_sends = true,
  sidebar = { width = 26, time_color = "cyan", unread_color = "yellow" },
  messages = { spacing = 0, alternating = true, images = "inline" },
  feeds = {
    -- "@OpenAI",
    -- "rust ratatui",
  },
}
