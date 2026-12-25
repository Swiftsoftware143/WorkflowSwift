#!/usr/bin/env node
/**
 * support-chat-console-proof.cjs — kanban t_0e5a4e96 (WorkflowSwift)
 *
 * Muse (2026-12-25): "CoreSwift support chat/ticket sits INSIDE every logged-in app console;
 * NewOaks stays on the public marketing sites only; no page carries both widgets."
 * Reference shipped on CoreSwift-CRM (t_205d8b81). This proves the WorkflowSwift console:
 *
 *   L1 sign-in through the shell's own session boots the console as the probe user
 *   L2 a signed-in session loads the CoreSwift support chat widget
 *      (https://app.coreswiftcrm.com/s/<desk>/widget.js), addressed to the deployment's own desk
 *      resolved at runtime from /api/public/helpdesk/kb/index (tenant_id)
 *   L3 the bubble answers from a PUBLISHED help article (the real widget path, clicked)
 *   L4 "Talk to a person" files ONE ticket into the SwiftSoftware desk and shows the reference
 *   L5 the ticket row exists in the CoreSwift database with the conversation attached
 *   L6 NO second chat: no NewOaks / other widget script on the page, one bubble only, the bubble
 *      sits clear of the console guide "?" button and is clickable itself
 *   L7 Sign Out removes the bubble (never sits on the sign-in screen)
 *   Z  probe ticket + probe account removed; counters back to baseline
 *
 * Run: NODE_PATH=/opt/swift/browser-run/node_modules node scripts/support-chat-console-proof.cjs
 */
'use strict';

const http = require('http');
const https = require('https');
const fs = require('fs');
const path = require('path');
const { execFileSync } = require('child_process');
const puppeteer = require('puppeteer');

const HOST = 'app.workflowswift.com';
const CORESWIFT_HOST = 'app.coreswiftcrm.com';
const STAMP = String(Date.now()).slice(-7);
const PROBE_EMAIL = `probe-supportchat-${STAMP}@example.invalid`;
const PROBE_PASSWORD = 'ProbeSupport!2026';
const WS_PSQL_DB = 'workflowswift';
const CS_PSQL_DB = 'coreswift_crm';
const EVIDENCE_DIR = '/opt/swift/evidence/support-chat-workflowswift-20261225';
const PSQL = '/opt/swift/bin/swift-psql.sh';

const PASS = [];
const FAIL = [];
function check(name, ok, detail) {
  (ok ? PASS : FAIL).push(name);
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? `  [${detail}]` : ''}`);
}
function sql(db, q) {
  return execFileSync(PSQL, [db, '-Atc', q], { encoding: 'utf8' }).trim();
}
const wsSql = (q) => sql(WS_PSQL_DB, q);
const csSql = (q) => sql(CS_PSQL_DB, q);

function api(method, p, body, token) {
  return new Promise((resolve, reject) => {
    const data = body === undefined ? null : Buffer.from(JSON.stringify(body));
    const headers = { Host: HOST, Accept: 'application/json' };
    if (token) headers.Authorization = 'Bearer ' + token;
    if (data) { headers['Content-Type'] = 'application/json'; headers['Content-Length'] = data.length; }
    const req = http.request({ host: '127.0.0.1', port: 80, path: p, method, headers }, res => {
      const chunks = [];
      res.on('data', c => chunks.push(c));
      res.on('end', () => {
        const raw = Buffer.concat(chunks).toString('utf8');
        let json = null; try { json = JSON.parse(raw); } catch (_) {}
        resolve({ status: res.statusCode, json, raw });
      });
    });
    req.on('error', reject);
    if (data) req.write(data);
    req.end();
  });
}

function resolveDesk() {
  return new Promise((resolve, reject) => {
    const req = https.get(`https://${CORESWIFT_HOST}/api/public/helpdesk/kb/index`, res => {
      const chunks = [];
      res.on('data', c => chunks.push(c));
      res.on('end', () => {
        try {
          const d = JSON.parse(Buffer.concat(chunks).toString('utf8'));
          resolve(String(d.tenant_id || ''));
        } catch (e) { reject(new Error('kb/index not JSON')); }
      });
    });
    req.on('error', reject);
    req.setTimeout(15000, () => { req.destroy(new Error('kb/index timeout')); });
  });
}

