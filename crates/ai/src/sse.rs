/// Splits a byte stream into the `data` of server-sent events. Works on whole
/// lines, so it does not matter where the network cut the bytes.
#[derive(Default)]
pub(crate) struct Sse { buf: Vec<u8>, data: String }

/// No real event comes close; a server that never ends its line must not fill memory.
const MAX_EVENT: usize = 16 << 20;

impl Sse {
    /// `None` when an event is absurdly large.
    pub fn push(&mut self, bytes: &[u8]) -> Option<Vec<String>> {
        let mut from = self.buf.len();
        self.buf.extend_from_slice(bytes);
        let (mut start, mut out) = (0, vec![]);
        while let Some(i) = self.buf[from..].iter().position(|b| *b == b'\n') {
            let line = String::from_utf8_lossy(&self.buf[start..from + i]).into_owned();
            self.line(line.trim_end_matches('\r'), &mut out);
            start = from + i + 1;
            from = start;
        }
        self.buf.drain(..start);
        (self.buf.len() + self.data.len() <= MAX_EVENT).then_some(out)
    }

    /// The last event, when the server closed without the blank line after it.
    pub fn end(mut self) -> Vec<String> {
        let mut out = vec![];
        let line = String::from_utf8_lossy(&std::mem::take(&mut self.buf)).into_owned();
        self.line(line.trim_end_matches('\r'), &mut out);
        self.line("", &mut out);
        out
    }

    fn line(&mut self, line: &str, out: &mut Vec<String>) {
        if line.is_empty() {
            if !self.data.is_empty() { out.push(std::mem::take(&mut self.data)); }
        } else if let Some(d) = line.strip_prefix("data:") {
            if !self.data.is_empty() { self.data.push('\n'); }
            self.data += d.strip_prefix(' ').unwrap_or(d);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Sse;

    #[test]
    fn any_split_gives_the_same_events() {
        let s = ": hello\r\nevent: x\r\ndata: {\"a\":\"ñ 😀\"}\r\n\r\ndata: one\ndata:two\n\n: ping\n\ndata: last".as_bytes();
        let want = ["{\"a\":\"ñ 😀\"}", "one\ntwo", "last"];
        for i in 0..=s.len() {
            for j in i..=s.len() {
                let mut p = Sse::default();
                let mut got: Vec<String> = [&s[..i], &s[i..j], &s[j..]].iter().flat_map(|b| p.push(b).unwrap()).collect();
                got.extend(p.end());
                assert_eq!(got, want, "split at {i} and {j}");
            }
        }
    }

    #[test]
    fn an_endless_line_is_refused() {
        let mut p = Sse::default();
        let mb = vec![b'x'; 1 << 20];
        assert!((0..20).any(|_| p.push(&mb).is_none()));
    }
}
