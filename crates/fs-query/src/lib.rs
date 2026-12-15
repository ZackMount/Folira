#![forbid(unsafe_code)]
pub mod complete;
pub mod executor;
mod fuzzy;
mod glob;
pub mod lint;
pub mod parser;
mod path_filter;
mod pinyin;
mod relevance;
pub mod text_match;
pub mod time;
mod typo;
mod unicode;
pub mod volumes;

pub use executor::SearchSort;
pub use relevance::rank_text;