async function main() {
  fs.mkdirSync(EVIDENCE_DIR, { recursive: true });
  const DESK = await resolveDesk();
  check('D0 the help-centre index names this deployment\'s desk at runtime', /^[0-9a-f-]{36}$/.test(DESK), DESK);

  // CoreSwift desk baseline (where the probe ticket lands).
  const baseTickets = Number(csSql('SELECT count(*) FROM tickets'));
  const baseMsgs = Number(csSql('SELECT count(*) FROM ticket_messages'));
  const baseTenants = Number(csSql('SELECT count(*) FROM tenants'));
  const baseUsers = Number(csSql('SELECT count(*) FROM users'));
  const baseNext = Number(csSql(`SELECT next_number FROM helpdesk_ticket_counters WHERE tenant_id='${DESK}'`));
  const baseNotifs = Number(csSql('SELECT count(*) FROM notifications'));
  // WorkflowSwift baseline (the probe account).
  const baseWsAccounts = Number(wsSql('SELECT count(*) FROM accounts'));
  const baseWsUsers = Number(wsSql('SELECT count(*) FROM users'));
  const baseWsErasures = Number(wsSql('SELECT count(*) FROM account_erasures'));
  const baseWsRetention = Number(wsSql('SELECT count(*) FROM erasure_billing_retention'));
  const baseWsMailLog = Number(wsSql('SELECT count(*) FROM email_send_log'));
  const baseWsKeyEvents = Number(wsSql('SELECT count(*) FROM api_key_events'));

  const reg = await api('POST', '/api/v1/auth/register', {
    name: 'Support Chat Probe', email: PROBE_EMAIL, password: PROBE_PASSWORD,
    account_name: `Support Chat Probe ${STAMP}`, account_slug: `probe-supportchat-${STAMP}`,
  });
  if (reg.status !== 200 && reg.status !== 201) {
    throw new Error(`probe signup failed: ${reg.status} ${reg.raw.slice(0, 300)}`);
  }
  const token = reg.json.access_token;
  const userObj = reg.json.user || {};
  const aid = reg.json.account && reg.json.account.id;
  const userId = userObj.id;
  check('S1 a throwaway probe account exists', !!token && !!aid && !!userId, `aid=${aid} user=${userId}`);

  // A brand-new account is routed to the first-run questionnaire (S.view === 'onboarding'), which
  // is signed in but is not the console screen we prove here — answer its required questions (same
  // answers the wizard posts) so the console lands on its dashboard.
  const onb = await api('POST', '/api/v1/onboarding/answers', {
    answers: { industry: 'saas', business_name: 'Support Chat Probe', website: 'https://example.invalid' },
  }, token);
  check('S1b the probe account\'s first-run questionnaire is answered', onb.status === 200 && onb.json && onb.json.completed === true,
    `HTTP ${onb.status} completed=${onb.json && onb.json.completed}`);

  const pageErrors = [];
  let ticketNumber = null;
  let shotClosed = null;
  let shotOpen = null;
  const browser = await puppeteer.launch({
    headless: 'new',
    executablePath: process.env.CHROME_PATH || '/usr/bin/chromium',
    args: ['--no-sandbox', '--disable-dev-shm-usage', '--ignore-certificate-errors',
      `--host-resolver-rules=MAP ${HOST} 127.0.0.1, MAP workflowswift.com 127.0.0.1, MAP ${CORESWIFT_HOST} 127.0.0.1`,
      '--disable-features=HttpsUpgrades,HttpsFirstMode,HttpsFirstModeV2,HttpsOnlyMode,AutofillServerCommunication',
      '--user-data-dir=/tmp/supportchat-ws-' + STAMP],
  });

  try {
    const page = await browser.newPage();
    await page.setViewport({ width: 1440, height: 1000 });
    await page.setCacheEnabled(false);
    page.on('pageerror', e => pageErrors.push(String(e)));
    page.on('dialog', async d => { await d.accept(); });

    // ── L1 boot the console as the signed-in probe user ──────────────────────────────────
    // The shell's own inline guard sends an anonymous visitor at / to /login, so the session is
    // seeded on the same origin first (the keys login.html and the SPA both read), then the console
    // is entered at its canonical address.
    await page.goto(`https://${HOST}/login`, { waitUntil: 'domcontentloaded', timeout: 30000 });
    await page.evaluate((t, u) => {
      sessionStorage.setItem('wf_token', t);
      sessionStorage.setItem('wf_user', JSON.stringify(u));
      localStorage.setItem('ws_fs_token', t);
    }, token, userObj);
    await page.goto(`https://${HOST}/dashboard/`, { waitUntil: 'domcontentloaded', timeout: 30000 });
    await page.waitForFunction(() => typeof S !== 'undefined' && S.view === 'app' && !!document.querySelector('aside'), { timeout: 30000 });
    const l1 = await page.evaluate(() => ({
      view: S.view,
      email: (API.user && API.user.email) || '',
      sidebar: !!document.querySelector('aside'),
    }));
    check('L1 the console boots signed in as the probe user', l1.view === 'app' && l1.email === PROBE_EMAIL && l1.sidebar, JSON.stringify(l1));

    // ── L2 the support chat widget loads for the signed-in session, once ────────────────
    await page.waitForSelector('.csb-fab', { timeout: 25000 });
    const l2 = await page.evaluate(() => {
      const chat = document.getElementById('workflowswift-support-chat');
      return {
        chatSrc: chat ? chat.getAttribute('src') : null,
        fabs: document.querySelectorAll('.csb-fab').length,
        fabLabel: (document.querySelector('.csb-fab') || {}).innerText || '',
      };
    });
    const wantSrc = `https://${CORESWIFT_HOST}/s/${DESK}/widget.js`;
    check('L2a the in-app support widget is addressed to the deployment\'s own desk',
      l2.chatSrc === wantSrc, String(l2.chatSrc));
    check('L2b exactly ONE support bubble is mounted', l2.fabs === 1 && /Support/.test(l2.fabLabel),
      `fabs=${l2.fabs} label=${JSON.stringify(l2.fabLabel)}`);

    // ── L6 no second chat widget on the logged-in console ───────────────────────────────
    const l6 = await page.evaluate(() => {
      const scripts = [...document.querySelectorAll('script[src]')].map(s => s.getAttribute('src'));
      const rect = (sel) => { const el = document.querySelector(sel); if (!el) return null; const b = el.getBoundingClientRect(); return { l: b.left, t: b.top, r: b.right, b: b.bottom, cx: b.left + b.width / 2, cy: b.top + b.height / 2, w: b.width, h: b.height }; };
      const fab = rect('.csb-fab');
      const ig = rect('#ig-toggle');
      const hit = fab ? document.elementFromPoint(fab.cx, fab.cy) : null;
      return {
        deskWidgets: scripts.filter(s => /\/s\/[^/]+\/widget\.js/.test(s)),
        newoaks: scripts.filter(s => /newoaks|chatpilot/i.test(s)),
        iframes: [...document.querySelectorAll('iframe')].map(f => f.src || '').filter(s => /chat|widget|newoaks/i.test(s)),
        inlineText: [...document.querySelectorAll('script')].map(s => s.textContent || '').filter(t => /newoaks|chatpilot/i.test(t)).length,
        fab, ig,
        fabHittable: !!(hit && hit.closest('.csb-fab')),
      };
    });
    check('L6a no NewOaks (or other) chat widget on the logged-in console — only the CoreSwift one',
      l6.newoaks.length === 0 && l6.inlineText === 0 && l6.deskWidgets.length === 1 && l6.deskWidgets[0] === wantSrc && l6.iframes.length === 0,
      JSON.stringify({ deskWidgets: l6.deskWidgets, newoaks: l6.newoaks, inlineNewoaks: l6.inlineText, iframes: l6.iframes }));
    const overlap = l6.fab && l6.ig && !(l6.fab.r <= l6.ig.l || l6.fab.l >= l6.ig.r || l6.fab.b <= l6.ig.t || l6.fab.t >= l6.ig.b);
    check('L6b the console guide "?" button is present and the support bubble sits clear of it',
      !!l6.fab && !!l6.ig && !overlap && l6.ig.w === 48 && l6.ig.h === 48,
      JSON.stringify({ fab: l6.fab, guide: l6.ig, overlap: !!overlap }));
    check('L6c the support bubble is clickable itself', l6.fabHittable === true, `hittable=${l6.fabHittable}`);

    shotClosed = path.join(EVIDENCE_DIR, 'console-support-chat-closed.png');
    fs.writeFileSync(shotClosed, await page.screenshot());

    // ── L3 the bubble answers from a published help article ──────────────────────────────
    await page.click('.csb-fab');
    await page.waitForSelector('#crm-support-root.on', { timeout: 10000 });
    const greet = await page.evaluate(() => document.querySelector('#csb-log').innerText);
    check('L3a the chat opens with a greeting', /What can we help you with/i.test(greet), greet.slice(0, 80));
    await page.type('#csb-in', 'How do I export my contacts?');
    await page.click('#csb-send');
    await page.waitForSelector('.csb-art', { timeout: 15000 });
    const arts = await page.evaluate(() => [...document.querySelectorAll('.csb-art')].map(b => b.innerText.trim()));
    check('L3b the chat offers the published article by title',
      arts.some(a => /How do I export my contacts\?/i.test(a)), JSON.stringify(arts));

    // ── L4 "Talk to a person" files ONE ticket and shows the reference ──────────────────
    await page.evaluate(() => {
      const b = [...document.querySelectorAll('.csb-chip')].find(x => /Talk to a person/i.test(x.textContent));
      b.click();
    });
    await page.waitForSelector('#csb-email', { timeout: 10000 });
    await page.type('#csb-name', 'Support Chat Probe');
    await page.type('#csb-email', PROBE_EMAIL);
    await page.click('.csb-go');
    await page.waitForFunction(() => /CS-\d+/.test(document.querySelector('#csb-log').innerText), { timeout: 20000 });
    const logText = await page.evaluate(() => document.querySelector('#csb-log').innerText);
    const m = logText.match(/CS-(\d+)/);
    ticketNumber = m ? Number(m[1]) : null;
    check('L4 the widget confirms a ticket reference', !!ticketNumber, `CS-${ticketNumber}`);
    shotOpen = path.join(EVIDENCE_DIR, 'console-support-chat-in-app.png');
    await page.screenshot({ path: shotOpen });

    // ── L5 the ticket row exists with the conversation attached ─────────────────────────
    const row = csSql(`SELECT id||'|'||coalesce(number::text,'')||'|'||status||'|'||source||'|'||tenant_id||'|'||coalesce(contact_email,'') FROM tickets WHERE number=${ticketNumber} AND tenant_id='${DESK}'`);
    const parts = row ? row.split('|') : [];
    const ticketId = parts[0] || '';
    check('L5a the ticket is in the SwiftSoftware desk queue',
      parts.length === 6 && parts[1] === String(ticketNumber) && parts[4] === DESK, row);
    const conv = ticketId ? csSql(`SELECT length(description)||'|'||(description LIKE '%Conversation from the website widget%')::text||'|'||(description LIKE '%export my contacts%')::text FROM tickets WHERE id='${ticketId}'`) : '';
    check('L5b the visitor\'s own words (the transcript) are attached to the ticket', /\|true\|true$/.test(conv), conv || 'none');

    // ── L7 Sign Out removes the bubble ──────────────────────────────────────────────────
    const navPromise = page.waitForNavigation({ waitUntil: 'domcontentloaded', timeout: 30000 }).catch(() => null);
    await page.evaluate(() => {
      const btn = [...document.querySelectorAll('button')].find(b => /Sign Out/i.test(b.textContent || ''));
      if (!btn) throw new Error('Sign Out button not found');
      btn.click();
    });
    await navPromise;
    await page.waitForFunction(() => location.pathname === '/login' && !!document.querySelector('input[type=password]'), { timeout: 20000 });
    await new Promise(r => setTimeout(r, 1200));
    const l7 = await page.evaluate(() => ({
      path: location.pathname,
      script: !!document.getElementById('workflowswift-support-chat'),
      fabs: document.querySelectorAll('.csb-fab').length,
      root: !!document.getElementById('crm-support-root'),
      signInForm: !!document.querySelector('input[type=password]'),
    }));
    check('L7 Sign Out lands on the sign-in screen with the support chat removed',
      l7.path === '/login' && l7.signInForm && !l7.script && l7.fabs === 0 && !l7.root, JSON.stringify(l7));

    check('Z0 no uncaught page error', pageErrors.length === 0, pageErrors.slice(0, 2).join(' | '));
  } finally {
    await browser.close();
  }

  // ── cleanup: the probe ticket, its messages, the probe account ──────────────────────────
  if (ticketNumber) {
    const tid = csSql(`SELECT id FROM tickets WHERE number=${ticketNumber} AND tenant_id='${DESK}'`);
    if (tid) {
      csSql(`DELETE FROM ticket_messages WHERE ticket_id='${tid}'; DELETE FROM tickets WHERE id='${tid}';`);
    }
  }
  if (aid) {
    wsSql(`SELECT erase_tenant('${aid}', '00000000-0000-0000-0000-000000000000', '${PROBE_EMAIL}')`);
    // erase_tenant keeps the audit row + its retained billing snapshot for a REAL erasure; for a
    // throwaway probe those are probe residue too (erasure-acceptance.py purges them the same way).
    wsSql(`DELETE FROM erasure_billing_retention WHERE erased_tenant_id='${aid}'; DELETE FROM account_erasures WHERE erased_tenant_id='${aid}';`);
    // Signup writes a (withheld) welcome-mail log row + API-key audit events; those name the probe.
    wsSql(`DELETE FROM email_send_log WHERE to_email='${PROBE_EMAIL}'; DELETE FROM api_key_events WHERE owner_id='${aid}';`);
  }

  const leftTickets = Number(csSql(`SELECT count(*) FROM tickets WHERE number=${ticketNumber || -1}`));
  const leftUser = Number(csSql(`SELECT count(*) FROM users WHERE email='${PROBE_EMAIL}'`));
  const nowTickets = Number(csSql('SELECT count(*) FROM tickets'));
  const nowMsgs = Number(csSql('SELECT count(*) FROM ticket_messages'));
  const nowNext = Number(csSql(`SELECT next_number FROM helpdesk_ticket_counters WHERE tenant_id='${DESK}'`));
  if (nowNext === baseNext + 1) csSql(`UPDATE helpdesk_ticket_counters SET next_number=${baseNext} WHERE tenant_id='${DESK}'`);
  const restoredNext = Number(csSql(`SELECT next_number FROM helpdesk_ticket_counters WHERE tenant_id='${DESK}'`));
  const nowNotifs = Number(csSql('SELECT count(*) FROM notifications'));

  const wsLeftAccounts = Number(wsSql(`SELECT count(*) FROM accounts WHERE id='${aid}'`));
  const wsLeftUsers = Number(wsSql(`SELECT count(*) FROM users WHERE email='${PROBE_EMAIL}'`));
  const wsNowAccounts = Number(wsSql('SELECT count(*) FROM accounts'));
  const wsNowUsers = Number(wsSql('SELECT count(*) FROM users'));

  check('Z1 the probe ticket and its messages are gone', leftTickets === 0 && nowTickets === baseTickets,
    `ticketRow=${leftTickets} tickets ${baseTickets}->${nowTickets}`);
  check('Z2 message rows are back to baseline', nowMsgs === baseMsgs, `messages ${baseMsgs}->${nowMsgs}`);
  check('Z3 the probe account left no WorkflowSwift account or user row',
    wsLeftAccounts === 0 && wsLeftUsers === 0 && wsNowAccounts === baseWsAccounts && wsNowUsers === baseWsUsers,
    `accounts ${baseWsAccounts}->${wsNowAccounts}, users ${baseWsUsers}->${wsNowUsers}`);
  check('Z4 the desk ticket counter is back where it started', restoredNext === baseNext, `${baseNext}->${restoredNext}`);
  check('Z5 the probe account\'s erasure audit rows are gone',
    Number(wsSql('SELECT count(*) FROM account_erasures')) === baseWsErasures
    && Number(wsSql('SELECT count(*) FROM erasure_billing_retention')) === baseWsRetention,
    `erasures ${baseWsErasures}->${wsSql('SELECT count(*) FROM account_erasures')}, retention ${baseWsRetention}->${wsSql('SELECT count(*) FROM erasure_billing_retention')}`);
  check('Z8 the probe signup left no welcome-mail log or API-key event row',
    Number(wsSql('SELECT count(*) FROM email_send_log')) === baseWsMailLog
    && Number(wsSql('SELECT count(*) FROM api_key_events')) === baseWsKeyEvents
    && Number(wsSql(`SELECT count(*) FROM email_send_log WHERE to_email='${PROBE_EMAIL}'`)) === 0,
    `mail_log ${baseWsMailLog}->${wsSql('SELECT count(*) FROM email_send_log')}, key_events ${baseWsKeyEvents}->${wsSql('SELECT count(*) FROM api_key_events')}`);
  check('Z6 no notice/bell row was left behind', nowNotifs === baseNotifs, `notifications ${baseNotifs}->${nowNotifs}`);
  check('Z7 the evidence screenshots exist', !!shotClosed && fs.existsSync(shotClosed) && !!shotOpen && fs.existsSync(shotOpen),
    `${shotClosed} | ${shotOpen}`);

  console.log(`\n${PASS.length} PASS / ${FAIL.length} FAIL`);
  if (FAIL.length) { console.log('FAILED: ' + FAIL.join('; ')); process.exit(1); }
}

main().catch(e => { console.error('HARNESS ERROR:', (e && e.stack) || e); process.exit(2); });
