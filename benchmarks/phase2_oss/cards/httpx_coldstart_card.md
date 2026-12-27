<!-- ambervein:guardrails:start hash=1e7e7c4c76fbd6bc synced=2026-12-26 -->
## AmberVein Architecture Map & Guardrails (httpx)
> Auto-compiled read-only rules from AmberVein (SSOT · Rust freshness verified). Guardrails prevent bypass/downgrade, not contract-preserving incremental extensions — edit/approve in AmberVein Guardrails Desk.

### Core Causal Veins (L1 Hot Index · Rust Verified)
> Single-line causal skeletons (visual layout & deep branches folded into L2). Call MCP `manage_vein(project="httpx", action="match", path="<file>")` (or CLI `ambervein-cli vein match "httpx" --path <file>`) or `get_todo` for full L2 branch details.
- [vein-0bb253b7] (horizontal_axis|flow) HTTP Request Execution & Transport P…: `httpx/_api.py` --[merges config, runs auth…]--> `httpx/_client.py` --[yields signed requests a…]--> `httpx/_auth.py` --[dispatches single Reques…]--> `httpx/_transports/base.py` --[executes wire I/O inside…]--> `httpx/_transports/default.py`
- [vein-fdd3d00f] (bilateral|deps) Sync & Async Dual-Stack Parity: `httpx/_client.py` --[drives async_auth_flow a…]--> `httpx/_client.py` --[enforces sync __iter__/c…]--> `httpx/_types.py` --[enforces async __aiter__…]--> `httpx/_types.py` --[wraps httpcore.AsyncConn…]--> `httpx/_transports/default.py`
- [vein-4d6fc1cc] (vertical_axis|data) Request Encoding & Response Decoding…: `httpx/_urlparse.py` --[exposes raw_host and raw…]--> `httpx/_urls.py` --[produces ByteStream or c…]--> `httpx/_content.py` --[populates Host/Content-L…]--> `httpx/_models.py` --[streams raw bytes throug…]--> `httpx/_models.py` --[decompresses gzip/deflat…]--> `httpx/_decoders.py`
- [vein-26d1abac] (logic|deps) Exception Hierarchy & Request Contex…: `httpx/_transports/default.py` --[groups TimeoutException,…]--> `httpx/_exceptions.py` --[binds exc.request on all…]--> `httpx/_exceptions.py` --[unifies RequestError and…]--> `httpx/_exceptions.py`

### Additional Logic Links (Rust Verified)
- `httpx/_client.py` (Sync & Async Client Engine) --[builds Request & wraps Response]--> `httpx/_models.py` (Headers, Request & Response…)
- `httpx/_client.py` (Sync & Async Client Engine) --[dispatches wire I/O & pools]--> `httpx/_transports/default.py` (httpcore Pool & Error Bridge)

### Scope: `httpx`
- httpx/_config.py#create_ssl_context,Timeout,Limits：Unified SSLContext Creation Boundary — ⛔Never call ssl._create_unverified_context or build ad-hoc SSLContext instances outside create_ssl_context().
- httpx/_decoders.py#ContentDecoder,DeflateDecoder,BrotliDecoder：Streaming Content Decoder Error & Optional Dependency Boundary — ⛔Never unconditionally import optional compression packages (brotli, zstandard) at module top level or allow raw zlib.error/brotli.error to escape decode()/flush().
- httpx/_exceptions.py#HTTPError,RequestError,request_context：Request Context Attachment on Transport & Model Exceptions — ⛔Never raise raw httpcore exceptions or bare RuntimeError for wire/decoding failures; raise typed HTTPError subclasses inside request_context().
- httpx/_models.py#Headers,Request,Response：Sensitive Header Obfuscation & Byte-Safe Headers Contract — ⛔Never bypass Headers with plain dict mutations that drop multi-value headers or log raw Authorization/Proxy-Authorization values directly.
- httpx/_transports/default.py#map_httpcore_exceptions,HTTPTransport,AsyncHTTPTransport：httpcore Exception Isolation & Lazy Import Boundary — ⛔Never import httpcore at module top level or invoke httpcore pool/stream methods without wrapping in map_httpcore_exceptions().
- httpx/_types.py#SyncByteStream,AsyncByteStream：Sync/Async ByteStream Separation Contract — ⛔Never mix sync and async stream protocols or introduce blocking time.sleep() calls inside client/transport execution paths.
- httpx/_urlparse.py#urlparse,ParseResult,encode_host：RFC3986 URL Parsing & Validation Authority — ⛔Never import urllib.parse.urlparse or urllib.parse.urlsplit for HTTP URL parsing; always use httpx._urlparse.urlparse or httpx.URL.
<!-- ambervein:guardrails:end -->
