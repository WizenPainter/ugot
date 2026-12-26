//! Stands in for the phone, to try "Set up your phone" without one: `cargo run -p ugot-mail --example phone -- CODE [NAME]`.
//! CODE is the link, or a picture (PNG) of the screen that shows it. Keeps what it gets in memory only, and says no passwords.
use futures_executor::block_on;
use std::sync::Arc;
use ugot_core::{MemorySecrets, SecretStore, Store};
use ugot_mail::{Config, Engine};

/// What a camera does.
fn read(picture: &str) -> String {
    let mut d = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(picture).expect("no such picture")));
    d.set_transformations(png::Transformations::normalize_to_color8());
    let mut r = d.read_info().unwrap();
    let mut b = vec![0; r.output_buffer_size().unwrap()];
    let i = r.next_frame(&mut b).unwrap();
    let step = i.color_type.samples();
    let grey = |x: usize, y: usize| { let p = &b[y * i.line_size + x * step..]; if step < 3 { p[0] } else { ((p[0] as u32 * 3 + p[1] as u32 * 6 + p[2] as u32) / 10) as u8 } };
    let mut image = rqrr::PreparedImage::prepare_from_greyscale(i.width as usize, i.height as usize, grey);
    image.detect_grids().iter().find_map(|g| g.decode().ok()).expect("no code in the picture").1
}

fn main() {
    let mut args = std::env::args().skip(1);
    let code = args.next().expect("phone CODE [NAME]");
    let link = if code.ends_with(".png") { read(&code) } else { code };
    let (store, secrets) = (Store::open_in_memory().unwrap(), Arc::new(MemorySecrets::default()));
    let engine = Engine::start(store, secrets.clone(), Config::default()).unwrap();
    let got = block_on(async {
        let v = engine.visit(&link, &args.next().unwrap_or_else(|| "iPhone".into())).await?;
        println!("code {} on {}", v.code, v.computer);
        v.finish().await
    });
    match got {
        Ok(a) => {
            for (what, all) in [("ready", &a.ready), ("sign in", &a.sign_in), ("password", &a.password)] {
                for a in all { println!("{what}: {} ({}) {}", a.email, a.title(), if secrets.get(&a.secret_key()).unwrap().is_some() { "with password" } else { "without password" }); }
            }
            for e in &a.already { println!("already: {e}"); }
            for e in &a.refused { println!("refused: {e}"); }
            println!("done");
            // Without waiting for the accounts, which have only just begun to connect.
            std::process::exit(0)
        }
        Err(e) => { println!("failed: {e}"); std::process::exit(1) }
    }
}
