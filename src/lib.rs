pub mod app;
pub mod appearance;
pub mod bridge;
pub mod input;
pub mod keymap;
pub mod media;
pub mod media_cache;
pub mod model;
pub mod share_card;
pub mod sidebar;
pub mod statusline;
pub mod store;
pub mod terminal;
pub mod transcript;
pub mod ui;
pub mod wrapping;

pub const VERSION: &str = match option_env!("TERMX_BUILD_VERSION") {
    Some(version) => version,
    None => env!("TERMX_SOURCE_VERSION"),
};

#[must_use]
pub fn version_description(styled: bool) -> String {
    let metadata = |value| match value {
        "VERGEN_IDEMPOTENT_OUTPUT" => "unknown",
        value => value,
    };
    let sha = metadata(env!("VERGEN_GIT_SHA"));
    let branch = metadata(env!("VERGEN_GIT_BRANCH"));
    let dirty = if env!("VERGEN_GIT_DIRTY") == "true" {
        "*"
    } else {
        ""
    };
    let commit = format!("{sha}{dirty}");
    let os = match std::env::consts::OS {
        "macos" => "macOS",
        "linux" => "Linux",
        "windows" => "Windows",
        os => os,
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        arch => arch,
    };
    let label_style = if styled {
        anstyle::AnsiColor::Cyan.on_default().bold()
    } else {
        anstyle::Style::new()
    };
    [
        ("version", VERSION),
        ("commit", commit.as_str()),
        ("branch", branch),
        ("os", os),
        ("arch", arch),
        ("build", env!("TERMX_BUILD_NUMBER")),
    ]
    .into_iter()
    .map(|(label, value)| format!("{label_style}{label:<7}{label_style:#}  {value}"))
    .collect::<Vec<_>>()
    .join("\n")
}
