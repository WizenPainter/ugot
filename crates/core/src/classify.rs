//! Sorting for mail whose provider does not sort it. Plain rules on headers and
//! sender, so the result is predictable, instant and private.

use crate::{Category, IncomingMessage};

const SOCIAL: &[&str] = &[
    "facebookmail.com", "facebook.com", "instagram.com", "linkedin.com", "twitter.com", "x.com", "tiktok.com", "pinterest.com", "reddit.com",
    "redditmail.com", "youtube.com", "discord.com", "snapchat.com", "threads.net", "bsky.app", "mastodon.social", "meetup.com", "strava.com", "quora.com", "nextdoor.com",
];
const ROBOTS: &[&str] = &["noreply", "no-reply", "no_reply", "donotreply", "do-not-reply", "notification", "alert", "mailer", "billing", "invoice", "receipt", "order", "shipping", "security", "account", "support", "service", "update"];
const MARKETING: &[&str] = &["newsletter", "news", "marketing", "promo", "offers", "deals", "campaign", "sales"];
/// Transactional words, English and Spanish.
const TRANSACTIONAL: &[&str] = &[
    "receipt", "invoice", "order", "shipped", "delivery", "delivered", "payment", "statement", "verification", "verify", "password", "security alert", "confirm", "booking", "reservation",
    "recibo", "factura", "pedido", "enviado", "entrega", "pago", "estado de cuenta", "verificación", "contraseña", "confirma", "reserva", "cfdi",
];

pub fn classify(m: &IncomingMessage) -> Category {
    let email = m.from.email.to_lowercase();
    let (local, domain) = email.split_once('@').unwrap_or((&email, ""));
    if SOCIAL.iter().any(|d| domain == *d || domain.strip_suffix(d).is_some_and(|p| p.ends_with('.'))) {
        return Category::Social;
    }
    let robot = ROBOTS.iter().any(|w| local.contains(w));
    let marketing = MARKETING.iter().any(|w| local.contains(w));
    let list = m.bulk || m.unsubscribe.is_some();
    if !list && !m.list_id && !robot && !marketing {
        return Category::Primary;
    }
    let subject = m.subject.to_lowercase();
    if TRANSACTIONAL.iter().any(|w| subject.contains(w)) {
        return Category::Updates;
    }
    // A discussion list: many people write through it, and it can be posted to.
    if m.list_id && !marketing && !robot && (subject.contains('[') || !m.references.is_empty()) {
        return Category::Forums;
    }
    if marketing || m.unsubscribe.is_some() && !robot { Category::Promotions } else { Category::Updates }
}
