use serde::{Deserialize, Serialize};

/// Text enums stored in SQLite and in JSON under the same lowercase name.
macro_rules! text_enum {
    ($(#[$m:meta])* $name:ident { $($v:ident = $s:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(rename_all = "lowercase")]
        pub enum $name { $($v),+ }
        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$v),+];
            pub fn as_str(self) -> &'static str { match self { $($name::$v => $s),+ } }
        }
        impl std::str::FromStr for $name {
            type Err = crate::Error;
            fn from_str(s: &str) -> crate::Result<Self> {
                match s { $($s => Ok($name::$v),)+ _ => Err(crate::Error::Invalid(format!("unknown {}: {s}", stringify!($name)))) }
            }
        }
        impl rusqlite::ToSql for $name {
            fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> { Ok(self.as_str().into()) }
        }
        impl rusqlite::types::FromSql for $name {
            fn column_result(v: rusqlite::types::ValueRef<'_>) -> rusqlite::types::FromSqlResult<Self> {
                v.as_str()?.parse().map_err(|_| rusqlite::types::FromSqlError::InvalidType)
            }
        }
    };
}

text_enum!(
    /// The four folders Ugot needs, the server's junk folder if it has one, then any [`crate::UserFolder`].
    /// `Gone` is no folder: deleted for good here, until the server has done so too.
    Role { Inbox = "inbox", Archive = "archive", Sent = "sent", Trash = "trash", Spam = "spam", Folder = "folder", Gone = "gone" }
);
impl Role {
    /// What the person calls it. A folder of theirs has its own name.
    pub fn name(self) -> Option<&'static str> { Some(match self { Role::Inbox => t!("Inbox"), Role::Sent => t!("Sent"), Role::Archive => t!("Archive||the folder"), Role::Trash => t!("Trash"), Role::Spam => t!("Spam"), Role::Folder | Role::Gone => return None }) }
    pub const NEEDED: [Role; 4] = [Role::Inbox, Role::Archive, Role::Sent, Role::Trash];
}
text_enum!(
    /// Inbox tabs. Gmail supplies the first five. Outlook's own Focused and
    /// Other are not visible over IMAP, so its mail is sorted by `classify`, like that of all other accounts.
    Category { Primary = "primary", Social = "social", Promotions = "promotions", Updates = "updates", Forums = "forums", Other = "other" }
);
text_enum!(Provider { Google = "google", Microsoft = "microsoft", Imap = "imap" });
text_enum!(AccountStatus { Connecting = "connecting", Syncing = "syncing", Ok = "ok", SignIn = "signin", Error = "error" });
text_enum!(SendStatus { Queued = "queued", Sending = "sending", Failed = "failed" });
text_enum!(
    /// Who wrote a draft. Drafts by a model are labelled and never sent without the user.
    Author { You = "you", Ai = "ai", Mcp = "mcp" }
);
text_enum!(ReplyMode { New = "new", Reply = "reply", Forward = "forward" });

impl Provider {
    /// The tabs people know from the provider's own app.
    pub fn tabs(self) -> &'static [Category] {
        match self {
            Provider::Microsoft => &[Category::Primary, Category::Other],
            _ => &[Category::Primary, Category::Social, Category::Promotions, Category::Updates],
        }
    }
}

