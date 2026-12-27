//! CEF resource and scheme handler implementations.
//!
//! This module provides the CEF callbacks that serve resources from
//! Godot's filesystem in response to `res://` and `user://` URL requests.

use cef::{
    CefStringUtf16, ImplRequest, ImplResourceHandler, ImplResponse, ImplSchemeHandlerFactory,
    ResourceHandler, SchemeHandlerFactory, WrapResourceHandler, WrapSchemeHandlerFactory, rc::Rc,
    wrap_resource_handler, wrap_scheme_handler_factory,
};
use godot::classes::FileAccess;
use godot::classes::file_access::ModeFlags;
use godot::prelude::*;
use percent_encoding::percent_decode_str;
use std::path::Path;
use std::sync::{Arc, Mutex};
use url::Url;

use super::GodotScheme;
use super::mime::get_mime_type;
use super::response::{FileSource, Response};

/// Validate that a string contains only valid percent-encoded sequences.
///
/// Returns `false` if there are malformed percent sequences like `%`, `%G`, `%2`.
/// This is stricter than the percent-encoding crate which leaves invalid sequences as-is.
fn has_valid_percent_encoding(input: &str) -> bool {
    let mut chars = input.chars().peekable();

    while let Some(c) = chars.next() {
        if c == '%' {
            match (chars.next(), chars.next()) {
                (Some(h1), Some(h2)) if h1.is_ascii_hexdigit() && h2.is_ascii_hexdigit() => {}
                _ => return false,
            }
        }
    }

    true
}

/// Check if a URL string contains path traversal patterns in encoded form.
///
/// This checks for traversal patterns BEFORE URL normalization to prevent
/// the URL parser from resolving away the `..` segments. Handles:
/// - Plain `..`
/// - Percent-encoded dots: `%2e%2e`, `%2E%2E`
/// - Backslash variants: `..\\`, `%5c`
fn contains_path_traversal_encoded(url: &str) -> bool {
    if let Ok(decoded) = percent_decode_str(url).decode_utf8()
        && contains_path_traversal(&decoded)
    {
        return true;
    }
    contains_path_traversal(url)
}

/// Check if a path contains path traversal patterns.
///
/// Returns `true` if the path is suspicious and should be rejected.
/// Handles both forward slashes and backslashes (for Windows compatibility).
fn contains_path_traversal(decoded_path: &str) -> bool {
    // Normalize backslashes to forward slashes to catch Windows-style traversal
    let normalized = decoded_path.replace('\\', "/");

    // Check each component for ".." traversal
    for component in normalized.split('/') {
        if component == ".." {
            return true;
        }
    }

    false
}

/// Parse a URL into a Godot filesystem path.
///
/// Uses the `percent-encoding` crate for robust percent-decoding. Returns `None`
/// if the URL contains path traversal patterns, invalid encoding, or other
/// security concerns.
///
/// Note: `res://` and `user://` are custom Godot schemes that don't follow
/// standard URL authority rules - everything after `://` is treated as the path,
/// not as host + path. We intentionally do NOT use URL normalization to avoid
/// silently resolving `..` traversal patterns.
pub(crate) fn parse_godot_url(url_str: &str, scheme: GodotScheme) -> Option<String> {
    if contains_path_traversal_encoded(url_str) {
        return None;
    }

    // For custom schemes like res://, the url crate treats the first path
    // component as a host, so we reconstruct the full path ourselves.
    let path_encoded = if let Ok(parsed_url) = Url::parse(url_str) {
        if parsed_url.scheme() == scheme.name() {
            let host = parsed_url.host_str().unwrap_or("");
            let url_path = parsed_url.path();

            if host.is_empty() {
                url_path.strip_prefix('/').unwrap_or(url_path).to_string()
            } else {
                // When the URL is of the form `res://file.html?v=1` or `user://data.json#frag`,
                // `Url::parse` will treat `file.html`/`data.json` as the host and `/` as the path.
                // In those cases, we must *not* append a trailing slash, otherwise we end up with
                // `file.html/` which `finalize_godot_path` then treats as a directory.
                if url_path == "/" {
                    // Reconstruct what was after `scheme://` up to any `?` or `#` to see if there
                    // was an explicit trailing slash in the original URL.
                    let scheme_prefix = format!("{}://", scheme.name());
                    let had_trailing_slash = url_str
                        .strip_prefix(&scheme_prefix)
                        .map(|rest| {
                            let end = rest.find(['?', '#']).unwrap_or(rest.len());
                            rest[..end].ends_with('/')
                        })
                        // If we can't determine it reliably, preserve the previous behavior.
                        .unwrap_or(true);

                    if !had_trailing_slash {
                        host.to_string()
                    } else {
                        format!("{}{}", host, url_path)
                    }
                } else {
                    format!("{}{}", host, url_path)
                }
            }
        } else {
            return parse_godot_url_manual(url_str, scheme);
        }
    } else {
        return parse_godot_url_manual(url_str, scheme);
    };

    if !has_valid_percent_encoding(&path_encoded) {
        return None;
    }

    let path = percent_decode_str(&path_encoded)
        .decode_utf8()
        .ok()?
        .into_owned();

    if path.contains('\0') {
        return None;
    }

    if contains_path_traversal(&path) {
        return None;
    }

    finalize_godot_path(&path, scheme)
}

