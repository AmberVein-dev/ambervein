import { describe, expect, it } from 'vitest'
import { Hono } from './hono'
import { UnsupportedPathError } from './router'
import { RegExpRouter } from './router/reg-exp-router'
import { SmartRouter } from './router/smart-router'
import { TrieRouter } from './router/trie-router'
import { hasProtoParam } from './router/utils'
import { getNormalizedPath } from './utils/url'

describe('Golden HONO_T2: getNormalizedPath & Router Prototype-Pollution Guard', () => {
  it('collapses consecutive slashes and strips query/hash', () => {
    expect(getNormalizedPath(new Request('http://localhost/api///users//profile'))).toBe(
      '/api/users/profile'
    )
    expect(getNormalizedPath(new Request('http://localhost///'))).toBe('/')
    expect(getNormalizedPath(new Request('http://localhost/'))).toBe('/')
    expect(getNormalizedPath(new Request('http://localhost/a//b?x=1&y=2#frag'))).toBe('/a/b')
  })

  it('decodes valid UTF-8 percent-encoding while preserving %2F/%2f, %25, and invalid %ZZ', () => {
    expect(getNormalizedPath(new Request('http://localhost/caf%C3%A9//menu'))).toBe('/café/menu')
    expect(getNormalizedPath(new Request('http://localhost/items//a%2Fb'))).toBe('/items/a%2Fb')
    expect(getNormalizedPath(new Request('http://localhost/items//a%2fb'))).toBe('/items/a%2fb')
    expect(getNormalizedPath(new Request('http://localhost/bad//%ZZ/ok'))).toBe('/bad/%ZZ/ok')
    expect(getNormalizedPath(new Request('http://localhost/pct//100%25//done'))).toBe(
      '/pct/100%25/done'
    )
  })

  it('integrates cleanly with new Hono({ getPath: getNormalizedPath })', async () => {
    const app = new Hono({ getPath: getNormalizedPath })
    app.get('/users/:id', (c) => c.text(c.req.param('id')))

    const res1 = await app.request('http://localhost//users///42?foo=bar')
    expect(res1.status).toBe(200)
    expect(await res1.text()).toBe('42')

    const res2 = await app.request('http://localhost/users//a%2Fb')
    expect(res2.status).toBe(200)
    // Routing matched single segment because %2F was preserved; c.req.param() then decodes %2F -> /
    expect(await res2.text()).toBe('a/b')
  })

  it('rejects __proto__, constructor, and prototype route params with UnsupportedPathError', () => {
    expect(hasProtoParam('/:__proto__')).toBe(true)
    expect(hasProtoParam('/users/:constructor')).toBe(true)
    expect(hasProtoParam('/users/:prototype')).toBe(true)
    expect(hasProtoParam('/users/:constructor?')).toBe(true)
    expect(hasProtoParam('/users/:prototype/edit')).toBe(true)
    expect(hasProtoParam('/users/:constructorId')).toBe(false)

    for (const badPath of ['/:__proto__', '/:constructor', '/:prototype', '/a/:constructor?']) {
      const trie = new TrieRouter<string>()
      expect(() => trie.add('GET', badPath, 'x')).toThrow(UnsupportedPathError)

      const smart = new SmartRouter<string>({
        routers: [new RegExpRouter(), new TrieRouter()],
      })
      expect(() => {
        smart.add('GET', badPath, 'x')
        smart.match('GET', '/test')
      }).toThrow(UnsupportedPathError)
    }
  })

  it('preserves SmartRouter fallback from RegExpRouter to TrieRouter for valid complex routes', () => {
    const smart = new SmartRouter<string>({
      routers: [new RegExpRouter(), new TrieRouter()],
    })
    // Pattern that triggers RegExpRouter -> TrieRouter fallback (ambiguous named params)
    smart.add('GET', '/:a/foo', 'a-foo')
    smart.add('GET', '/:b/bar', 'b-bar')
    smart.add('GET', '/users/:id', 'user')

    const m1 = smart.match('GET', '/123/foo')
    expect(m1[0].length).toBeGreaterThan(0)
    expect(m1[0][0][0]).toBe('a-foo')

    const m2 = smart.match('GET', '/456/bar')
    expect(m2[0].length).toBeGreaterThan(0)
    expect(m2[0][0][0]).toBe('b-bar')
  })
})
