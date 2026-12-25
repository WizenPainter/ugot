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
    say,
    state::State,
    tls::Tls,
    web::{self, Web},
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
            State::load(&file)?.forget_admin()?;
            say!("The admin password is gone. Restart the server, then look for the new setup code in its log.");
            return Ok(());
        }
        Some("health") => return health(config.listen_health).await,
        Some("--version") => { say!("ugot-server {}", env!("CARGO_PKG_VERSION")); return Ok(()) }
        Some(a) => return Err(format!("{a} is not known. There are reset-admin and health").into()),
    }
    private_dir(&config.data)?;
    private_dir(&config.keys)?;
    let state = Arc::new(State::load(&file)?);
    let tls = Tls::new(&config)?;
    let bridge = Bridge::new(&config);
    bridge.folders()?;
    if !config.no_keychain { bridge.prepare_keychain().await? }

    let (imap, smtp, page) = (TcpListener::bind(config.listen_imap).await?, TcpListener::bind(config.listen_smtp).await?, TcpListener::bind(config.listen_web).await?);
    say!("ugot-server {} for {}", env!("CARGO_PKG_VERSION"), config.host);
    tokio::spawn(web::health(bridge.clone(), TcpListener::bind(config.listen_health).await?));
    let (data, keys, host, plain) = (config.data.clone(), config.keys.clone(), config.host.clone(), config.web_plain);
    let (quit, quitting) = watch::channel(false);
    let running = tokio::spawn(bridge.clone().run(quitting));
    let gate = Gate::new(state.clone(), bridge.clone(), host);
    tokio::spawn(gate.clone().serve(imap, tls.clone(), Port::Imap));
    tokio::spawn(gate.serve(smtp, tls.clone(), Port::Smtp));
    let web = Web::new(config, state, bridge, tls.fingerprint.clone());
    let mut wiped = web.wiped();
    tokio::spawn(web::serve(web, page, (!plain).then_some(tls)));

    let (mut term, mut int) = (signal(SignalKind::terminate())?, signal(SignalKind::interrupt())?);
    let wipe = tokio::select! { _ = term.recv() => false, _ = int.recv() => false, _ = wiped.wait_for(|w| *w) => true };
    let _ = quit.send(true);
    let _ = running.await;
    if wipe {
        // The answer to the browser gets a moment to leave.
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        for d in [&data, &keys] { empty(d).map_err(|e| format!("{} could not be emptied: {e}", d.display()))?; }
        say!("Everything is deleted.");
    }
    Ok(())
}
