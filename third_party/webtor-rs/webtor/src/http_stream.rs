//! Mycel: incremental HTTP/1.1 response parser, so a response body can be handed over as it
//! arrives (streamed chat answers) instead of after the connection closes.

/// What the parser has found so far.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamEvent {
    /// Status line and headers (names in lowercase).
    Head {
        status: u16,
        headers: Vec<(String, String)>,
    },
    /// A piece of the body (chunked framing already removed).
    Data(Vec<u8>),
    /// The whole body has been received.
    End,
}

#[derive(Debug)]
enum State {
    Head,
    Length(u64),
    UntilClose,
    ChunkSize,
    ChunkData(usize),
    ChunkCrlf,
    Trailer,
    Done,
}

/// Feeds raw bytes from the connection, yields [`StreamEvent`]s.
#[derive(Debug)]
pub struct ResponseParser {
    buf: Vec<u8>,
    state: State,
}

impl Default for ResponseParser {
    fn default() -> Self {
        Self::new()
    }
}

fn find(data: &[u8], pat: &[u8]) -> Option<usize> {
    data.windows(pat.len()).position(|w| w == pat)
}

impl ResponseParser {
    pub fn new() -> Self {
        Self {
            buf: Vec::new(),
            state: State::Head,
        }
    }

    /// The whole response has been read (later bytes are ignored).
    pub fn is_done(&self) -> bool {
        matches!(self.state, State::Done)
    }

    /// Adds bytes read from the connection.
    pub fn feed(&mut self, bytes: &[u8]) -> Result<Vec<StreamEvent>, String> {
        let mut out = Vec::new();
        if self.is_done() {
            return Ok(out);
        }
        self.buf.extend_from_slice(bytes);
        loop {
            match self.state {
                State::Head => {
                    let Some(end) = find(&self.buf, b"\r\n\r\n") else {
                        if self.buf.len() > 64 * 1024 {
                            return Err("HTTP headers too large".into());
                        }
                        break;
                    };
                    let head = String::from_utf8_lossy(&self.buf[..end]).to_string();
                    self.buf.drain(..end + 4);
                    let mut lines = head.split("\r\n");
                    let status: u16 = lines
                        .next()
                        .and_then(|l| l.split(' ').nth(1))
                        .and_then(|s| s.parse().ok())
                        .ok_or("invalid HTTP status line")?;
                    let headers: Vec<(String, String)> = lines
                        .filter_map(|l| l.split_once(':'))
                        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
                        .collect();
                    let get = |name: &str| headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
                    let chunked = get("transfer-encoding")
                        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
                    let length = get("content-length").and_then(|v| v.parse::<u64>().ok());
                    // 1xx responses are informational: skip them and read the next head.
                    if (100..200).contains(&status) {
                        continue;
                    }
                    out.push(StreamEvent::Head { status, headers });
                    self.state = if status == 204 || status == 304 {
                        State::Done
                    } else if chunked {
                        State::ChunkSize
                    } else {
                        match length {
                            Some(0) => State::Done,
                            Some(n) => State::Length(n),
                            None => State::UntilClose,
                        }
                    };
                    if self.is_done() {
                        out.push(StreamEvent::End);
                        break;
                    }
                }
                State::Length(remaining) => {
                    if self.buf.is_empty() {
                        break;
                    }
                    let take = (remaining as usize).min(self.buf.len());
                    out.push(StreamEvent::Data(self.buf.drain(..take).collect()));
                    let left = remaining - take as u64;
                    if left == 0 {
                        self.state = State::Done;
                        out.push(StreamEvent::End);
                        break;
                    }
                    self.state = State::Length(left);
                }
                State::UntilClose => {
                    if !self.buf.is_empty() {
                        out.push(StreamEvent::Data(std::mem::take(&mut self.buf)));
                    }
                    break;
                }
                State::ChunkSize => {
                    let Some(end) = find(&self.buf, b"\r\n") else {
                        if self.buf.len() > 1024 {
                            return Err("invalid chunk size line".into());
                        }
                        break;
                    };
                    let line = String::from_utf8_lossy(&self.buf[..end]).to_string();
                    self.buf.drain(..end + 2);
                    let hex = line.split(';').next().unwrap_or("").trim();
                    let size = usize::from_str_radix(hex, 16).map_err(|_| "invalid chunk size")?;
                    self.state = if size == 0 {
                        State::Trailer
                    } else {
                        State::ChunkData(size)
                    };
                }
                State::ChunkData(remaining) => {
                    if self.buf.is_empty() {
                        break;
                    }
                    let take = remaining.min(self.buf.len());
                    out.push(StreamEvent::Data(self.buf.drain(..take).collect()));
                    self.state = if take == remaining {
                        State::ChunkCrlf
                    } else {
                        State::ChunkData(remaining - take)
                    };
                }
                State::ChunkCrlf => {
                    if self.buf.len() < 2 {
                        break;
                    }
                    if &self.buf[..2] != b"\r\n" {
                        return Err("missing CRLF after chunk".into());
                    }
                    self.buf.drain(..2);
                    self.state = State::ChunkSize;
                }
                State::Trailer => {
                    // Trailer fields end with an empty line.
                    let Some(end) = find(&self.buf, b"\r\n") else {
                        break;
                    };
                    let empty = end == 0;
                    self.buf.drain(..end + 2);
                    if empty {
                        self.state = State::Done;
                        out.push(StreamEvent::End);
                        break;
                    }
                }
                State::Done => break,
            }
        }
        Ok(out)
    }

