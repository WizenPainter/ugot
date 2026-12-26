//! Ugot with the real Ugot Server, which runs a made-up Bridge. Skipped unless both are built and `UGOT_SERVER` names their folder:
//! `cd server && cargo +1.100.1 build --examples --bins`, then `UGOT_SERVER=server/target/debug cargo test -p ugot-mail --test server`.

use futures_executor::block_on;
use std::{io::{BufRead, BufReader}, net::TcpListener, path::PathBuf, process::{Child, Command, Stdio}, sync::{Arc, Mutex}, time::{Duration, Instant}};
use ugot_core::{MemorySecrets, SecretStore, Store};
use ugot_mail::{server::{Do, Now, Step}, Config, Engine, Error};

struct Server { child: Child, web: u16, dir: PathBuf, log: Arc<Mutex<String>> }
impl Drop for Server { fn drop(&mut self) { let _ = self.child.kill(); let _ = self.child.wait(); let _ = std::fs::remove_dir_all(&self.dir); } }
fn free() -> u16 { TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port() }
impl Server {
    fn start(bin: &str) -> Self {
        let [web, imap, smtp, health] = [free(), free(), free(), free()];
        let dir = std::env::temp_dir().join(format!("ugot-own-server-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bin = PathBuf::from(bin).canonicalize().unwrap();
        let at = |p: u16| format!("127.0.0.1:{p}");
        // The page goes without encryption, which Ugot allows on this computer only. Mail has the server's own certificate.
        let mut child = Command::new(bin.join("ugot-server")).env_clear().env("PATH", std::env::var("PATH").unwrap()).env("UGOT_HOST", "localhost").env("UGOT_WEB_PLAIN", "1").env("UGOT_TEST_NO_KEYCHAIN", "1")
            .env("UGOT_SETUP_URL", format!("http://localhost:{web}")).env("UGOT_IMAP_PORT", imap.to_string()).env("UGOT_SMTP_PORT", smtp.to_string())
            .env("UGOT_LISTEN_WEB", at(web)).env("UGOT_LISTEN_IMAP", at(imap)).env("UGOT_LISTEN_SMTP", at(smtp)).env("UGOT_LISTEN_HEALTH", at(health))
            .env("UGOT_DATA", dir.join("data")).env("UGOT_KEYS", dir.join("keys")).env("UGOT_BRIDGE", bin.join("examples/fake_bridge")).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
        let log = Arc::new(Mutex::new(String::new()));
        let (out, l) = (BufReader::new(child.stdout.take().unwrap()), log.clone());
        std::thread::spawn(move || for line in out.lines().map_while(Result::ok) { *l.lock().unwrap() += &(line + "\n") });
        let s = Self { child, web, dir, log };
        s.said("is running");
        s
    }
    fn said(&self, what: &str) -> String {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            let l = self.log.lock().unwrap().clone();
            if l.contains(what) { return l }
            assert!(Instant::now() < end, "never said {what}: {l}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    fn link(&self) -> String { self.said("setup code:").split_whitespace().find(|w| w.contains("/#")).unwrap().into() }
}
struct Ugot { engine: Engine, store: Store, secrets: Arc<MemorySecrets> }
/// None of the usual ports: something real could be there on the computer that runs this.
fn ugot() -> Ugot { ugot_looking_at(vec![]) }
fn ugot_looking_at(pages: Vec<u16>) -> Ugot {
    let (store, secrets) = (Store::open_in_memory().unwrap(), Arc::new(MemorySecrets::default()));
    Ugot { engine: Engine::start(store.clone(), secrets.clone(), Config { pages, ..Config::default() }).unwrap(), store, secrets }
}

#[test]
fn from_the_link_to_the_mail_without_seeing_a_password() {
    let Ok(bin) = std::env::var("UGOT_SERVER") else { return eprintln!("skipped: UGOT_SERVER is not set") };
    let s = Server::start(&bin);
    let mac = ugot();
    let e = &mac.engine;

    let found = block_on(e.find_server(s.link())).unwrap();
    assert!(found.able && !found.owned && !found.known && found.code.is_some());
    assert!(matches!(block_on(e.join_server(&found, "aaaa-aaaa".into(), "Mac".into())), Err(Error::SignIn(_))));
    assert_eq!(block_on(e.join_server(&found, found.code.as_ref().unwrap().to_string(), "Mac".into())).unwrap(), (vec![], true));
    let at = found.at.clone();
    assert!(block_on(e.find_server(format!("localhost:{}", s.web))).unwrap().known, "from now on without a code");

    // The sign-in to Proton, all steps
    let go = |d: Do| -> Now { block_on(e.server_do(at.clone(), d)).unwrap() };
    let login = |user: &str, password: &str, human| go(Do::Login { user: user.into(), password: password.to_string().into(), human });
    assert_eq!(login("me@example.com", "wrong", false).trouble.as_deref(), Some("Proton did not accept this name and password."));
    assert!(matches!(login("human@example.com", "correct horse", false).step, Step::Human(u) if u.starts_with("https://verify.proton.me/")));
    assert_eq!(login("human@example.com", "correct horse", true).addresses[0], "human@example.com");
    assert!(!go(Do::SignOut).signed_in);
    assert_eq!(login("two@example.com", "correct horse", false).step, Step::Code);
    assert_eq!(go(Do::Code("123456".into())).step, Step::Mailbox);
    assert!(go(Do::Mailbox("mailbox".to_string().into())).signed_in && !go(Do::SignOut).signed_in);
    let now = login("me@example.com", "correct horse", false);
    assert_eq!((now.signed_in, now.addresses.contains(&"me@example.com".to_string()), now.devices.len()), (true, true, 1));

    // The account, once this computer's certificate is trusted
    let r = block_on(e.add_from_server(&found, "me@example.com".into(), "Me".into(), [None, None])).unwrap_err();
    let print = |e: Option<Error>| match e { Some(Error::Certificate(c)) => Some(c.sha256), other => panic!("{other:?}") };
    let trust = [print(r.incoming), print(r.outgoing)];
    let a = block_on(e.add_from_server(&found, "me@example.com".into(), "Me".into(), trust.clone())).unwrap();
    assert!(a.settings.bridge && e.manages(&a).as_deref() == Some(&at));
    let secret = |k: &str| mac.secrets.get(k).unwrap();
    let (password, key) = (secret(&a.secret_key()).unwrap(), secret(&format!("server:{at}")).unwrap());
    assert!(password != key && secret(&format!("server:{at}:mail")).is_none());

    // Another computer, first only for mail and then with a say
    let other = ugot();
    let i = block_on(e.invite_device(at.clone(), false)).unwrap();
    let to = block_on(other.engine.find_server(i.link.clone())).unwrap();
    assert!(to.owned);
    let (addresses, manages) = block_on(other.engine.join_server(&to, i.code, "Laptop".into())).unwrap();
    assert!(!manages && addresses.contains(&"me@example.com".to_string()));
    let b = block_on(other.engine.add_from_server(&to, "me@example.com".into(), "Me".into(), trust.clone())).unwrap();
    assert_eq!(other.engine.manages(&b), None);
    let before = other.secrets.get(&b.secret_key()).unwrap();
    let i = block_on(e.invite_device(at.clone(), true)).unwrap();
    block_on(other.engine.manage_server(&b, i.link, "Laptop".into())).unwrap();
    assert_eq!((other.engine.manages(&b).as_deref(), other.secrets.get(&b.secret_key()).unwrap()), (Some(&*at), before));
    let now = block_on(e.server_now(at.clone())).unwrap();
    assert_eq!((now.devices.len(), now.others), (2, true));

    // With the code alone, the mail server says where its page is, though something else answers where Ugot looks first.
    let nothing = TcpListener::bind("127.0.0.1:0").unwrap();
    let first = nothing.local_addr().unwrap().port();
    std::thread::spawn(move || for c in nothing.incoming().flatten() { use std::io::{Read, Write}; let mut c = c; let _ = c.read(&mut [0; 4096]); let _ = c.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n"); });
    let fourth = ugot_looking_at(vec![first]);
    let made = block_on(e.invite_device(at.clone(), false)).unwrap();
    let to = block_on(fourth.engine.find_server(made.link)).unwrap();
    block_on(fourth.engine.join_server(&to, made.code, "Desk".into())).unwrap();
    let d = block_on(fourth.engine.add_from_server(&to, "me@example.com".into(), "Me".into(), trust.clone())).unwrap();
    // As if the account had been added by hand.
    fourth.store.set_setting("own_servers", &()).unwrap();
    let i = block_on(e.invite_device(at.clone(), true)).unwrap();
    block_on(fourth.engine.manage_server(&d, i.code, "Desk".into())).unwrap();
    assert_eq!(fourth.engine.manages(&d).as_deref(), Some(&*at));
    assert_eq!(fourth.store.setting::<std::collections::BTreeMap<String, String>>("own_pages").unwrap().unwrap()["localhost"], at);
    // A bare name finds it by what is remembered.
    assert!(block_on(fourth.engine.find_server("localhost".into())).unwrap().known);
    let id = block_on(fourth.engine.server_now(at.clone())).unwrap().devices.into_iter().find(|d| d.you).unwrap().id;
    block_on(e.remove_device(at.clone(), id)).unwrap();

    // One leaves by itself, and one is thrown out
    assert_eq!(block_on(other.engine.remove_account(b.id)).unwrap(), None);
    assert!(other.secrets.get(&format!("server:{at}")).unwrap().is_none() && other.store.accounts().unwrap().is_empty());
    let now = block_on(e.server_now(at.clone())).unwrap();
    assert_eq!((now.devices.len(), now.others), (1, false));
    // One that only gets mail cannot take itself off the list, and Ugot hears that.
    let third = ugot();
    let i = block_on(e.invite_device(at.clone(), false)).unwrap();
    let to = block_on(third.engine.find_server(i.link)).unwrap();
    block_on(third.engine.join_server(&to, i.code, "Tablet".into())).unwrap();
    let c = block_on(third.engine.add_from_server(&to, "me@example.com".into(), "Me".into(), trust)).unwrap();
    assert_eq!(block_on(third.engine.remove_account(c.id)).unwrap().as_deref(), Some(ugot_mail::server::place(&at)));
    let left = block_on(e.server_now(at.clone())).unwrap().devices;
    let tablet = left.iter().find(|d| !d.you).unwrap();
    assert!(left.len() == 2 && tablet.name == "Tablet" && !tablet.removing);
    block_on(e.remove_device(at.clone(), tablet.id.clone())).unwrap();
    block_on(e.remove_device(at.clone(), now.devices[0].id.clone())).unwrap();
    assert!(matches!(block_on(e.server_now(at.clone())), Err(Error::SignIn(_))));
    assert!(s.link().contains("/#"));
    let log = s.log.lock().unwrap().clone();
    for x in [&password, &key, "correct horse", "me@example.com"] { assert!(!log.contains(x), "{x}") }
    assert_eq!(mac.store.accounts().unwrap().len(), 1, "its mail stays here");
}
