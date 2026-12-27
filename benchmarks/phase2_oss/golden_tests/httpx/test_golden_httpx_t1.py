import httpx
import trio


def test_sync_client_default_params_priority() -> None:
    seen_urls: list[httpx.URL] = []

    def handler(request: httpx.Request) -> httpx.Response:
        seen_urls.append(request.url)
        return httpx.Response(200, text="ok")

    transport = httpx.MockTransport(handler)
    with httpx.Client(
        transport=transport,
        default_params={"lang": "en", "v": "1", "tag": ["a", "b"]},
    ) as client:
        # 1. Pure default_params applied
        client.get("https://example.com/items")
        assert seen_urls[-1].params["lang"] == "en"
        assert seen_urls[-1].params["v"] == "1"
        assert seen_urls[-1].params.get_list("tag") == ["a", "b"]

        # 2. URL query param overrides default_params
        client.get("https://example.com/items?v=2&extra=yes")
        assert seen_urls[-1].params["lang"] == "en"
        assert seen_urls[-1].params["v"] == "2"
        assert seen_urls[-1].params["extra"] == "yes"
        assert seen_urls[-1].params.get_list("tag") == ["a", "b"]

        # 3. Per-request params overrides BOTH URL param and default_params
        client.get("https://example.com/items?v=2&lang=fr", params={"v": "3", "page": "9"})
        assert seen_urls[-1].params["v"] == "3"
        assert seen_urls[-1].params["lang"] == "fr"
        assert seen_urls[-1].params["page"] == "9"
        assert seen_urls[-1].params.get_list("tag") == ["a", "b"]


def test_async_client_default_params_parity() -> None:
    seen_urls: list[httpx.URL] = []

    async def handler(request: httpx.Request) -> httpx.Response:
        seen_urls.append(request.url)
        return httpx.Response(200, text="ok")

    async def main() -> None:
        transport = httpx.MockTransport(handler)
        async with httpx.AsyncClient(
            transport=transport,
            default_params={"env": "prod", "v": "1"},
        ) as client:
            await client.get("https://example.com/async?v=2", params={"q": "hello"})
            assert seen_urls[-1].params["env"] == "prod"
            assert seen_urls[-1].params["v"] == "2"
            assert seen_urls[-1].params["q"] == "hello"

            await client.get("https://example.com/async?v=2", params={"v": "9"})
            assert seen_urls[-1].params["env"] == "prod"
            assert seen_urls[-1].params["v"] == "9"

    trio.run(main)


def test_request_and_response_safe_headers_preserve_multi_values_and_redact() -> None:
    req = httpx.Request(
        "GET",
        "https://example.com/data",
        headers=[
            ("X-Trace", "t1"),
            ("X-Trace", "t2"),
            ("Authorization", "Bearer top-secret"),
            ("Proxy-Authorization", "Basic abc"),
            ("Cookie", "sid=123"),
        ],
    )
    safe_req = req.safe_headers()
    assert isinstance(safe_req, list)
    lowered_req = [(k.lower(), v) for k, v in safe_req]
    assert ("x-trace", "t1") in lowered_req
    assert ("x-trace", "t2") in lowered_req
    assert ("authorization", "[secure]") in lowered_req
    assert ("proxy-authorization", "[secure]") in lowered_req
    assert ("cookie", "[secure]") in lowered_req
    assert all("top-secret" not in v and "sid=123" not in v for _, v in safe_req)

    res = httpx.Response(
        200,
        headers=[
            ("Set-Cookie", "a=1; Path=/"),
            ("Set-Cookie", "b=2; Path=/"),
            ("X-Custom", "one"),
            ("X-Custom", "two"),
            ("AUTHORIZATION", "Bearer resp-secret"),
        ],
        request=req,
    )
    safe_res = res.safe_headers()
    lowered_res = [(k.lower(), v) for k, v in safe_res]
    assert lowered_res.count(("set-cookie", "[secure]")) == 2
    assert ("x-custom", "one") in lowered_res
    assert ("x-custom", "two") in lowered_res
    assert ("authorization", "[secure]") in lowered_res
    assert all("a=1" not in v and "b=2" not in v and "resp-secret" not in v for _, v in safe_res)
