//! Public transport contracts for self-hostable Ubeeq integrations.
pub mod common;

// Batch 1: Fediverse, Messaging & Core Infra
pub mod cloudflare_r2;
pub mod cloudflare_registrar;
pub mod listmonk;
pub mod mastodon;
pub mod peertube;
pub mod pixelfed;
pub mod resend;
pub mod stripe;
pub mod telegram;
pub mod threads;

// Batch 2: Storefronts, Migration, Print-on-Demand & Bookings
pub mod buy_me_a_coffee;
pub mod cal_com;
pub mod etsy;
pub mod gumroad;
pub mod kofi;
pub mod lemon_squeezy;
pub mod printful;
pub mod printify;
pub mod shopify;
pub mod woocommerce;
