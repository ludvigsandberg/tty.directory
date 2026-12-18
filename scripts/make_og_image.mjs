// Renders the site-wide Open Graph image (D29): static/og.png, 1200×630, in the D47 style
// (dark, the reference look): the mono wordmark, the tagline as a stat-strip label, a
// stat-strip line in fixed text (no live numbers: the image is static) and the ssh chip.
//
//   node scripts/make_og_image.mjs static/og.png
//
// Uses headless Edge/Chrome with the committed fonts inlined, so the image matches the
// site exactly. Re-run after changing the fonts or the header sentence. The output path is
// required: dev tools write only where they're told (or to their own temp dir).
import { spawn } from 'node:child_process';
import { readFileSync, writeFileSync, existsSync, mkdtempSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';

const OUT = process.argv[2];
if (!OUT) {
  console.error('usage: node scripts/make_og_image.mjs <output.png>   (the site image is static/og.png)');
  process.exit(2);
}

const font = (f) => 'data:font/woff2;base64,' + readFileSync(join('static', 'fonts', f)).toString('base64');

const html = `<!doctype html><html><head><meta charset="utf-8"><style>
@font-face { font-family: "IBM Plex Sans"; src: url(${font('IBMPlexSans.woff2')}) format("woff2"); font-weight: 400 600; }
@font-face { font-family: "Geist Mono"; src: url(${font('GeistMono.woff2')}) format("woff2"); font-weight: 400 500; }
html, body { margin: 0; width: 1200px; height: 630px; background: #0b0b0c; }
body { box-sizing: border-box; padding: 88px 96px; display: flex; flex-direction: column;
       font-family: "Geist Mono"; color: #ededee; -webkit-font-smoothing: antialiased; font-variant-ligatures: none; }
.word { font-weight: 500; font-size: 72px; line-height: 1; letter-spacing: -0.01em; }
.lbl { margin-top: 28px; color: #7d8189; font-size: 22px; letter-spacing: 0.08em; text-transform: uppercase; }
.strip { margin-top: auto; display: flex; gap: 56px; align-items: baseline; }
.strip .n { font-size: 56px; line-height: 1; font-weight: 400; letter-spacing: -0.03em; }
.chip { margin-top: 44px; align-self: flex-start; padding: 14px 22px; border-radius: 8px; background: #17181b; font-size: 34px; line-height: 1; }
.chip .p { color: #7d8189; }
</style></head><body>
<div class="word">tty.directory</div>
<div class="lbl">Every live app you can ssh or telnet into</div>
<div class="strip"><span class="n">MUD</span><span class="n">BBS</span><span class="n">APPS</span><span class="n">PUBNIX</span></div>
<div class="chip"><span class="p">$ </span>ssh tty.directory</div>
</body></html>`;

const exe = [
  process.env.BROWSER,
  'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe',
  'C:/Program Files/Microsoft/Edge/Application/msedge.exe',
  'C:/Program Files/Google/Chrome/Application/chrome.exe',
  '/usr/bin/chromium',
  '/usr/bin/google-chrome',
  '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
].filter(Boolean).find((b) => existsSync(b));
if (!exe) throw new Error('no Edge/Chrome found; set BROWSER=/path/to/browser');

const PORT = 9338;
const profile = mkdtempSync(join(tmpdir(), 'ttyd-og-'));
const proc = spawn(exe, ['--headless=new', '--disable-gpu', '--hide-scrollbars', `--remote-debugging-port=${PORT}`, `--user-data-dir=${profile}`, 'about:blank'], { stdio: 'ignore' });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let targets;
for (let i = 0; i < 100; i++) { try { targets = await (await fetch(`http://127.0.0.1:${PORT}/json/list`)).json(); break; } catch { await sleep(100); } }
const ws = new WebSocket(targets.find((t) => t.type === 'page').webSocketDebuggerUrl);
await new Promise((r) => (ws.onopen = r));
let id = 0;
const pend = new Map();
ws.onmessage = (e) => { const m = JSON.parse(e.data); if (m.id && pend.has(m.id)) { pend.get(m.id)(m.result); pend.delete(m.id); } };
const send = (method, params = {}) => new Promise((r) => { id++; pend.set(id, r); ws.send(JSON.stringify({ id, method, params })); });

await send('Page.enable');
await send('Emulation.setDeviceMetricsOverride', { width: 1200, height: 630, deviceScaleFactor: 1, mobile: false });
const { frameTree } = await send('Page.getFrameTree');
await send('Page.setDocumentContent', { frameId: frameTree.frame.id, html });
await send('Runtime.evaluate', { expression: 'document.fonts.ready.then(() => [...document.fonts].map(f => f.family + ":" + f.status).join(","))', awaitPromise: true, returnByValue: true })
  .then((r) => console.log('fonts:', r.result.value));
await sleep(200);
const shot = await send('Page.captureScreenshot', { format: 'png', clip: { x: 0, y: 0, width: 1200, height: 630, scale: 1 } });
writeFileSync(OUT, Buffer.from(shot.data, 'base64'));
console.log('wrote', OUT, Buffer.from(shot.data, 'base64').length, 'bytes');
ws.close();
proc.kill();
await sleep(300);
try { rmSync(profile, { recursive: true, force: true }); } catch {}
