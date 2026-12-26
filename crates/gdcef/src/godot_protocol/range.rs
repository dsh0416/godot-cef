//! HTTP Range header parsing utilities.
//!
//! Supports single ranges ("bytes=start-end", "bytes=start-", "bytes=-suffix_length")
//! and multi-range requests ("bytes=0-100,200-300").

/// Limit to prevent DoS via excessive multipart response generation
pub(crate) const MAX_MULTI_RANGES: usize = 10;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ByteRange {
    pub start: u64,
    pub end: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ParsedRanges {
    Missing,
    Invalid,
    Unsatisfiable,
    Single(ByteRange),
    Multi(Vec<ByteRange>),
}

#[derive(Debug, PartialEq, Eq)]
struct InvalidRange;

// Decimal positions can be larger than any file offset. Preserve the distinction
// between a large number (clip an end or suffix, reject a start) and bad syntax.
fn decimal(value: &str) -> Result<u64, InvalidRange> {
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err(InvalidRange);
    }
    Ok(value.parse().unwrap_or(u64::MAX))
}

/// Ok(None) means a syntactically valid interval selects no bytes of this file.
fn parse_single_range(spec: &str, file_size: u64) -> Result<Option<ByteRange>, InvalidRange> {
    let (start, end) = spec.split_once('-').ok_or(InvalidRange)?;
    let (start, end) = (start.trim(), end.trim());
    if start.is_empty() {
        let suffix = decimal(end)?;
        return Ok((file_size > 0 && suffix > 0).then(|| ByteRange {
            start: file_size.saturating_sub(suffix),
            end: file_size - 1,
        }));
    }

    let first = decimal(start)?;
    let last = if end.is_empty() {
        u64::MAX
    } else {
        let last = decimal(end)?;
        if last < first {
            return Err(InvalidRange);
        }
        // Both positions may have saturated. Compare normalized digits before
        // classifying an otherwise valid interval beyond EOF.
        if first == u64::MAX {
            let first = start.trim_start_matches('0');
            let last = end.trim_start_matches('0');
            if (last.len(), last) < (first.len(), first) {
                return Err(InvalidRange);
            }
        }
        last
    };
    Ok((first < file_size).then(|| ByteRange {
        start: first,
        end: last.min(file_size - 1),
    }))
}

