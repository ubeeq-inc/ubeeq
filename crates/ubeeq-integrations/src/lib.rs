//! Product-neutral, self-hostable external integration connectors for Ubeeq.

// Batch 1 — Fediverse, Messaging & Core Infra
pub mod cloudflare_r2;
pub mod cloudflare_registrar;
pub mod common;
pub mod listmonk;
pub mod mastodon;
pub mod peertube;
pub mod pixelfed;
pub mod resend;
pub mod stripe;
pub mod telegram;
pub mod threads;

// Batch 2 — Storefronts, Migration, Print-on-Demand & Bookings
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

// Batch 3 — Writing, Blogging & Newsletters
pub mod beehiiv;
pub mod buttondown;
pub mod dev_community;
pub mod hashnode;
pub mod kit;
pub mod mailchimp;
pub mod mailerlite;
pub mod micro_blog;
pub mod notion;
pub mod writefreely;

// Batch 4 — Visual Art, Photography, Design & 3D
pub mod arena;
pub mod dribbble;
pub mod figma_community;
pub mod inkbunny;
pub mod picarto;
pub mod pinterest;
pub mod shootproof;
pub mod sketchfab;
pub mod thingiverse;
pub mod unsplash;

// Batch 5 — Video, Live Streaming & Media Infra
pub mod backblaze_b2;
pub mod cloudflare_stream;
pub mod dailymotion;
pub mod kick;
pub mod mux;
pub mod owncast;
pub mod prodigi;
pub mod tiktok;
pub mod twitch;
pub mod wistia;

// Batch 6 — Audio, Music & Podcasts
pub mod audius;
pub mod buzzsprout;
pub mod castopod;
pub mod freesound;
pub mod funkwhale;
pub mod mirlo;
pub mod mixcloud;
pub mod podbean;
pub mod spotify_creators;
pub mod transistor;

// Batch 7 — Commerce Expansion, Courses & Events
pub mod big_cartel;
pub mod circle;
pub mod eventbrite;
pub mod fourthwall;
pub mod github_sponsors;
pub mod lulu;
pub mod open_collective;
pub mod pretix;
pub mod teachable;
pub mod whop;

// Batch 8 — Games, Decentralized Social, Communities & Websites
pub mod discourse;
pub mod farcaster;
pub mod foundry_vtt;
pub mod itch_io;
pub mod lemmy;
pub mod misskey;
pub mod modrinth;
pub mod nostr;
pub mod steam;
pub mod webflow;

// Batch 9 — Payments, MoR, Payouts, Domains & Email
pub mod amazon_ses;
pub mod btcpay;
pub mod paddle;
pub mod polar;
pub mod porkbun;
pub mod postal;
pub mod postmark;
pub mod square;
pub mod squarespace;
pub mod wise;

// Batch 10 — Age Verification, Civitai & Commercial-Only Neutral Ports (CCBill, Segpay, Paxum, Thorn, PhotoDNA, StopNCII)
pub mod civitai;
pub mod commercial_ports;
pub mod persona;
pub mod veriff;
pub mod yoti;

pub use common::{
    ConnectionModel, CredentialCustody, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
    IntegrationCapability, IntegrationDefinition, IntegrationError, IntegrationErrorKind,
    MockTransport, OwnerModel, ReqwestTransport,
};
