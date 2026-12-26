//! Build response metadata once and drive every body through the same cursor.
//! Only multipart framing and error messages live in memory. Files stay open
//! until the body is consumed, cancelled or fails.

use super::range::{ParsedRanges, parse_range_header};
use std::collections::VecDeque;
use std::io;

const BOUNDARY: &str = "godot_cef_multipart_boundary";
const MAX_CHUNK: usize = 64 * 1024;

/// A bounded chunk borrowed until the next read. Empty means EOF or failure.
pub(super) trait FileSource {
    fn read_at(&mut self, offset: u64, count: usize) -> &[u8];
}

enum Part {
    Text(String),
    File { start: u64, len: u64 },
}

impl Part {
    fn len(&self) -> u64 {
        match self {
            Self::Text(text) => text.len() as u64,
            Self::File { len, .. } => *len,
        }
    }
}

pub(super) struct Response<S> {
    pub status: i32,
    pub content_type: String,
    pub content_range: Option<String>,
    pub length: i64,
    source: Option<S>,
    parts: VecDeque<Part>,
    offset: u64,
}

impl<S: FileSource> Response<S> {
    pub fn error(status: i32, message: String) -> Self {
        Self {
            status,
            content_type: "text/plain".into(),
            content_range: None,
            length: message.len() as i64,
            source: None,
            parts: VecDeque::from([Part::Text(message)]),
            offset: 0,
        }
    }

    pub fn file(source: S, size: u64, mime: &str, range_header: &str) -> Self {
        let mut parts = VecDeque::new();
        let mut content_type = mime.to_owned();
        let mut content_range = None;
        let status = match parse_range_header(range_header, size) {
            ParsedRanges::Missing | ParsedRanges::Invalid => {
                if size > 0 {
                    parts.push_back(Part::File {
                        start: 0,
                        len: size,
                    });
                }
                200
            }
            ParsedRanges::Unsatisfiable => {
                content_range = Some(format!("bytes */{size}"));
                416
            }
            ParsedRanges::Single(range) => {
                content_range = Some(format!("bytes {}-{}/{size}", range.start, range.end));
                parts.push_back(Part::File {
                    start: range.start,
                    len: range.end - range.start + 1,
                });
                206
            }
            ParsedRanges::Multi(ranges) => {
                content_type = format!("multipart/byteranges; boundary={BOUNDARY}");
                for range in ranges {
                    parts.push_back(Part::Text(format!(
                        "--{BOUNDARY}\r\nContent-Type: {mime}\r\nContent-Range: bytes {}-{}/{size}\r\n\r\n",
                        range.start, range.end
                    )));
                    parts.push_back(Part::File {
                        start: range.start,
                        len: range.end - range.start + 1,
                    });
                    parts.push_back(Part::Text("\r\n".into()));
                }
                parts.push_back(Part::Text(format!("--{BOUNDARY}--\r\n")));
                206
            }
        };

        // CEF takes a signed length. Repeated, overlapping ranges can overflow
        // it even when the underlying file fits.
        let Some(length) = parts.iter().try_fold(0_i64, |total, part| {
            total.checked_add(i64::try_from(part.len()).ok()?)
        }) else {
            return Self::error(500, "Response too large".into());
        };
        Self {
            status,
            content_type,
            content_range,
            length,
            source: (!parts.is_empty()).then_some(source),
            parts,
            offset: 0,
        }
    }

