//! Byte-font metrics and vector outlining. Hosts supply fonts, feature policy,
//! input/output budgets and permission to use the resulting presentation data.
pub use ttf_parser;
pub mod bounds;
pub mod decimal;
pub mod font;
mod glyph;
#[cfg(test)]
mod tests;
pub mod text;
