//! Provider integrations. Each provider declares its capabilities so the
//! rest of the application never assumes the two behave identically.

pub mod claude_settings;
pub mod claude_statusline;
pub mod codex;
pub mod codex_monitor;
pub mod discovery;

use crate::model::{Capabilities, ProviderId, Support};

pub fn capabilities(p: ProviderId) -> Capabilities {
    match p {
        // Claude Code exposes subscription usage only as passive status line
        // input while a session is running; there is no documented on-demand
        // read. Pro/Max/Ultra only; each window may be independently absent.
        ProviderId::Claude => Capabilities {
            on_demand_usage: Support::Unsupported,
            passive_usage: Support::Supported,
            push_updates: Support::Unsupported,
            short_term_window: Support::Conditional,
            weekly_window: Support::Conditional,
            headless_tasks: Support::Supported,
            requires_active_session: true,
        },
        // Codex App Server supports an on-demand account read and push
        // notifications while connected. Window availability depends on plan
        // (e.g. Pro plans report no five-hour window).
        ProviderId::Codex => Capabilities {
            on_demand_usage: Support::Supported,
            passive_usage: Support::Unsupported,
            push_updates: Support::Supported,
            short_term_window: Support::Conditional,
            weekly_window: Support::Conditional,
            headless_tasks: Support::Supported,
            requires_active_session: false,
        },
    }
}

pub fn cli_name(p: ProviderId) -> &'static str {
    match p {
        ProviderId::Claude => "claude",
        ProviderId::Codex => "codex",
    }
}