    /// CEF accepts short reads. Deliver at most one part per callback so a
    /// file error never follows a partial write in the same call.
    pub fn read(&mut self, max: usize, write: impl FnOnce(&[u8])) -> io::Result<usize> {
        let Some(part) = self.parts.front() else {
            return Ok(0);
        };
        let count = (part.len() - self.offset).min(max.min(MAX_CHUNK) as u64) as usize;
        if count == 0 {
            return Ok(0);
        }
        let chunk = match part {
            Part::Text(text) => &text.as_bytes()[self.offset as usize..][..count],
            Part::File { start, .. } => match self.source.as_mut() {
                Some(source) => source.read_at(start + self.offset, count),
                None => &[],
            },
        };
        let n = chunk.len();
        if n == 0 || n > count {
            // A truncated source must not emit a successful multipart trailer.
            self.cancel();
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        write(chunk);
        self.skip(n as u64);
        Ok(n)
    }

    /// Skip relative to the response, including framing, without touching disk.
    pub fn skip(&mut self, count: u64) -> u64 {
        let mut remaining = count;
        while remaining > 0
            && let Some(part) = self.parts.front()
        {
            let step = remaining.min(part.len() - self.offset);
            self.offset += step;
            remaining -= step;
            if self.offset == part.len() {
                self.parts.pop_front();
                self.offset = 0;
            }
        }
        if self.parts.is_empty() {
            self.source = None;
        }
        count - remaining
    }

    pub fn cancel(&mut self) {
        self.source = None;
        self.parts.clear();
        self.offset = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Source {
        data: &'static [u8],
        reads: Vec<(u64, usize)>,
    }

    impl FileSource for Source {
        fn read_at(&mut self, offset: u64, count: usize) -> &[u8] {
            self.reads.push((offset, count));
            let data = self.data.get(offset as usize..).unwrap_or_default();
            &data[..data.len().min(count)]
        }
    }

    fn response(size: u64, range: &str) -> Response<Source> {
        let source = Source {
            data: b"0123456789",
            reads: Vec::new(),
        };
        Response::file(source, size, "text/plain", range)
    }

    fn drain(response: &mut Response<Source>, chunk_size: usize) -> io::Result<Vec<u8>> {
        let mut data = Vec::new();
        while response.read(chunk_size, |chunk| data.extend_from_slice(chunk))? > 0 {}
        if response.source.is_some() {
            return Err(io::Error::other("EOF retained file"));
        }
        Ok(data)
    }

    fn body(response: &mut Response<Source>, chunk_size: usize) -> Vec<u8> {
        let result = drain(response, chunk_size);
        assert!(result.is_ok(), "unexpected read failure {result:?}");
        result.unwrap_or_default()
    }

    #[test]
    fn full_and_invalid_range_stream_without_prefetch() {
        for header in ["", "bytes=foo", "bytes=5-2", "other=7-"] {
            let mut response = response(10, header);
            assert_eq!(response.status, 200);
            assert_eq!(response.content_type, "text/plain");
            assert_eq!(response.content_range, None);
            assert_eq!(response.length, 10);
            assert!(response.source.as_ref().is_some_and(|f| f.reads.is_empty()));
            assert!(matches!(response.read(0, |_| {}), Ok(0)));
            assert_eq!(response.skip(2), 2);
            assert!(matches!(
                response.read(3, |bytes| assert_eq!(bytes, b"234")),
                Ok(3)
            ));
            assert!(
                response
                    .source
                    .as_ref()
                    .is_some_and(|f| f.reads == [(2, 3)])
            );
            assert_eq!(body(&mut response, 2), b"56789");
            assert_eq!(response.length, 10);
            assert_eq!(response.skip(1), 0);
        }
    }

    #[test]
    fn single_range_reads_and_skips_are_relative_to_the_selected_body() {
        for header in ["bytes=3-", "bytes=-7", "bytes=3-90", "bytes=10-,3-9"] {
            let mut response = response(10, header);
            assert_eq!(response.status, 206);
            assert_eq!(response.length, 7);
            assert_eq!(response.content_range.as_deref(), Some("bytes 3-9/10"));
            assert_eq!(response.skip(2), 2);
            assert!(response.source.as_ref().is_some_and(|f| f.reads.is_empty()));
            assert_eq!(body(&mut response, 8), b"56789");
        }
        let mut bounded = response(10, "bytes=1-3");
        assert_eq!(body(&mut bounded, 99), b"123");
    }

    #[test]
    fn empty_and_unsatisfiable_responses_do_not_retain_the_source() {
        for (size, header) in [(0, "bytes=0-"), (10, "bytes=10-"), (10, "bytes=15-20,-0")] {
            let mut response = response(size, header);
            assert_eq!(response.status, 416);
            assert_eq!(response.content_range, Some(format!("bytes */{size}")));
            assert_eq!(response.length, 0);
            assert!(response.source.is_none());
            assert!(body(&mut response, 1).is_empty());
        }
        let mut empty = response(0, "");
        assert_eq!(empty.status, 200);
        assert_eq!(empty.content_range, None);
        assert_eq!(empty.length, 0);
        assert!(body(&mut empty, 1).is_empty());
    }

    #[test]
    fn multipart_length_and_every_skip_position_match_the_wire_body() {
        let expected = format!(
            "--{BOUNDARY}\r\nContent-Type: text/plain\r\nContent-Range: bytes 8-9/10\r\n\r\n89\r\n\
             --{BOUNDARY}\r\nContent-Type: text/plain\r\nContent-Range: bytes 0-2/10\r\n\r\n012\r\n\
             --{BOUNDARY}--\r\n"
        );
        for skip in 0..=expected.len() + 1 {
            let mut response = response(10, "bytes=-2,0-2");
            assert_eq!(response.status, 206);
            assert_eq!(
                response.content_type,
                format!("multipart/byteranges; boundary={BOUNDARY}")
            );
            assert_eq!(response.content_range, None);
            assert_eq!(response.length, expected.len() as i64);
            let actual = skip.min(expected.len());
            assert_eq!(response.skip(skip as u64), actual as u64);
            assert_eq!(body(&mut response, 1), &expected.as_bytes()[actual..]);
        }
    }

    #[test]
    fn large_files_are_bounded_and_offsets_stay_64_bit() {
        for header in ["", "bytes=1-"] {
            let mut response = response(1 << 34, header);
            assert!(response.source.as_ref().is_some_and(|f| f.reads.is_empty()));
            let offset = u64::from(!header.is_empty());
            assert_eq!(
                response.read(usize::MAX, |_| {}).ok(),
                Some(10 - offset as usize)
            );
            assert!(
                response
                    .source
                    .as_ref()
                    .is_some_and(|f| f.reads == [(offset, MAX_CHUNK)])
            );
            assert_eq!(response.skip(1 << 33), 1 << 33);
            assert_eq!(response.skip(u64::MAX), (1 << 33) - 10);
            assert!(response.source.is_none());
        }
        let overflow = response(i64::MAX as u64, "bytes=0-,0-");
        assert_eq!(overflow.status, 500);
        assert!(overflow.source.is_none());
    }

    #[test]
    fn concurrent_large_responses_have_independent_cursors_and_bounded_reads() {
        struct Generated {
            buffer: Vec<u8>,
        }
        impl FileSource for Generated {
            fn read_at(&mut self, offset: u64, count: usize) -> &[u8] {
                assert!(count <= MAX_CHUNK);
                self.buffer.resize(count, 0);
                self.buffer.fill((offset % 251) as u8);
                &self.buffer
            }
        }
        std::thread::scope(|scope| {
            for i in 0..4 {
                scope.spawn(move || {
                    let start = (1_u64 << 33) + i;
                    let mut response = Response::file(
                        Generated { buffer: Vec::new() },
                        1_u64 << 34,
                        "application/octet-stream",
                        &format!("bytes={start}-"),
                    );
                    for step in 0..3 {
                        let expected = ((start + step * MAX_CHUNK as u64) % 251) as u8;
                        let read = response.read(usize::MAX, |chunk| {
                            assert!(chunk.iter().all(|&b| b == expected));
                        });
                        assert_eq!(read.ok(), Some(MAX_CHUNK));
                    }
                    response.cancel();
                    assert!(response.source.is_none());
                });
            }
        });
    }

    #[test]
    fn cancellation_and_truncation_end_the_response() {
        for header in ["", "bytes=2-5", "bytes=2-5,7-8"] {
            let mut response = response(10, header);
            assert!(matches!(response.read(1, |_| {}), Ok(1)));
            response.cancel();
            response.cancel();
            assert_eq!(response.skip(1), 0);
            assert!(body(&mut response, 1).is_empty());
        }
        let mut truncated = response(20, "bytes=9-11,0-1");
        assert!(
            matches!(drain(&mut truncated, 16), Err(e) if e.kind() == io::ErrorKind::UnexpectedEof)
        );
        assert!(body(&mut truncated, 1).is_empty());
        let mut error = Response::<Source>::error(404, "missing".into());
        assert_eq!(error.skip(2), 2);
        assert_eq!(body(&mut error, 2), b"ssing");
    }
}
