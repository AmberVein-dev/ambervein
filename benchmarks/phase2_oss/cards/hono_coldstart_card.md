<!-- ambervein:guardrails:start hash=aeb64aef322be514 synced=2026-12-26 -->
## AmberVein Architecture Map & Guardrails (hono)
> Auto-compiled read-only rules from AmberVein (SSOT · Rust freshness verified). Guardrails prevent bypass/downgrade, not contract-preserving incremental extensions — edit/approve in AmberVein Guardrails Desk.

### Core Causal Veins (L1 Hot Index · Rust Verified)
> Single-line causal skeletons (visual layout & deep branches folded into L2). Call MCP `manage_vein(project="hono", action="match", path="<file>")` (or CLI `ambervein-cli vein match "hono" --path <file>`) or `get_todo` for full L2 branch details.
- [vein-74dc295b] (logic|flow) HTTP Request Dispatch & Middleware P…: `src/hono.ts` --[Normalizes path, matches…]--> `src/hono-base.ts` --[Slices pathname with per…]--> `src/utils/url.ts` --[Dispatches matched middl…]--> `src/compose.ts` --[Lazily wraps HonoRequest…]--> `src/context.ts` --[Carries status and Respo…]--> `src/http-exception.ts`
- [vein-7a3f62db] (bilateral|deps) Adaptive Multi-Router Strategy (Smar…: `src/router.ts` --[Buffers routes until fir…]--> `src/router/smart-router/router.ts` --[Compiles Trie into singl…]--> `src/router/reg-exp-router/router.ts` --[Dynamic Trie fallback ro…]--> `src/router/trie-router/router.ts` --[Rejects /:__proto__ prot…]--> `src/router/utils.ts`
- [vein-33d65b41] (horizontal_axis|data) Type-Safe Validation & RPC Client Pi…: `src/validator/validator.ts` --[Caches parsed body in bo…]--> `src/request.ts` --[Accumulates route path,…]--> `src/types.ts` --[Turns Hono AppType Schem…]--> `src/client/client.ts`
- [vein-1b8f3450] (vertical_axis|flow) JSX SSR Escaping & Streaming Renderi…: `src/jsx/constants.ts` --[Builds JSXNode/JSXFuncti…]--> `src/jsx/base.ts` --[Escapes HTML special cha…]--> `src/utils/html.ts` --[Captures render context…]--> `src/jsx/streaming.ts`

### Additional Logic Links (Rust Verified)
- `src/hono-base.ts` (Core Dispatch Engine) --[composes middleware]--> `src/compose.ts` (Onion Middleware Composer)：Multi-handler matches execute through compose() onion pipeline with errorHandler and notFoundHandler.
- `src/hono-base.ts` (Core Dispatch Engine) --[creates & finalizes Context]--> `src/context.ts` (Request/Response Context)：Instantiates per-request Context wrapping raw Request and enforces context.finalized.
- `src/hono-base.ts` (Core Dispatch Engine) --[dispatches match()]--> `src/router/smart-router` (Adaptive Router Selector)：HonoBase.#dispatch delegates route matching to SmartRouter which hot-swaps to RegExpRouter or TrieRouter.
- `src/validator/validator.ts` --[shared Schema RPC contract]--> `src/client/client.ts`：Validator Input/Output types accumulate into Hono Schema consumed by hc() RPC client.

### Scope: `src/compose.ts`
- src/compose.ts#compose,toError：Onion Middleware Composition & Single-next() Invariant — ⛔Never remove the i <= index duplicate-next() guard, never skip restoring context.req.routeIndex in finally, and never swallow errors in empty catch blocks when onError is absent.

### Scope: `src/context.ts`
- src/context.ts#Context,ExecutionContext,TEXT_PLAIN：Context Response Finalization & Multi-Cookie Preservation — ⛔Never overwrite set-cookie headers via .set('set-cookie', ...) (always use getSetCookie() + .append()), never mutate a finalized Response without checking bodyUsed, and keep HonoRequest instantiation lazy.

### Scope: `src/hono-base.ts, src/hono.ts`
- src/hono-base.ts#HonoBase,HonoOptions：HonoBase Web-Standard Dispatch & HEAD Fast-Path Contract — ⛔Never import Node.js-only modules (node:*) or access process.env in core dispatch, never skip res.body?.cancel() on HEAD requests, and never bypass Context finalization checks.

### Scope: `src/http-exception.ts, src/validator/validator.ts, src/middleware`
- src/http-exception.ts#HTTPException：HTTPException Structured Error Response Contract — ⛔Never return raw this.res directly from getResponse() without wrapping in new Response(this.res.body, { status: this.status, headers: this.res.headers }), and never throw raw string literals instead of Error/HTTPException.

### Scope: `src/router.ts, src/router`
- src/router.ts#Router,UnsupportedPathError,MESSAGE_MATCHER_IS_ALREADY_BUILT：Router Contract, Prototype-Pollution Guard & Matcher Freeze — ⛔Never accept /:__proto__ route params without rejecting via hasProtoParam + UnsupportedPathError, never assign __proto__ directly, and never swallow non-UnsupportedPathError exceptions in SmartRouter.

### Scope: `src/utils/html.ts, src/jsx/base.ts`
- src/utils/html.ts#escapeToBuffer,raw,stringBufferToString,resolveCallback：HTML Escaping & XSS-Safe StringBuffer Contract — ⛔Never mark untrusted user input with isEscaped = true or raw() without escaping, never bypass escapeToBuffer for string content, and never use eval() or new Function() in template/JSX rendering.

### Scope: `src/utils/url.ts`
- src/utils/url.ts#getPath,getPathNoStrict,tryDecode,mergePath：URL Path Extraction & Percent-Encoding Security Boundary — ⛔Never allocate new URL(request.url) on the hot path in getPath(), and never replace tryDecode/decodeURIWithPreservedPercent with unguarded decodeURI/decodeURIComponent on untrusted request paths.
<!-- ambervein:guardrails:end -->