pub(crate) fn parse_range_header(header: &str, file_size: u64) -> ParsedRanges {
    if header.is_empty() {
        return ParsedRanges::Missing;
    }
    let Some((unit, specs)) = header.trim().split_once('=') else {
        return ParsedRanges::Invalid;
    };
    if !unit.eq_ignore_ascii_case("bytes") {
        return ParsedRanges::Invalid;
    }

    let mut ranges = Vec::new();
    let mut has_valid_spec = false;
    for spec in specs.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        // Keep accepting usable members of a mixed list for compatibility.
        let Ok(range) = parse_single_range(spec, file_size) else {
            continue;
        };
        has_valid_spec = true;
        if let Some(range) = range {
            if ranges.len() == MAX_MULTI_RANGES {
                return ParsedRanges::Invalid;
            }
            ranges.push(range);
        }
    }
    match ranges.len() {
        0 if !has_valid_spec => ParsedRanges::Invalid,
        0 => ParsedRanges::Unsatisfiable,
        1 => ParsedRanges::Single(ranges.remove(0)),
        _ => ParsedRanges::Multi(ranges),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ParsedRanges::{Invalid, Missing, Unsatisfiable};

    const TEST_FILE_SIZE: u64 = 1000;

    // Helper to create a single range result
    fn single(start: u64, end: u64) -> ParsedRanges {
        ParsedRanges::Single(ByteRange { start, end })
    }

    // Helper to create a multi range result
    fn multi(ranges: Vec<(u64, u64)>) -> ParsedRanges {
        ParsedRanges::Multi(
            ranges
                .into_iter()
                .map(|(start, end)| ByteRange { start, end })
                .collect(),
        )
    }

    #[test]
    fn test_range_header_empty() {
        assert_eq!(parse_range_header("", TEST_FILE_SIZE), Missing);
    }

    #[test]
    fn test_range_header_no_bytes_prefix() {
        // Invalid: missing "bytes=" prefix
        assert_eq!(parse_range_header("0-100", TEST_FILE_SIZE), Invalid);
        assert_eq!(parse_range_header("range=0-100", TEST_FILE_SIZE), Invalid);
    }

    #[test]
    fn test_range_header_single_range_start_end() {
        // bytes=start-end
        assert_eq!(
            parse_range_header("bytes=0-100", TEST_FILE_SIZE),
            single(0, 100)
        );
        assert_eq!(
            parse_range_header("bytes=100-200", TEST_FILE_SIZE),
            single(100, 200)
        );
        assert_eq!(
            parse_range_header("bytes=0-999", TEST_FILE_SIZE),
            single(0, 999)
        );
        assert_eq!(
            parse_range_header("bytes=500-999", TEST_FILE_SIZE),
            single(500, 999)
        );
    }

    #[test]
    fn test_range_header_open_ended() {
        // bytes=start- (from start to end of file)
        assert_eq!(
            parse_range_header("bytes=0-", TEST_FILE_SIZE),
            single(0, 999)
        );
        assert_eq!(
            parse_range_header("bytes=100-", TEST_FILE_SIZE),
            single(100, 999)
        );
        assert_eq!(
            parse_range_header("bytes=500-", TEST_FILE_SIZE),
            single(500, 999)
        );
        assert_eq!(
            parse_range_header("bytes=999-", TEST_FILE_SIZE),
            single(999, 999)
        );
    }

    #[test]
    fn test_range_header_suffix_length() {
        // bytes=-suffix_length (last N bytes)
        assert_eq!(
            parse_range_header("bytes=-100", TEST_FILE_SIZE),
            single(900, 999)
        );
        assert_eq!(
            parse_range_header("bytes=-500", TEST_FILE_SIZE),
            single(500, 999)
        );
        assert_eq!(
            parse_range_header("bytes=-1", TEST_FILE_SIZE),
            single(999, 999)
        );

        // Suffix length >= file size should return entire file
        assert_eq!(
            parse_range_header("bytes=-1000", TEST_FILE_SIZE),
            single(0, 999)
        );
        assert_eq!(
            parse_range_header("bytes=-2000", TEST_FILE_SIZE),
            single(0, 999)
        );
    }

    #[test]
    fn test_range_header_suffix_zero() {
        // A suffix length of zero selects no bytes.
        assert_eq!(
            parse_range_header("bytes=-0", TEST_FILE_SIZE),
            Unsatisfiable
        );
    }

    #[test]
    fn test_range_header_multi_range() {
        // Multi-range requests should now be properly parsed
        assert_eq!(
            parse_range_header("bytes=0-100,200-300", TEST_FILE_SIZE),
            multi(vec![(0, 100), (200, 300)])
        );
        assert_eq!(
            parse_range_header("bytes=0-100,200-300,400-500", TEST_FILE_SIZE),
            multi(vec![(0, 100), (200, 300), (400, 500)])
        );
        assert_eq!(
            parse_range_header("bytes=0-50,100-150,200-250", TEST_FILE_SIZE),
            multi(vec![(0, 50), (100, 150), (200, 250)])
        );
    }

    #[test]
    fn test_range_header_multi_range_with_open_ended() {
        // Multi-range with open-ended ranges
        assert_eq!(
            parse_range_header("bytes=0-100,500-", TEST_FILE_SIZE),
            multi(vec![(0, 100), (500, 999)])
        );
        assert_eq!(
            parse_range_header("bytes=-100,0-50", TEST_FILE_SIZE),
            multi(vec![(900, 999), (0, 50)])
        );
    }

    #[test]
    fn test_range_header_multi_range_with_invalid_parts() {
        // Keep usable members even if another part has malformed syntax.
        assert_eq!(
            parse_range_header("bytes=0-100,abc-def", TEST_FILE_SIZE),
            single(0, 100)
        );

        // All parts invalid
        assert_eq!(
            parse_range_header("bytes=abc-def,xyz-123", TEST_FILE_SIZE),
            Invalid
        );
    }

    #[test]
    fn test_range_header_multi_range_empty_parts() {
        // Edge case: empty parts after comma (invalid parts filtered out)
        // "0-100" valid, empty string invalid, result is single
        assert_eq!(
            parse_range_header("bytes=0-100,", TEST_FILE_SIZE),
            single(0, 100)
        );

        // Leading comma - empty first part filtered out
        assert_eq!(
            parse_range_header("bytes=,0-100", TEST_FILE_SIZE),
            single(0, 100)
        );
    }

    #[test]
    fn test_range_header_multi_range_whitespace() {
        // Whitespace around ranges in multi-range
        assert_eq!(
            parse_range_header("bytes= 0-100 , 200-300 ", TEST_FILE_SIZE),
            multi(vec![(0, 100), (200, 300)])
        );
    }

    #[test]
    fn test_range_header_multi_range_limit() {
        // Exactly at the limit (MAX_MULTI_RANGES = 10) should work
        let at_limit = "bytes=0-10,20-30,40-50,60-70,80-90,100-110,120-130,140-150,160-170,180-190";
        assert_eq!(
            parse_range_header(at_limit, TEST_FILE_SIZE),
            multi(vec![
                (0, 10),
                (20, 30),
                (40, 50),
                (60, 70),
                (80, 90),
                (100, 110),
                (120, 130),
                (140, 150),
                (160, 170),
                (180, 190)
            ])
        );

        // Exceeding the limit should return Invalid (falls back to full file response)
        let over_limit =
            "bytes=0-10,20-30,40-50,60-70,80-90,100-110,120-130,140-150,160-170,180-190,200-210";
        assert_eq!(parse_range_header(over_limit, TEST_FILE_SIZE), Invalid);

        // Many more ranges should also return Invalid
        let many_ranges = (0..100)
            .map(|i| format!("{}-{}", i * 10, i * 10 + 5))
            .collect::<Vec<_>>()
            .join(",");
        assert_eq!(
            parse_range_header(&format!("bytes={}", many_ranges), TEST_FILE_SIZE),
            Invalid
        );
    }

    #[test]
    fn test_range_header_whitespace() {
        // Whitespace around numbers should be trimmed
        assert_eq!(
            parse_range_header("bytes= 0 - 100 ", TEST_FILE_SIZE),
            single(0, 100)
        );
        assert_eq!(
            parse_range_header("bytes=  100  -  ", TEST_FILE_SIZE),
            single(100, 999)
        );
        assert_eq!(
            parse_range_header("bytes=  -  100  ", TEST_FILE_SIZE),
            single(900, 999)
        );
    }

    #[test]
    fn test_range_header_invalid_numbers() {
        // Invalid start number
        assert_eq!(parse_range_header("bytes=abc-100", TEST_FILE_SIZE), Invalid);
        assert_eq!(parse_range_header("bytes=-1x-100", TEST_FILE_SIZE), Invalid);

        // Invalid end number (but valid start - end clamped to file size - 1)
        assert_eq!(parse_range_header("bytes=0-abc", TEST_FILE_SIZE), Invalid);

        // Invalid suffix
        assert_eq!(parse_range_header("bytes=-abc", TEST_FILE_SIZE), Invalid);

        // Negative numbers (parsed as invalid)
        assert_eq!(parse_range_header("bytes=--100", TEST_FILE_SIZE), Invalid);
    }

    #[test]
    fn test_range_header_malformed() {
        // Missing dash
        assert_eq!(parse_range_header("bytes=100", TEST_FILE_SIZE), Invalid);

        // Multiple dashes
        assert_eq!(
            parse_range_header("bytes=0-100-200", TEST_FILE_SIZE),
            Invalid
        );

        // Empty both sides
        assert_eq!(parse_range_header("bytes=-", TEST_FILE_SIZE), Invalid);
    }

    #[test]
    fn test_range_header_range_clamping() {
        // End value beyond file size should be clamped
        assert_eq!(
            parse_range_header("bytes=0-5000", TEST_FILE_SIZE),
            single(0, 999)
        );
        assert_eq!(
            parse_range_header("bytes=500-2000", TEST_FILE_SIZE),
            single(500, 999)
        );
    }

    #[test]
    fn test_range_header_start_beyond_file() {
        // A valid start can be beyond EOF.
        assert_eq!(
            parse_range_header("bytes=1000-2000", TEST_FILE_SIZE),
            Unsatisfiable
        );
        assert_eq!(
            parse_range_header("bytes=5000-", TEST_FILE_SIZE),
            Unsatisfiable
        );
    }

    #[test]
    fn test_range_header_edge_cases() {
        // Very small file (1 byte)
        assert_eq!(parse_range_header("bytes=0-0", 1), single(0, 0));
        assert_eq!(parse_range_header("bytes=0-", 1), single(0, 0));
        assert_eq!(parse_range_header("bytes=-1", 1), single(0, 0));
        assert_eq!(parse_range_header("bytes=1-", 1), Unsatisfiable); // start >= file_size

        // Very large numbers
        let large_file: u64 = 10_000_000_000;
        assert_eq!(
            parse_range_header("bytes=0-9999999999", large_file),
            single(0, 9999999999)
        );
        assert_eq!(
            parse_range_header("bytes=5000000000-", large_file),
            single(5000000000, 9999999999)
        );
    }

    #[test]
    fn test_range_header_zero_file_size() {
        // An empty file has no satisfiable byte intervals.
        assert_eq!(parse_range_header("bytes=0-0", 0), Unsatisfiable);
        assert_eq!(parse_range_header("bytes=0-", 0), Unsatisfiable);
        assert_eq!(parse_range_header("bytes=-1", 0), Unsatisfiable);
        assert_eq!(parse_range_header("bytes=-100", 0), Unsatisfiable);

        // Multi-range on empty file
        assert_eq!(parse_range_header("bytes=0-0,1-1", 0), Unsatisfiable);
    }

    #[test]
    fn test_range_header_multi_range_many_ranges() {
        // Test with many ranges
        assert_eq!(
            parse_range_header("bytes=0-10,100-110,200-210,300-310,400-410", TEST_FILE_SIZE),
            multi(vec![
                (0, 10),
                (100, 110),
                (200, 210),
                (300, 310),
                (400, 410)
            ])
        );
    }

    #[test]
    fn test_range_header_overlapping_ranges() {
        // Overlapping ranges are allowed per HTTP spec (server can coalesce or serve as-is)
        assert_eq!(
            parse_range_header("bytes=0-100,50-150", TEST_FILE_SIZE),
            multi(vec![(0, 100), (50, 150)])
        );
    }

    #[test]
    fn distinguish_invalid_fields_from_unsatisfiable_ranges() {
        for value in ["bytes=", "bytes=,,", "bytes=+2-3", "bytes=5-4", "bytes=2-x"] {
            assert_eq!(parse_range_header(value, 0), Invalid);
            assert_eq!(parse_range_header(value, 100), Invalid);
        }
        assert_eq!(parse_range_header("bytes=5-,6-9,-0", 5), Unsatisfiable);
        assert_eq!(parse_range_header("bytes=5-,2-3,-0", 5), single(2, 3));
        assert_eq!(
            parse_range_header("BYTES=0-1,6-9,3-", 5),
            multi(vec![(0, 1), (3, 4)])
        );
    }

    #[test]
    fn decimal_overflow_preserves_range_semantics() {
        assert_eq!(
            parse_range_header("bytes=18446744073709551616-18446744073709551615", 10),
            Invalid
        );
        assert_eq!(
            parse_range_header("bytes=18446744073709551616-", 10),
            Unsatisfiable
        );
        assert_eq!(
            parse_range_header("bytes=5-18446744073709551616", 10),
            single(5, 9)
        );
        assert_eq!(
            parse_range_header("bytes=-18446744073709551616", 10),
            single(0, 9)
        );
    }

    #[test]
    fn test_single_range_helper() {
        // Test parse_single_range directly
        assert_eq!(
            parse_single_range("0-100", TEST_FILE_SIZE),
            Ok(Some(ByteRange { start: 0, end: 100 }))
        );
        assert_eq!(
            parse_single_range("100-", TEST_FILE_SIZE),
            Ok(Some(ByteRange {
                start: 100,
                end: 999
            }))
        );
        assert_eq!(
            parse_single_range("-100", TEST_FILE_SIZE),
            Ok(Some(ByteRange {
                start: 900,
                end: 999
            }))
        );
        assert_eq!(
            parse_single_range("invalid", TEST_FILE_SIZE),
            Err(InvalidRange)
        );
        assert_eq!(parse_single_range("", TEST_FILE_SIZE), Err(InvalidRange));
    }
}