/// Manual URL parsing fallback for relative paths or when URL crate fails.
fn parse_godot_url_manual(url_str: &str, scheme: GodotScheme) -> Option<String> {
    if contains_path_traversal_encoded(url_str) {
        return None;
    }

    // Strip query parameters and URL fragments
    let url_without_query = url_str
        .split_once('?')
        .map(|(path, _)| path)
        .unwrap_or(url_str);
    let url_clean = url_without_query
        .split_once('#')
        .map(|(path, _)| path)
        .unwrap_or(url_without_query);

    let path_encoded = url_clean
        .strip_prefix(scheme.prefix())
        .or_else(|| url_clean.strip_prefix(scheme.short_prefix()))
        .unwrap_or(url_clean);

    if !has_valid_percent_encoding(path_encoded) {
        return None;
    }

    let path = percent_decode_str(path_encoded)
        .decode_utf8()
        .ok()?
        .into_owned();

    if path.contains('\0') {
        return None;
    }

    if contains_path_traversal(&path) {
        return None;
    }

    finalize_godot_path(&path, scheme)
}

/// Finalize a decoded path into a full Godot path, adding index.html if needed.
fn finalize_godot_path(path: &str, scheme: GodotScheme) -> Option<String> {
    let path = path.strip_prefix('/').unwrap_or(path);
    let mut full_path = format!("{}{}", scheme.prefix(), path);

    // Determine whether the last path component (ignoring trailing '/')
    // has an extension (i.e., contains a dot). This avoids treating dots
    // in parent directory names as file extensions.
    let trimmed = full_path.trim_end_matches('/');
    let last_segment = trimmed.rsplit('/').next().unwrap_or("");
    let has_extension = last_segment.contains('.');

    if full_path.ends_with('/') || !has_extension || full_path.ends_with(scheme.prefix()) {
        if !full_path.ends_with('/') {
            full_path.push('/');
        }
        full_path.push_str("index.html");
    }

    Some(full_path)
}

struct GodotFile {
    file: Gd<FileAccess>,
    chunk: PackedByteArray,
}

impl FileSource for GodotFile {
    fn read_at(&mut self, offset: u64, count: usize) -> &[u8] {
        if self.file.get_position() != offset {
            self.file.seek(offset);
            if self.file.get_position() != offset {
                return &[];
            }
        }
        self.chunk = self.file.get_buffer(count as i64);
        self.chunk.as_slice()
    }
}

