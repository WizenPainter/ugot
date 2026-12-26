//! QR codes, for the page and for a terminal.

use qrcodegen::{QrCode, QrCodeEcc};

/// The empty margin a camera needs.
const MARGIN: i32 = 4;

/// Black on white, whatever the terminal's own colours. Two rows of the code are one line of text.
pub fn terminal(text: &str) -> String {
    let Ok(q) = QrCode::encode_text(text, QrCodeEcc::Low) else { return String::new() };
    let (from, to) = (-MARGIN / 2, q.size() + MARGIN / 2);
    (from..to).step_by(2).map(|y| {
        let line: String = (from..to).map(|x| match (q.get_module(x, y), q.get_module(x, y + 1)) { (true, true) => '█', (true, false) => '▀', (false, true) => '▄', _ => ' ' }).collect();
        format!("  \x1b[30;107m{line}\x1b[0m\n")
    }).collect()
}

pub fn svg(text: &str) -> String {
    let Ok(q) = QrCode::encode_text(text, QrCodeEcc::Medium) else { return String::new() };
    let (n, mut path) = (q.size(), String::new());
    for y in 0..n { for x in 0..n { if q.get_module(x, y) { path += &format!("M{} {}h1v1h-1z", x + MARGIN, y + MARGIN); } } }
    format!("<svg class=\"qr\" viewBox=\"0 0 {0} {0}\" role=\"img\" aria-label=\"QR code\"><path fill=\"#fff\" d=\"M0 0h{0}v{0}H0z\"/><path d=\"{path}\"/></svg>", n + 2 * MARGIN)
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_line_is_as_long_as_the_others() {
        let t = super::terminal("https://bridge.example.com/#abcd-efgh-jkmn-pqrs-tuvw");
        let long: Vec<usize> = t.lines().map(|l| l.chars().count()).collect();
        assert!(long.len() > 12 && long.iter().all(|n| *n == long[0]), "{t}");
        let s = super::svg("https://bridge.example.com/#abcd-efgh");
        assert!(s.starts_with("<svg") && s.contains("M4 4h1") && !s.contains("style"));
    }
}