impl Category {
    /// Where mail of this category is shown: in its own tab, else in Other, else in Primary.
    pub fn shown_in(self, tabs: &[Category]) -> Category {
        if self == Category::Primary || tabs.contains(&self) { self } else if tabs.contains(&Category::Other) { Category::Other } else { Category::Primary }
    }
    pub fn title(self) -> &'static str {
        match self {
            Category::Primary => t!("Primary"),
            Category::Social => t!("Social"),
            Category::Promotions => t!("Promotions"),
            Category::Updates => t!("Updates"),
            Category::Forums => t!("Forums"),
            Category::Other => t!("Other||mail of no other kind"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct Address {
    pub name: String,
    pub email: String,
}
impl Address {
    pub fn new(name: impl Into<String>, email: impl Into<String>) -> Self {
        Self { name: name.into(), email: email.into() }
    }
    pub fn display(&self) -> &str {
        if self.name.is_empty() { &self.email } else { &self.name }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Security { Tls, StartTls,
    /// Accepted only for loopback addresses (tests, Proton Bridge without TLS).
    None }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Endpoint {
    pub host: String,
    pub port: u16,
    pub security: Security,
    /// SHA-256 (hex) of the one certificate the user chose to trust here, for servers no authority vouches for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trusted: Option<String>,
}
impl Endpoint {
    pub fn new(host: impl Into<String>, port: u16, security: Security) -> Self { Self { host: host.into(), port, security, trusted: None } }
}

/// How mail comes in. JMAP also sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol { #[default] Imap, Pop, Jmap }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerSettings {
    #[serde(default)]
    pub protocol: Protocol,
    /// IMAP or POP server. For JMAP the host of [`Self::jmap_url`].
    #[serde(alias = "imap")]
    pub incoming: Endpoint,
    /// SMTP server. Unused with JMAP.
    #[serde(alias = "smtp")]
    pub outgoing: Endpoint,
    pub username: String,
    /// When the outgoing server has a login of its own; its password is then under [`Account::outgoing_secret_key`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outgoing_username: Option<String>,
    /// Where a JMAP session starts: an https URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jmap_url: Option<String>,
    /// These servers are Proton Mail Bridge, here or on a server, whose names do not tell.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bridge: bool,
    /// The registration this account signed in with. Its sign-in is only renewed under the same one, whatever Ugot comes with later.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<OAuthClient>,
}

/// An app registration. Google's desktop clients come with a secret that is not confidential.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OAuthClient { pub id: String, #[serde(default, skip_serializing_if = "Option::is_none")] pub secret: Option<String> }
impl std::fmt::Debug for OAuthClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.debug_struct("OAuthClient").field("id", &self.id).finish_non_exhaustive() }
}
impl ServerSettings {
    pub fn imap(incoming: Endpoint, outgoing: Endpoint, username: impl Into<String>) -> Self {
        Self { protocol: Protocol::Imap, incoming, outgoing, username: username.into(), outgoing_username: None, jmap_url: None, bridge: false, client: None }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AuthKind { Password, OAuth }

/// Credentials are not here: they live in a [`crate::SecretStore`] under [`Account::secret_key`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub id: i64,
    pub email: String,
    pub name: String,
    pub signature: String,
    pub provider: Provider,
    pub auth: AuthKind,
    pub settings: ServerSettings,
    pub status: AccountStatus,
    pub error: Option<String>,
    pub synced_at: Option<i64>,
    /// What the user calls it: "Studio". May be empty.
    pub label: String,
    /// The path of its group, such as `Work/Clients`. May be empty.
    pub group: String,
    pub group_id: Option<i64>,
    /// Its place among everything in the same group.
    pub(crate) position: i64,
    /// The inbox tabs it shows. Mail that belongs in none of them is in Other, or in Primary without an Other.
    pub tabs: Vec<Category>,
    /// Its folders are labels, as in Gmail: a message can have several.
    pub labels: bool,
}
impl Account {
    /// How the user knows it.
    pub fn title(&self) -> &str { if self.label.is_empty() { &self.email } else { &self.label } }
    pub fn secret_key(&self) -> String { format!("account:{}", self.email) }
    pub fn outgoing_secret_key(&self) -> String { format!("account:{}:outgoing", self.email) }
}

#[derive(Debug, Clone)]
pub struct NewAccount { pub email: String, pub name: String, pub provider: Provider, pub auth: AuthKind, pub settings: ServerSettings }

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    pub id: i64,
    pub account_id: i64,
    pub path: String,
    pub role: Role,
    pub uid_validity: Option<u32>,
    /// Highest UID fully read; `None` until the first sync of the folder finished.
    pub last_uid: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    /// IMAP body section, such as "2" or "1.3".
    pub part: String,
    pub filename: String,
    pub mime: String,
    pub size: u64,
}

/// A message as parsed from the server, ready for [`crate::Store::ingest`].
#[derive(Debug, Clone)]
pub struct IncomingMessage {
    pub account_id: i64,
    pub folder_id: i64,
    pub uid: u32,
    pub role: Role,
    pub seen: bool,
    pub flagged: bool,
    /// With angle brackets. Make a stable one up when the message has none.
    pub message_id: String,
    /// References, then In-Reply-To; oldest first, with angle brackets.
    pub references: Vec<String>,
    pub subject: String,
    pub from: Address,
    pub reply_to: Vec<Address>,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    pub bcc: Vec<Address>,
    pub date: i64,
    pub text: String,
    /// As sent. It is hostile: only ever show it with scripts and network off.
    pub html: String,
    pub attachments: Vec<Attachment>,
    /// The provider's own verdict; `None` lets [`crate::classify`] decide.
    pub category: Option<Category>,
    pub unsubscribe: Option<String>,
    /// Bulk markers for `classify`: List-Id, Precedence, List-Unsubscribe.
    pub list_id: bool,
    pub bulk: bool,
    pub extra: Extra,
}
/// What else the headers tell.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Extra { pub automatic: Automatic, /// Minutes east of UTC, as in the Date header.
    pub utc_offset: Option<i32>, /// Its calendar part, if it invites somebody or answers that.
    pub invitation: Option<String> }
/// Whether a person wrote it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Automatic { #[default] No = 0, /// Out of office, a receipt and the like.
    Reply = 1, /// A server says that a message will not arrive.
    Bounce = 2 }

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Message {
    pub id: i64,
    pub thread_id: i64,
    pub account_id: i64,
    pub role: Role,
    pub seen: bool,
    pub starred: bool,
    pub message_id: String,
    pub references: Vec<String>,
    pub subject: String,
    pub from: Address,
    pub reply_to: Vec<Address>,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    /// `None` when nobody knows, see [`Store::set_bcc`](crate::Store::set_bcc).
    pub bcc: Option<Vec<Address>>,
    pub date: i64,
    pub snippet: String,
    pub text: String,
    pub html: String,
    pub attachments: Vec<Attachment>,
    pub unsubscribe: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ThreadSummary {
    pub id: i64,
    pub account_id: i64,
    pub subject: String,
    pub snippet: String,
    /// Distinct senders, oldest first; your own messages appear as "Me".
    pub senders: Vec<String>,
    pub from_email: String,
    pub date: i64,
    pub count: usize,
    pub unread: bool,
    pub starred: bool,
    pub has_attachments: bool,
    pub snoozed_until: Option<i64>,
    /// New replies skip the inbox.
    pub muted: bool,
    pub category: Category,
    /// The [`crate::UserFolder`]s it is in.
    pub folders: Vec<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Thread { pub summary: ThreadSummary, pub messages: Vec<Message> }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum View { Inbox, Starred, Snoozed, Sent, Archive, Trash, Spam }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cursor { pub date: i64, pub id: i64 }

#[derive(Debug, Clone, PartialEq)]
pub struct ThreadQuery { pub view: View, pub category: Option<Category>, /// Only these accounts; `None` means all.
    pub accounts: Option<Vec<i64>>,
    /// Only unread ones, and these, which the user has read since they asked.
    pub unread: Option<Vec<i64>>, /// One of the user's folders, instead of `view`.
    pub folder: Option<i64>, /// Nothing but these conversations, as far as they belong here.
    pub among: Option<Vec<i64>>, pub after: Option<Cursor>, pub limit: usize }
impl ThreadQuery {
    pub fn new(view: View) -> Self { Self { view, category: None, accounts: None, unread: None, folder: None, among: None, after: None, limit: 100 } }
}

#[derive(Debug, Clone, Default)]
pub struct Page { pub threads: Vec<ThreadSummary>, pub next: Option<Cursor> }

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnreadCount { pub account_id: i64, pub category: Category, pub count: usize }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Draft {
    /// 0 for a draft not saved yet.
    pub id: i64,
    pub account_id: i64,
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub subject: String,
    /// Light marks such as `**bold**` become formatting when it is sent.
    pub body: String,
    /// The original below a reply or forward as the user changed it; empty when taken out, `None` for all of it as it came.
    #[serde(default)]
    pub quote: Option<String>,
    pub mode: ReplyMode,
    /// Local id of the message answered or forwarded.
    pub source_id: Option<i64>,
    pub attachments: Vec<OutgoingFile>,
    pub author: Author,
    pub updated_at: i64,
    /// Once it is sent: bring it back then if nobody has answered. Set by the user only, never by a model.
    #[serde(default)]
    pub remind_at: Option<i64>,
}
impl Default for Draft {
    fn default() -> Self {
        Self { id: 0, account_id: 0, to: vec![], cc: vec![], bcc: vec![], subject: String::new(), body: String::new(), quote: None, mode: ReplyMode::New, source_id: None, attachments: vec![], author: Author::You, updated_at: 0, remind_at: None }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutgoingFile { pub filename: String, pub mime: String, pub data: Vec<u8> }

/// The whole message, sent already, that waits to be put in Sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unfiled { pub account_id: i64, pub message_id: String, pub subject: String, pub raw: Vec<u8> }

#[derive(Debug, Clone)]
pub struct OutboxItem {
    pub id: i64,
    pub draft: Draft,
    /// Fixed when queued, so a retry is recognisably the same message.
    pub message_id: String,
    pub send_at: i64,
    /// The time the user chose, if they did.
    pub planned: Option<i64>,
    pub status: SendStatus,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Something on screen may differ; re-run the current query.
    Changed,
    /// The user changed mail of this account: sync should push it out now.
    LocalChange { account_id: i64 },
    /// The server refused something the user did, and it was taken back here.
    Refused { account_id: i64, text: String },
    /// Something was queued or taken back in the outbox.
    Outbox,
    /// Mail does not come in or go out, or does so again. Worth a notification; `tag` names what it is about.
    Alert { tag: String, title: String, text: String },
    /// New mail worth a notification.
    NewMail { account_id: i64, thread_id: i64, from: String, subject: String, snippet: String },
}
