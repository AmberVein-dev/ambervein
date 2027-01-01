# httpx Repository Guide (Static AGENTS.md Baseline)

`httpx` is a fully featured synchronous and asynchronous HTTP client library for Python with full type annotations.

## Architecture & Module Map

- `httpx/__init__.py` — Public API re-exports (`Client`, `AsyncClient`, `Request`, `Response`, `URL`, `Headers`, `QueryParams`, exceptions).
- `httpx/_client.py` — `BaseClient`, `Client` (sync), and `AsyncClient` (async): config defaults, URL/query/header/cookie merging (`_merge_url`, `_merge_headers`, `build_request`), auth flows, redirect handling, and transport dispatch.
- `httpx/_models.py` — `Headers` (case-insensitive multi-value byte-safe mapping), `Request`, `Response` (body reading, streaming, decoder selection), and `Cookies`.
- `httpx/_urls.py` & `httpx/_urlparse.py` — `URL` and `QueryParams` immutable public models plus RFC 3986 parser/normalizer (`urlparse`, `ParseResult`, `encode_host`, default port handling).
- `httpx/_decoders.py` — Streaming response content decoders (`IdentityDecoder`, `DeflateDecoder`, `GZipDecoder`, `BrotliDecoder`, `ZStandardDecoder`, `MultiDecoder`, `SUPPORTED_DECODERS`).
- `httpx/_exceptions.py` — Typed `HTTPError` hierarchy (`RequestError`, `DecodingError`, etc.) and `request_context(request=...)` context manager.
- `httpx/_transports/` — `base.py` and `default.py` (`HTTPTransport`, `AsyncHTTPTransport`, `map_httpcore_exceptions`).
- `httpx/_types.py` — Typing aliases (`QueryParamTypes`, `HeaderTypes`, `URLTypes`, `SyncByteStream`, `AsyncByteStream`).
- `tests/` — Pytest suite (`tests/models/`, `tests/client/`, `tests/test_decoders.py`, etc.).

## Key Engineering Conventions

1. **Sync / Async Parity**: Any client parameter or request-building behavior added to `Client` must also work identically on `AsyncClient` (usually implemented on `BaseClient` where shared).
2. **Immutable URL & Multi-Value Headers/QueryParams**: Preserve multi-value ordering in `Headers` and `QueryParams`; never collapse headers via plain `dict`. Use `httpx._urlparse` / `httpx.URL` rather than stdlib `urllib.parse` for HTTP URL manipulation.
3. **Decoder & Exception Safety**: Keep optional compression imports (`brotli`, `zstandard`) lazy/optional. Wrap stream/zlib decoding errors into `httpx.DecodingError` with the associated `request` context attached (via `request_context` / `Response` read paths).
4. **Type Annotations**: Maintain complete PEP 484 type annotations on all new public parameters and methods.

## Verification Commands

- Targeted pytest: `pytest tests/models/test_url.py tests/models/test_headers.py tests/models/test_queryparams.py tests/test_decoders.py`
- Full client tests: `pytest tests/client/`