fn open_resource(url: &str, scheme: GodotScheme, range_header: &str) -> Response<GodotFile> {
    let Some(path) = parse_godot_url(url, scheme) else {
        return Response::error(403, "Forbidden: Invalid path".into());
    };
    let godot_path = GString::from(&path);
    let Some(file) = FileAccess::open(&godot_path, ModeFlags::READ) else {
        return if FileAccess::file_exists(&godot_path) {
            Response::error(500, format!("Failed to open file: {path}"))
        } else {
            Response::error(404, format!("File not found: {path}"))
        };
    };
    let size = file.get_length();
    let extension = Path::new(&path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    let source = GodotFile {
        file,
        chunk: PackedByteArray::new(),
    };
    Response::file(source, size, get_mime_type(extension), range_header)
}

// CEF dispatches ordered reads on worker threads and cancellation on the IO
// thread. Cloned handlers must share one cursor and one open file per request.
#[derive(Clone)]
pub struct GodotResourceHandler {
    state: Arc<Mutex<Option<Response<GodotFile>>>>,
    scheme: GodotScheme,
}

impl GodotResourceHandler {
    pub fn new(scheme: GodotScheme) -> Self {
        Self {
            state: Arc::default(),
            scheme,
        }
    }
}

// Returning true with zero bytes would promise an asynchronous continuation.
// This handler performs synchronous reads and skips only.
const ERR_FAILED: i32 = -2;

wrap_resource_handler! {
    pub struct GodotResourceHandlerImpl {
        handler: GodotResourceHandler,
    }

    impl ResourceHandler {
        fn open(
            &self,
            request: Option<&mut cef::Request>,
            handle_request: Option<&mut ::std::os::raw::c_int>,
            _callback: Option<&mut cef::Callback>,
        ) -> ::std::os::raw::c_int {
            if let Some(handle_request) = handle_request {
                *handle_request = true as _;
            }
            let Some(request) = request else {
                return false as _;
            };
            let url = CefStringUtf16::from(&request.url()).to_string();
            let range_header = request.header_by_name(Some(&"Range".into()));
            let range = CefStringUtf16::from(&range_header).to_string();
            let Ok(mut state) = self.handler.state.lock() else {
                return false as _;
            };
            *state = Some(open_resource(&url, self.handler.scheme, &range));
            true as _
        }

        fn response_headers(
            &self,
            response: Option<&mut cef::Response>,
            response_length: Option<&mut i64>,
            _redirect_url: Option<&mut cef::CefStringUtf16>,
        ) {
            let Ok(state) = self.handler.state.lock() else {
                return;
            };
            let Some(resource) = state.as_ref() else {
                return;
            };
            if let Some(length) = response_length {
                *length = resource.length;
            }
            let Some(response) = response else {
                return;
            };
            response.set_status(resource.status);
            let status_text = match resource.status {
                200 => "OK",
                206 => "Partial Content",
                403 => "Forbidden",
                404 => "Not Found",
                416 => "Range Not Satisfiable",
                500 => "Internal Server Error",
                _ => "Unknown",
            };
            response.set_status_text(Some(&status_text.into()));
            let content_type = resource.content_type.as_str();
            response.set_mime_type(Some(&content_type.into()));
            let header = |key: &str, value: &str| {
                response.set_header_by_name(Some(&key.into()), Some(&value.into()), true as _);
            };
            header("Content-Type", content_type);
            header("Content-Length", &resource.length.to_string());
            header("Access-Control-Allow-Origin", "*");
            header("Accept-Ranges", "bytes");
            if let Some(range) = &resource.content_range {
                header("Content-Range", range);
            }
        }

        fn read(
            &self,
            data_out: *mut u8,
            bytes_to_read: ::std::os::raw::c_int,
            bytes_read: Option<&mut ::std::os::raw::c_int>,
            _callback: Option<&mut cef::ResourceReadCallback>,
        ) -> ::std::os::raw::c_int {
            let Some(bytes_read) = bytes_read else {
                return false as _;
            };
            *bytes_read = 0;
            if data_out.is_null() || bytes_to_read <= 0 {
                return false as _;
            }
            let Ok(mut state) = self.handler.state.lock() else {
                *bytes_read = ERR_FAILED;
                return false as _;
            };
            let Some(resource) = state.as_mut() else {
                return false as _;
            };
            let result = resource.read(bytes_to_read as usize, |chunk| {
                // SAFETY: CEF provides a writable buffer for bytes_to_read.
                // The response bounds the chunk by that size and owns its data.
                unsafe {
                    std::ptr::copy_nonoverlapping(chunk.as_ptr(), data_out, chunk.len());
                }
            });
            *bytes_read = result.map_or(ERR_FAILED, |n| n as i32);
            (*bytes_read > 0) as _
        }

        fn skip(
            &self,
            bytes_to_skip: i64,
            bytes_skipped: Option<&mut i64>,
            _callback: Option<&mut cef::ResourceSkipCallback>,
        ) -> ::std::os::raw::c_int {
            let Some(bytes_skipped) = bytes_skipped else {
                return false as _;
            };
            *bytes_skipped = i64::from(ERR_FAILED);
            let Ok(state) = self.handler.state.lock() else {
                return false as _;
            };
            if state.is_none() || bytes_to_skip <= 0 {
                return false as _;
            }
            // CEF calls Skip(first_byte) before GetResponseHeaders for a
            // Range request. Open already positioned the response at that
            // offset. Advancing the body cursor again truncates a 206, and
            // returning EOF here hides a 416 behind a network error.
            *bytes_skipped = bytes_to_skip;
            true as _
        }

        fn cancel(&self) {
            if let Ok(mut state) = self.handler.state.lock() {
                *state = None;
            }
        }
    }
}

impl GodotResourceHandlerImpl {
    pub fn build(handler: GodotResourceHandler) -> ResourceHandler {
        Self::new(handler)
    }
}

#[derive(Clone)]
pub struct GodotSchemeHandler {
    scheme: GodotScheme,
}

impl GodotSchemeHandler {
    pub fn new(scheme: GodotScheme) -> Self {
        Self { scheme }
    }
}

wrap_scheme_handler_factory! {
    pub struct GodotSchemeHandlerFactory {
        handler: GodotSchemeHandler,
    }

    impl SchemeHandlerFactory {
        fn create(
            &self,
            _browser: Option<&mut cef::Browser>,
            _frame: Option<&mut cef::Frame>,
            _scheme_name: Option<&cef::CefString>,
            _request: Option<&mut cef::Request>,
        ) -> Option<ResourceHandler> {
            Some(GodotResourceHandlerImpl::build(GodotResourceHandler::new(self.handler.scheme)))
        }
    }
}

impl GodotSchemeHandlerFactory {
    pub fn build(handler: GodotSchemeHandler) -> SchemeHandlerFactory {
        Self::new(handler)
    }
}

fn register_scheme_handler_on_context(context: &mut cef::RequestContext, scheme: GodotScheme) {
    use cef::ImplRequestContext;
    let mut factory = GodotSchemeHandlerFactory::build(GodotSchemeHandler::new(scheme));
    context.register_scheme_handler_factory(
        Some(&scheme.name().into()),
        Some(&"".into()),
        Some(&mut factory),
    );
}

pub fn register_res_scheme_handler_on_context(context: &mut cef::RequestContext) {
    register_scheme_handler_on_context(context, GodotScheme::Res);
}

pub fn register_user_scheme_handler_on_context(context: &mut cef::RequestContext) {
    register_scheme_handler_on_context(context, GodotScheme::User);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_res_url() {
        assert_eq!(
            parse_godot_url("res://ui/index.html", GodotScheme::Res),
            Some("res://ui/index.html".to_string())
        );
        assert_eq!(
            parse_godot_url("res://folder/", GodotScheme::Res),
            Some("res://folder/index.html".to_string())
        );
        assert_eq!(
            parse_godot_url("res://folder", GodotScheme::Res),
            Some("res://folder/index.html".to_string())
        );
        assert_eq!(
            parse_godot_url("ui/style.css", GodotScheme::Res),
            Some("res://ui/style.css".to_string())
        );
    }

    #[test]
    fn test_parse_url_strips_query_params() {
        assert_eq!(
            parse_godot_url("res://file.html?v=1", GodotScheme::Res),
            Some("res://file.html".to_string())
        );
        assert_eq!(
            parse_godot_url("res://ui/script.js?cache=false&v=2", GodotScheme::Res),
            Some("res://ui/script.js".to_string())
        );
        assert_eq!(
            parse_godot_url("user://data.json?timestamp=12345", GodotScheme::User),
            Some("user://data.json".to_string())
        );
    }

    #[test]
    fn test_parse_url_strips_fragments() {
        assert_eq!(
            parse_godot_url("res://file.html#section", GodotScheme::Res),
            Some("res://file.html".to_string())
        );
        assert_eq!(
            parse_godot_url("res://docs/page.html#heading-1", GodotScheme::Res),
            Some("res://docs/page.html".to_string())
        );
        assert_eq!(
            parse_godot_url("user://readme.html#intro", GodotScheme::User),
            Some("user://readme.html".to_string())
        );
    }

    #[test]
    fn test_parse_url_strips_query_and_fragment() {
        assert_eq!(
            parse_godot_url("res://file.html?v=1#section", GodotScheme::Res),
            Some("res://file.html".to_string())
        );
        assert_eq!(
            parse_godot_url("res://app.js?debug=true#line-50", GodotScheme::Res),
            Some("res://app.js".to_string())
        );
    }

    #[test]
    fn test_parse_user_url() {
        assert_eq!(
            parse_godot_url("user://data/index.html", GodotScheme::User),
            Some("user://data/index.html".to_string())
        );
        assert_eq!(
            parse_godot_url("user://folder/", GodotScheme::User),
            Some("user://folder/index.html".to_string())
        );
        assert_eq!(
            parse_godot_url("user://folder", GodotScheme::User),
            Some("user://folder/index.html".to_string())
        );
        assert_eq!(
            parse_godot_url("data/style.css", GodotScheme::User),
            Some("user://data/style.css".to_string())
        );
    }

    #[test]
    fn test_rejects_path_traversal() {
        // Basic traversal attempts
        assert_eq!(
            parse_godot_url("res://../etc/passwd", GodotScheme::Res),
            None
        );
        assert_eq!(
            parse_godot_url("res://../../etc/passwd", GodotScheme::Res),
            None
        );
        assert_eq!(
            parse_godot_url("res://folder/../../../etc/passwd", GodotScheme::Res),
            None
        );
        assert_eq!(
            parse_godot_url("user://../sensitive", GodotScheme::User),
            None
        );

        // Traversal in middle of path
        assert_eq!(
            parse_godot_url("res://a/b/../../../c", GodotScheme::Res),
            None
        );

        // Traversal at end
        assert_eq!(parse_godot_url("res://folder/..", GodotScheme::Res), None);

        // URL-encoded traversal attempts
        assert_eq!(
            parse_godot_url("res://%2e%2e/etc/passwd", GodotScheme::Res),
            None
        );
        assert_eq!(
            parse_godot_url("res://%2E%2E/etc/passwd", GodotScheme::Res),
            None
        );
        assert_eq!(
            parse_godot_url("res://folder%2f..%2f../etc", GodotScheme::Res),
            None
        );

        // Backslash-based traversal (Windows-style)
        assert_eq!(
            parse_godot_url("res://..\\etc\\passwd", GodotScheme::Res),
            None
        );
        assert_eq!(
            parse_godot_url("res://folder\\..\\..\\etc", GodotScheme::Res),
            None
        );
        assert_eq!(
            parse_godot_url("res://a\\b\\..\\..\\..\\c", GodotScheme::Res),
            None
        );

        // URL-encoded backslash traversal (%5c = backslash)
        assert_eq!(
            parse_godot_url("res://..%5cetc%5cpasswd", GodotScheme::Res),
            None
        );
        assert_eq!(
            parse_godot_url("res://..%5Cetc%5Cpasswd", GodotScheme::Res),
            None
        );
    }

    #[test]
    fn test_rejects_null_bytes() {
        // URL-encoded null byte (%00)
        assert_eq!(
            parse_godot_url("res://file%00.html", GodotScheme::Res),
            None
        );
        assert_eq!(
            parse_godot_url("res://folder%00/file.txt", GodotScheme::Res),
            None
        );
        assert_eq!(
            parse_godot_url("res://%00file.html", GodotScheme::Res),
            None
        );
        assert_eq!(
            parse_godot_url("user://data%00.json", GodotScheme::User),
            None
        );
    }

    #[test]
    fn test_allows_dots_in_filenames() {
        // Single dots and dots in filenames should be allowed
        assert_eq!(
            parse_godot_url("res://file.name.html", GodotScheme::Res),
            Some("res://file.name.html".to_string())
        );
        assert_eq!(
            parse_godot_url("res://.hidden/file.txt", GodotScheme::Res),
            Some("res://.hidden/file.txt".to_string())
        );
        // URL normalization removes meaningless "." path segments (per RFC 3986)
        // This is correct behavior: "./file.txt" and "file.txt" refer to the same resource
        assert_eq!(
            parse_godot_url("res://folder/./file.txt", GodotScheme::Res),
            Some("res://folder/file.txt".to_string())
        );
    }

    #[test]
    fn test_has_valid_percent_encoding() {
        // Valid encodings
        assert!(has_valid_percent_encoding("hello%20world"));
        assert!(has_valid_percent_encoding("a%20b%20c"));
        assert!(has_valid_percent_encoding("file%20name.txt"));
        assert!(has_valid_percent_encoding("%21%40%23"));
        assert!(has_valid_percent_encoding("%2F%2f")); // Mixed case hex
        assert!(has_valid_percent_encoding("plain.txt")); // No encoding
        assert!(has_valid_percent_encoding("")); // Empty string

        // Invalid: incomplete sequence
        assert!(!has_valid_percent_encoding("test%2"));
        assert!(!has_valid_percent_encoding("test%"));
        assert!(!has_valid_percent_encoding("%"));
        assert!(!has_valid_percent_encoding("abc%"));
        assert!(!has_valid_percent_encoding("abc%1"));

        // Invalid: non-hex characters
        assert!(!has_valid_percent_encoding("test%GG"));
        assert!(!has_valid_percent_encoding("test%ZZ"));
        assert!(!has_valid_percent_encoding("%XX"));
    }

    #[test]
    fn test_parse_url_decodes_percent_encoding() {
        // Space in filename
        assert_eq!(
            parse_godot_url("res://my%20file.html", GodotScheme::Res),
            Some("res://my file.html".to_string())
        );

        // Space in directory name
        assert_eq!(
            parse_godot_url("res://my%20folder/index.html", GodotScheme::Res),
            Some("res://my folder/index.html".to_string())
        );

        // Multiple spaces
        assert_eq!(
            parse_godot_url(
                "res://path%20with%20spaces/file%20name.txt",
                GodotScheme::Res
            ),
            Some("res://path with spaces/file name.txt".to_string())
        );

        // Special characters
        assert_eq!(
            parse_godot_url("res://file%5B1%5D.txt", GodotScheme::Res),
            Some("res://file[1].txt".to_string())
        );

        // User scheme with encoding
        assert_eq!(
            parse_godot_url("user://my%20data.json", GodotScheme::User),
            Some("user://my data.json".to_string())
        );

        // Combined with query params (query stripped, path decoded)
        assert_eq!(
            parse_godot_url("res://my%20file.html?v=1", GodotScheme::Res),
            Some("res://my file.html".to_string())
        );
    }

    #[test]
    fn test_rejects_invalid_percent_encoding() {
        // Incomplete encoding
        assert_eq!(parse_godot_url("res://file%2", GodotScheme::Res), None);
        assert_eq!(parse_godot_url("res://file%", GodotScheme::Res), None);

        // Invalid hex characters
        assert_eq!(parse_godot_url("res://file%GG.txt", GodotScheme::Res), None);
    }
}
