import gzip
import httpx
import pytest


def test_url_sanitized() -> None:
    url = httpx.URL(
        "https://alice:s3cr3t@api.example.com:8443/v1/items?token=abc&API_KEY=xyz&page=2&Password=pw&access_token=tok&tag=a&tag=b#sec"
    )
    clean = url.sanitized()
    assert isinstance(clean, httpx.URL)
    assert clean.username == ""
    assert clean.password == ""
    assert clean.scheme == "https"
    assert clean.host == "api.example.com"
    assert clean.port == 8443
    assert clean.path == "/v1/items"
    assert clean.fragment == "sec"
    assert clean.params["page"] == "2"
    assert clean.params.get_list("tag") == ["a", "b"]
    for secret_key in ("token", "api_key", "API_KEY", "access_token", "password", "Password"):
        assert secret_key not in clean.params
    assert "s3cr3t" not in str(clean)
    assert "alice" not in str(clean)


def test_url_is_same_origin() -> None:
    u1 = httpx.URL("https://Example.COM:443/a/b?x=1")
    assert u1.is_same_origin("https://example.com/other") is True
    assert u1.is_same_origin(httpx.URL("https://example.com:443/z")) is True
    assert u1.is_same_origin("http://example.com/a") is False
    assert u1.is_same_origin("https://example.com:8443/a") is False
    assert u1.is_same_origin("https://sub.example.com/a") is False

    u_http = httpx.URL("http://example.com:80/foo")
    assert u_http.is_same_origin("http://example.com/bar") is True
    assert u_http.is_same_origin("http://example.com:8080/bar") is False

    # Missing scheme or host -> False
    assert u1.is_same_origin("/relative/path") is False
    assert httpx.URL("/relative").is_same_origin("https://example.com/a") is False
    assert httpx.URL("/a").is_same_origin("/b") is False
    assert httpx.URL("https://example.com").is_same_origin("mailto:user@example.com") is False


def test_x_gzip_decoding_and_corrupted_stream_decoding_error() -> None:
    payload = b"hello ambervein x-gzip stream!" * 10
    compressed = gzip.compress(payload)
    req = httpx.Request("GET", "https://example.com/xgzip")

    res = httpx.Response(
        200,
        headers={"Content-Encoding": "x-gzip"},
        content=compressed,
        request=req,
    )
    assert res.read() == payload
    assert res.text == payload.decode("utf-8")

    # Streaming iter_bytes with x-gzip
    def handler(request: httpx.Request) -> httpx.Response:
        return httpx.Response(
            200,
            headers={"Content-Encoding": "x-gzip"},
            content=compressed,
            request=request,
        )

    with httpx.Client(transport=httpx.MockTransport(handler)) as client:
        with client.stream("GET", "https://example.com/stream") as stream_res:
            chunks = b"".join(stream_res.iter_bytes())
            assert chunks == payload

    # Corrupted streams for gzip, x-gzip, deflate must raise httpx.DecodingError with request context
    for enc in ("gzip", "x-gzip", "deflate"):
        bad_req = httpx.Request("GET", f"https://example.com/bad-{enc}")

        def bad_handler(request: httpx.Request, encoding: str = enc) -> httpx.Response:
            return httpx.Response(
                200,
                headers={"Content-Encoding": encoding},
                content=b"\xff\x00\xfe\x01not-valid-compressed-bytes",
                request=request,
            )

        with httpx.Client(transport=httpx.MockTransport(bad_handler)) as client:
            with pytest.raises(httpx.DecodingError) as exc_info:
                client.get(bad_req.url)
            assert exc_info.value.request is not None
            assert str(exc_info.value.request.url) == str(bad_req.url)
