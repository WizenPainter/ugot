use std::{fs, path::Path, sync::Arc};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    signal::unix::{signal, SignalKind},
    sync::watch,
};
use ugot_server::{
    bridge::{private_dir, Bridge, Port},
    config::Config,
    gate::Gate,
    invite, qr, say,
    state::{alone, write_private, State},
    tls::Tls,
    web::{self, Web, RESET},
    Result,
};

fn main() {
    let threads = std::thread::available_parallelism().map_or(1, usize::from).min(4);
    let done = tokio::runtime::Builder::new_multi_thread().worker_threads(threads).enable_all().build().map_err(Into::into).and_then(|r| r.block_on(run()));
    if let Err(e) = done {
        eprintln!("ugot-server: {e}");
        std::process::exit(1);
    }
}

/// Deletes what is in a folder but not the folder, which is a volume.
fn empty(dir: &Path) -> std::io::Result<()> {
    for e in fs::read_dir(dir)? {
        let e = e?;
        if e.file_type()?.is_dir() { fs::remove_dir_all(e.path())? } else { fs::remove_file(e.path())? }
    }
    Ok(())
}

async fn health(at: std::net::SocketAddr) -> Result<()> {
    let mut answer = String::new();
    let ask = async {
        let mut s = TcpStream::connect(at).await?;
        s.write_all(b"GET /healthz HTTP/1.0\r\n\r\n").await?;
        s.read_to_string(&mut answer).await
    };
    tokio::time::timeout(std::time::Duration::from_secs(5), ask).await??;
    if answer.split(' ').nth(1) == Some("200") { Ok(()) } else { Err("not healthy".into()) }
}

async fn run() -> Result<()> {
    let config = Config::from_env()?;
    let file = config.data.join("state.json");
    match std::env::args().nth(1).as_deref() {
        None => {}
        Some("reset-admin") => {
            if !config.data.is_dir() { return Err("the server has not run here yet".into()) }
            // A running server has its own copy in memory and would write it back, so it has to do this itself.
            let then = if alone(&config.data)?.is_some() {
                State::load(&file)?.forget_owner(|| invite::Invites::new(&config.data).clear())?;
                let _ = fs::remove_file(config.data.join(RESET));
                "Start the server, then look for the new setup code in its log."
            } else {
                let ask = config.data.join(RESET);
                write_private(&ask, b"")?;
                let mut n = 0;
                while ask.exists() {
                    n += 1;
                    if n > 150 { return Err("the server has not done it yet and keeps trying. Its log may say why. If its disk is full, make room".into()) }
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                }
                "The new setup code is in the server's log."
            };
            let left = State::load(&file)?.devices().len();
            say!("Nobody manages this server any more: no device, no admin password, no open code or link. {then}\nIts devices, {left} of them, are still there and keep getting mail. Look through them in Ugot afterwards and remove those you do not know.");
            return Ok(());
        }
        Some("link") => {
            if !config.data.is_dir() { return Err("the server has not run here yet".into()) }
            let link = invite::link(&config.setup, &invite::leave(&config.data)?);
            say!("\n  In Ugot, add an account, choose Proton Mail and \"On a server\", and paste this link:\n\n  {link}\n\n{}\n  It works once, within an hour, and lets that Ugot manage the server. For another one, run this command again.\n", qr::terminal(&link));
            return Ok(());
        }
        Some("health") => return health(config.listen_health).await,
        Some("--version") => { say!("ugot-server {}", env!("CARGO_PKG_VERSION")); return Ok(()) }
        Some(a) => return Err(format!("{a} is not known. There are link, reset-admin and health").into()),
    }
    private_dir(&config.data)?;
    private_dir(&config.keys)?;
    // Until the process ends. Two at once would undo what the other one saves.
    let _alone = alone(&config.data)?.ok_or("another Ugot Server is using this data folder")?;
    let state = Arc::new(State::load(&file)?);
    let tls = Tls::new(&config)?;
    let bridge = Bridge::new(&config);
    bridge.folders()?;
    if !config.no_keychain { bridge.prepare_keychain().await? }

    let (imap, smtp, page) = (TcpListener::bind(config.listen_imap).await?, TcpListener::bind(config.listen_smtp).await?, TcpListener::bind(config.listen_web).await?);
    say!("ugot-server {} for {}", env!("CARGO_PKG_VERSION"), config.host);
    tokio::spawn(web::health(bridge.clone(), TcpListener::bind(config.listen_health).await?));
    let (data, keys, host, page_port, plain) = (config.data.clone(), config.keys.clone(), config.host.clone(), config.page, config.web_plain);
    let (quit, quitting) = watch::channel(false);
    let running = tokio::spawn(bridge.clone().run(quitting));
    let gate = Gate::new(state.clone(), bridge.clone(), host, page_port);
    tokio::spawn(gate.clone().serve(imap, tls.clone(), Port::Imap));
    tokio::spawn(gate.serve(smtp, tls.clone(), Port::Smtp));
    let web = Web::new(config, state.clone(), bridge, tls.fingerprint.clone());
    let mut wiped = web.wiped();
    tokio::spawn(web.clone().look_after());
    tokio::spawn(web::serve(web, page, (!plain).then_some(tls)));

    let (mut term, mut int) = (signal(SignalKind::terminate())?, signal(SignalKind::interrupt())?);
    let wipe = tokio::select! { _ = term.recv() => false, _ = int.recv() => false, _ = wiped.wait_for(|w| *w) => true };
    let _ = quit.send(true);
    let _ = running.await;
    // A last try, or whoever could not be removed for good is back after the restart.
    state.finish_removals();
    if wipe {
        // The answer to the browser gets a moment to leave.
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        for d in [&data, &keys] { empty(d).map_err(|e| format!("{} could not be emptied: {e}", d.display()))?; }
        say!("Everything is deleted.");
    }
    Ok(())
}
