# SPDX-License-Identifier: GPL-2.0-or-later
"""The admin page in a real browser (Chromium, in the separate image a8-build-browser): every page at phone and desktop size,
set-up and login by typing, script errors, simple accessibility checks, and the WireGuard QR code read by zbar."""
import sys; sys.path.insert(0, '/w/src/userspace/test')
from scene import *
import base64, websocket, urllib.request
OUT = B + '/lab/ui'; os.makedirs(OUT, exist_ok=True); [os.unlink(f'{OUT}/{f}') for f in os.listdir(OUT)]
s = scene(setup=False, cmd='mac80211_hwsim.radios=2')
br = subprocess.Popen(['chromium', '--headless=new', '--no-sandbox', '--disable-gpu', '--disable-dev-shm-usage', '--remote-debugging-port=9222', '--remote-allow-origins=*', '--user-data-dir=/tmp/ch', '--host-resolver-rules=MAP 192.168.77.1:80 127.0.0.1:8080', 'about:blank'], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
tab = until(lambda: [t for t in json.load(urllib.request.urlopen('http://127.0.0.1:9222/json')) if t['type'] == 'page'][0], 40); ws = websocket.create_connection(tab['webSocketDebuggerUrl'], timeout=40); N = [0]; errs = []
def cdp(m, **p):
    N[0] += 1; ws.send(json.dumps({'id': N[0], 'method': m, 'params': p}))
    while True:
        d = json.loads(ws.recv())
        if d.get('method') == 'Runtime.exceptionThrown': errs.append(d['params']['exceptionDetails'].get('exception', {}).get('description') or str(d))
        if d.get('method') == 'Log.entryAdded' and d['params']['entry']['level'] == 'error': errs.append(d['params']['entry']['text'] + ' ' + d['params']['entry'].get('url', ''))
        if d.get('id') == N[0]: return d.get('result', d)
def js(e):
    r = cdp('Runtime.evaluate', expression=e, awaitPromise=True, returnByValue=True, userGesture=True)
    if 'exceptionDetails' in r: raise RuntimeError(r['exceptionDetails'])
    return r['result'].get('value')
def shot(n, full=True):
    h = js('document.documentElement.scrollHeight'); cdp('Emulation.setDeviceMetricsOverride', width=SZ[0], height=max(SZ[1], h if full else 0), deviceScaleFactor=1, mobile=SZ[0] < 600); time.sleep(.3)
    open(f'{OUT}/{n}.png', 'wb').write(base64.b64decode(cdp('Page.captureScreenshot', format='png')['data'])); cdp('Emulation.setDeviceMetricsOverride', width=SZ[0], height=SZ[1], deviceScaleFactor=1, mobile=SZ[0] < 600)
A11Y = '''(()=>{const bad=[];const vis=e=>e.offsetParent!==null;const lum=c=>{const v=c.map(x=>{x/=255;return x<=.03928?x/12.92:((x+.055)/1.055)**2.4});return .2126*v[0]+.7152*v[1]+.0722*v[2]};
const rgb=s=>(s.match(/[\\d.]+/g)||[]).map(Number);const bg=e=>{for(;e;e=e.parentElement){const c=rgb(getComputedStyle(e).backgroundColor);if(c.length==3||c[3]>.99)return c.slice(0,3)}return [255,255,255]};
for(const e of document.querySelectorAll('input,select,textarea,button,a')){if(!vis(e))continue;const n=e.getAttribute('aria-label')||e.labels&&e.labels.length&&[...e.labels].map(l=>l.innerText).join('')||e.innerText||e.title;if(!n||!n.trim())bad.push('no name: '+e.outerHTML.slice(0,90));const r=e.getBoundingClientRect();if(e.tagName!='A'&&e.type!='checkbox'&&r.height<24)bad.push('small: '+e.outerHTML.slice(0,60)+r.height)}
for(const e of document.querySelectorAll('body *')){if(!vis(e)||![...e.childNodes].some(n=>n.nodeType==3&&n.data.trim()))continue;const c=getComputedStyle(e);if(e.disabled)continue;const a=lum(rgb(c.color).slice(0,3)),b=lum(bg(e));const k=(Math.max(a,b)+.05)/(Math.min(a,b)+.05);if(k<4.5)bad.push('contrast '+k.toFixed(2)+': '+e.innerText.slice(0,40))}
if(document.documentElement.scrollWidth>innerWidth+1)bad.push('sideways scroll '+document.documentElement.scrollWidth+'>'+innerWidth);if(!document.querySelector('h1'))bad.push('no h1');if(!document.documentElement.lang)bad.push('no lang');const ids=[...document.querySelectorAll('[id]')].map(e=>e.id);if(new Set(ids).size!=ids.length)bad.push('double id');return bad})()'''
def fill(o): js('(()=>{const o=' + json.dumps(o) + ";for(const k in o){const e=document.querySelector(`[name=\"${k}\"]`);if(!e)throw Error('no field '+k);if(e.type=='checkbox')e.checked=o[k];else e.value=o[k];e.dispatchEvent(new Event('input',{bubbles:true}));e.dispatchEvent(new Event('change',{bubbles:true}))}})()")
def click(t): js(f"(()=>{{const b=[...document.querySelectorAll('button')].filter(b=>b.offsetParent!==null&&b.innerText.trim()=={json.dumps(t)})[0];if(!b)throw Error('no button {t}: '+[...document.querySelectorAll('button')].map(b=>b.innerText));b.click()}})()")
text = lambda: js("document.body.innerText")
for d in ('Page', 'Runtime', 'Log'): cdp(d + '.enable')
SZ = (390, 844); cdp('Emulation.setDeviceMetricsOverride', width=390, height=844, deviceScaleFactor=1, mobile=True)
cdp('Page.navigate', url='http://192.168.77.1/'); until(lambda: js("!!document.querySelector('form')"), 30); shot('01-setup-phone'); print(text()[:900]); check('set-up page: accessibility basics', not (b := js(A11Y)), b)

fill({'password': PW, 'again': PW + 'x', 'ssid': 'Haus', 'key': KEY}); click('Finish'); time.sleep(.5); check('typing error is explained', 'not the same' in text())
fill({'again': PW}); click('Finish'); check('set-up by typing', until(lambda: 'Welcome' not in text() and js("!document.getElementById('nav').hidden"), 40), text()[:300]); lease(s.c); time.sleep(6)
for k in range(3): w = Web(); w('login', {'password': PW}); break
w('set', {'guest.on': '1', 'guest.ssid': 'Gast', 'guest.key': 'gast zugang 1', 'fwd.0': '1|Web server|tcp|8000|192.168.77.205|80', 'wg.on': '1', 'dns.block': '1', 'dns.list.0': 'https://lists.example/ads.txt', 'vpn.on': '0'}); time.sleep(5)
for size, SZ in (('phone', (390, 844)), ('desktop', (1200, 800)), ('narrow', (320, 640))):
    cdp('Emulation.setDeviceMetricsOverride', width=SZ[0], height=SZ[1], deviceScaleFactor=1, mobile=SZ[0] < 600)
    for scheme in (('light', 'dark') if size != 'narrow' else ('light',)):
        cdp('Emulation.setEmulatedMedia', features=[{'name': 'prefers-color-scheme', 'value': scheme}]); cdp('Page.navigate', url='http://192.168.77.1/'); until(lambda: js("!document.getElementById('nav').hidden && document.querySelector('h1')!=null"), 20)
        for p in ('home', 'net', 'wifi', 'dev', 'dns', 'vpn', 'fw', 'sys'):
            js(f"location.hash='{p}'"); time.sleep(.9); js("document.querySelectorAll('details').forEach(d=>d.open=true)")
            if size != 'narrow': shot(f'{p}-{size}-{scheme}')
            b = js(A11Y); check(f'{p} {size} {scheme}', not b, b)
cdp('Emulation.setEmulatedMedia', features=[]); SZ = (390, 844); cdp('Emulation.setDeviceMetricsOverride', width=390, height=844, deviceScaleFactor=1, mobile=True)
# internet over another Wi-Fi network: the form appears, is usable, and tells the truth afterwards
js("location.hash='net'"); time.sleep(1); check('no Wi-Fi source fields while the cable is chosen', js("document.querySelector('[name=\"uplink.ssid\"]').offsetParent===null")); fill({'uplink.on': '1'}); time.sleep(.3); js("document.querySelectorAll('details').forEach(d=>d.open=true)"); check('source form appears', js("document.querySelector('[name=\"uplink.ssid\"]').offsetParent!==null")); b = js(A11Y); check('source form: accessibility basics', not b, b); shot('net-uplink-phone')
SAVE = "(()=>{const f=document.querySelector('[name=\"uplink.ssid\"]').closest('form');f.requestSubmit()})()"
js(SAVE); time.sleep(1.5); check('name and password missing: explained', 'needs the name and the password' in text(), text()[:400])
fill({'uplink.ssid': 'Nachbar <b>&', 'uplink.key': 'uplink secret 9'}); js(SAVE); check('saved', until(lambda: 'The connection is being set up' in text(), 15), text()[:400]); js("location.hash='home'"); check('home page: source, name and reason', until(lambda: 'Nachbar <b>&' in text() and 'Not connected' in text() and 'brings the internet, no network of its own' in text(), 40), text()[:600]); b = js(A11Y); check('home page with Wi-Fi source', not b, b); shot('home-uplink-phone')
js("location.hash='net'"); time.sleep(1.2); check('its password is never shown again', 'uplink secret 9' not in js("document.documentElement.outerHTML+[...document.querySelectorAll('input')].map(e=>e.value).join()"))
w('set', {'uplink.on': '0'}); js("location.hash='home'"); check('back to the cable', until(lambda: 'Nachbar' not in text() and js("document.querySelector('.big.good')!==null"), 60), text()[:300])
s.I.mute = True; s.dot.drop() if hasattr(s, 'dot') else None; s.v.sh('ip addr del 9.9.9.9/32 dev lo; ip addr del 149.112.112.112/32 dev lo'); check('no internet behind the connection: the page says so', until(lambda: 'nothing on the internet answers' in text(), 170), text()[:300])
s.v.sh('ip addr add 9.9.9.9/32 dev lo; ip addr add 149.112.112.112/32 dev lo'); s.I.mute = False; check('and when it is back', until(lambda: 'nothing on the internet' not in text() and js("document.querySelector('.big.good')!==null"), 90), text()[:300])
js("location.hash='vpn'"); time.sleep(1); fill({'name': 'Phone of Ä. "x"'}); click('Add'); check('QR code appears', until(lambda: js("!!document.querySelector('svg.qr')"), 10)); time.sleep(.5); shot('qr-phone')
conf = js("[...document.querySelectorAll('pre')].map(p=>p.textContent).filter(t=>t.includes('PrivateKey'))[0]"); z = subprocess.run(['zbarimg', '-q', '--raw', OUT + '/qr-phone.png'], capture_output=True, text=True).stdout
check('QR code read by an independent decoder gives the exact configuration', z.strip() == conf.strip() and 'PrivateKey' in z, (z[:80], conf[:80])); print('QR text length', len(conf))
os.unlink(OUT + '/qr-phone.png')
js("location.hash='wifi'"); time.sleep(1); ch = js("[...document.querySelector('[name=\"wifi.chan5\"]').options].map(o=>o.value).join(' ')"); check('5 GHz list has only allowed channels', ch == '0 36 40 44 48 149 153 157 161 165', ch)
js("location.hash='sys'"); time.sleep(1); click('Upload and check'); time.sleep(.5); check('update without a file is explained', 'Choose a file first' in text())
click('Log out'); check('log out', until(lambda: 'Log in' in text(), 10)); check('nothing private left on the page', KEY not in js('document.documentElement.outerHTML')); fill({'password': 'wrong wrong wrong'}); click('Log in'); time.sleep(3); check('wrong password is explained', 'wrong password' in text().lower(), text()); shot('login-phone')
check('no script errors', not [e for e in errs if '400' not in e and '401' not in e], errs[:5])
r = s.r; print(r.sh('free'))
print(f'{sum(x[1] for x in res)} of {len(res)} passed; failed: {[n for n, ok in res if not ok]}')
# without a radio driver the page must say so
r.stop(); s.c.stop()