    /// The connection was closed: ends a body read until close, or reports a cut response.
    pub fn finish(&mut self) -> Result<Vec<StreamEvent>, String> {
        match self.state {
            State::Done => Ok(Vec::new()),
            State::UntilClose => {
                self.state = State::Done;
                Ok(vec![StreamEvent::End])
            }
            State::Head => Err("connection closed before the HTTP headers".into()),
            _ => Err("connection closed in the middle of the response".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(events: &[StreamEvent]) -> Vec<u8> {
        events
            .iter()
            .filter_map(|e| match e {
                StreamEvent::Data(d) => Some(d.clone()),
                _ => None,
            })
            .flatten()
            .collect()
    }

    /// Feeds the response one byte at a time: the worst split the network can produce.
    fn byte_by_byte(raw: &[u8]) -> Vec<StreamEvent> {
        let mut p = ResponseParser::new();
        let mut out = Vec::new();
        for b in raw {
            out.extend(p.feed(&[*b]).unwrap());
        }
        out.extend(p.finish().unwrap());
        out
    }

    #[test]
    fn content_length() {
        let raw = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nX-A: b\r\n\r\nhelloEXTRA";
        let ev = byte_by_byte(raw);
        assert_eq!(
            ev[0],
            StreamEvent::Head {
                status: 200,
                headers: vec![("content-length".into(), "5".into()), ("x-a".into(), "b".into())]
            }
        );
        assert_eq!(body(&ev), b"hello");
        assert_eq!(ev.last(), Some(&StreamEvent::End));
    }

    #[test]
    fn chunked_with_extensions_and_trailer() {
        let raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4;x=y\r\nWiki\r\n5\r\npedia\r\nE\r\n in\r\n\r\nchunks.\r\n0\r\nX-T: 1\r\n\r\n";
        let ev = byte_by_byte(raw);
        assert_eq!(body(&ev), b"Wikipedia in\r\n\r\nchunks.");
        assert_eq!(ev.last(), Some(&StreamEvent::End));
    }

    #[test]
    fn chunks_are_delivered_before_the_end() {
        let mut p = ResponseParser::new();
        let ev = p
            .feed(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n6\r\ndata: \r\n")
            .unwrap();
        assert_eq!(body(&ev), b"data: ");
        assert!(!ev.contains(&StreamEvent::End));
        let ev = p.feed(b"3\r\nabc\r\n0\r\n\r\n").unwrap();
        assert_eq!(body(&ev), b"abc");
        assert!(ev.contains(&StreamEvent::End));
    }

    #[test]
    fn until_close_and_cut_responses() {
        let ev = byte_by_byte(b"HTTP/1.1 200 OK\r\n\r\nall of it");
        assert_eq!(body(&ev), b"all of it");
        let mut p = ResponseParser::new();
        p.feed(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nshort").unwrap();
        assert!(p.finish().is_err());
    }

    #[test]
    fn informational_and_empty_responses() {
        let ev = byte_by_byte(b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 204 No Content\r\n\r\n");
        assert_eq!(ev.len(), 2);
        assert!(matches!(ev[0], StreamEvent::Head { status: 204, .. }));
        assert_eq!(ev[1], StreamEvent::End);
    }
}
