import { describe, expect, it } from 'vitest'
import { Hono } from './hono'
import { HTTPException } from './http-exception'

describe('Golden HONO_T1: defaultHeaders & Context.mergeHeaders', () => {
  it('applies static defaultHeaders on single-handler fast path without overwriting explicit headers', async () => {
    const app = new Hono({
      defaultHeaders: {
        'X-Frame-Options': 'DENY',
        'X-Powered-Custom': 'amber',
      },
    })
    app.get('/fast', (c) => {
      c.header('x-frame-options', 'SAMEORIGIN')
      return c.text('ok')
    })

    const res = await app.request('/fast')
    expect(res.status).toBe(200)
    expect(await res.text()).toBe('ok')
    expect(res.headers.get('X-Frame-Options')).toBe('SAMEORIGIN')
    expect(res.headers.get('X-Powered-Custom')).toBe('amber')
  })

  it('applies factory defaultHeaders across middleware compose, 404, HTTPException, and HEAD', async () => {
    let seq = 0
    const app = new Hono({
      defaultHeaders: () => ({
        'X-Trace-Seq': String(++seq),
        'X-Default': 'yes',
      }),
    })

    app.use('/mid/*', async (c, next) => {
      await next()
      c.header('X-Mw', 'ran')
    })
    app.get('/mid/hello', (c) => c.text('hello'))
    app.get('/boom', () => {
      throw new HTTPException(401, { message: 'Unauthorized' })
    })
    app.get('/head-me', (c) => c.text('secret-body'))

    const rMid = await app.request('/mid/hello')
    expect(rMid.status).toBe(200)
    expect(rMid.headers.get('X-Default')).toBe('yes')
    expect(rMid.headers.get('X-Mw')).toBe('ran')
    expect(rMid.headers.get('X-Trace-Seq')).toBeTruthy()

    const r404 = await app.request('/does-not-exist')
    expect(r404.status).toBe(404)
    expect(r404.headers.get('X-Default')).toBe('yes')

    const rErr = await app.request('/boom')
    expect(rErr.status).toBe(401)
    expect(rErr.headers.get('X-Default')).toBe('yes')

    const rHead = await app.request('/head-me', { method: 'HEAD' })
    expect(rHead.status).toBe(200)
    expect(await rHead.text()).toBe('')
    expect(rHead.headers.get('X-Default')).toBe('yes')
  })

  it('preserves multiple set-cookie headers when combining defaultHeaders and handler cookies', async () => {
    const def = new Headers()
    def.append('Set-Cookie', 'def1=1; Path=/')
    def.append('Set-Cookie', 'def2=2; Path=/')

    const app = new Hono({ defaultHeaders: def })
    app.get('/cookies', (c) => {
      c.header('Set-Cookie', 'app1=a; Path=/', { append: true })
      c.header('Set-Cookie', 'app2=b; Path=/', { append: true })
      return c.text('yum')
    })

    const res = await app.request('/cookies')
    const cookies = res.headers.getSetCookie()
    expect(cookies.length).toBeGreaterThanOrEqual(4)
    expect(cookies.some((v) => v.startsWith('app1=a'))).toBe(true)
    expect(cookies.some((v) => v.startsWith('app2=b'))).toBe(true)
    expect(cookies.some((v) => v.startsWith('def1=1'))).toBe(true)
    expect(cookies.some((v) => v.startsWith('def2=2'))).toBe(true)
  })

  it('Context.mergeHeaders works before finalization and preserves multiple Set-Cookie values', async () => {
    const app = new Hono()
    app.get('/pre', (c) => {
      c.header('Set-Cookie', 'a=1; Path=/', { append: true })
      c.header('X-Keep', 'orig')
      const ext = new Headers()
      ext.append('Set-Cookie', 'b=2; Path=/')
      ext.append('Set-Cookie', 'c=3; Path=/')
      ext.set('X-Merged', 'ok')
      ext.set('X-Keep', 'updated')
      c.mergeHeaders(ext)
      return c.text('done')
    })

    const res = await app.request('/pre')
    expect(await res.text()).toBe('done')
    expect(res.headers.get('X-Merged')).toBe('ok')
    expect(res.headers.get('X-Keep')).toBe('updated')
    const cookies = res.headers.getSetCookie()
    expect(cookies.length).toBe(3)
    expect(cookies.some((v) => v.startsWith('a=1'))).toBe(true)
    expect(cookies.some((v) => v.startsWith('b=2'))).toBe(true)
    expect(cookies.some((v) => v.startsWith('c=3'))).toBe(true)
  })

  it('Context.mergeHeaders works after finalization including immutable Response headers', async () => {
    const app = new Hono()
    app.use('/post/*', async (c, next) => {
      await next()
      const ext = new Headers()
      ext.append('Set-Cookie', 'post1=x; Path=/')
      ext.append('Set-Cookie', 'post2=y; Path=/')
      ext.set('X-After', '1')
      c.mergeHeaders(ext)
    })
    app.get('/post/redir', () => Response.redirect('https://example.com/target', 302))
    app.get('/post/normal', (c) => {
      c.header('Set-Cookie', 'base=0; Path=/', { append: true })
      return c.text('payload')
    })

    const rRedir = await app.request('/post/redir')
    expect(rRedir.status).toBe(302)
    expect(rRedir.headers.get('X-After')).toBe('1')
    expect(rRedir.headers.getSetCookie().length).toBe(2)

    const rNorm = await app.request('/post/normal')
    expect(await rNorm.text()).toBe('payload')
    expect(rNorm.headers.get('X-After')).toBe('1')
    const cookies = rNorm.headers.getSetCookie()
    expect(cookies.length).toBe(3)
    expect(cookies.some((v) => v.startsWith('base=0'))).toBe(true)
    expect(cookies.some((v) => v.startsWith('post1=x'))).toBe(true)
    expect(cookies.some((v) => v.startsWith('post2=y'))).toBe(true)
  })
})
