//! Core library for usage-maxxer: provider integrations, persistence,
//! scheduling, forecasting and optimization. Independent of Tauri and the UI
//! so it can be tested deterministically with an injected clock.

pub mod analytics;
pub mod brand;
pub mod clock;
pub mod db;
pub mod engine;
pub mod forecast;
pub mod history_import;
pub mod model;
pub mod notify_rules;
pub mod optimizer;
pub mod paths;
pub mod primer;
pub mod process;
pub mod providers;
pub mod runner;
pub mod schedule;
pub mod schedule_learn;
pub mod sim;
pub mod tasks;
