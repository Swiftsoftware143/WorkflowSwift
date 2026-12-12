"use strict";
const loadUsage = async () => { try { S.usage = await API.getUsage(); } catch(e){ S.usage = null; } renderApp(); };

const PlanView = () => {
  if (!S.plans && !S.plansTried) { S.plansTried = true; loadPlans(); }
  if (!S.planCaps && !S.planCapsTried) { S.planCapsTried = true; loadPlanCaps(); }
  if (!S.usage && !S.usageTried) { S.usageTried = true; loadUsage(); }
  if (!S.planReqsTried) { S.planReqsTried = true; loadPlanRequests(); }
  if (!S.checkoutStatusTried) { S.checkoutStatusTried = true; loadCheckoutStatus(); }
  if (!S.checkoutSessionsTried) { S.checkoutSessionsTried = true; loadCheckoutSessions(); }
  if (!S.invoicesTried) { S.invoicesTried = true; loadInvoices(); }
  const tiers = (S.plans && (S.plans.plans || S.plans)) || [];
  const curSlug = (S.planCaps && S.planCaps.plan_slug) || '';
  const curName = (S.planCaps && S.planCaps.plan_name) || '';
  // HOLDING a plan is not the same as being BOUNDED by one (2026-10-28). `plan_slug`/
  // `plan_name` come from the resolver the GATES use, which falls back to the install's
  // free tier for a workspace that holds no `account_plans` row — 7 of this install's 12
  // accounts. The API publishes `plan_assigned` for exactly this; an absent flag (older
  // payload) reads as assigned, so a subscribed workspace can never look plan-less.
  const assigned = !(S.planCaps && S.planCaps.plan_assigned === false);
  const isCurrent = p => !!(assigned && curSlug && p.slug === curSlug);
  return html`
    <div>
      <header class="flex items-start justify-between mb-5 flex-wrap gap-3">
        <div><h1 class="text-xl font-extrabold text-gray-900">Plan & Billing</h1><p class="text-sm text-gray-500 mt-1">Your current plan and the plans this install offers</p></div>
        <button class="btn-outline text-sm" onClick=${loadPlans} disabled=${S.loading}>${S.loading?spinner():'Refresh'}</button>
      </header>
      <div class="card" style="margin-bottom:16px" data-plan-state="${assigned ? 'assigned' : 'none'}">
        ${assigned
          ? html`<h3 class="font-semibold text-gray-800 mb-1">Your plan — ${curName || curSlug || '—'}</h3>
        <p class="text-sm text-gray-600">${(curSlug && curSlug !== 'free') ? 'Thanks for subscribing.' : 'A paid plan lifts the template and credit limits.'}</p>`
          : html`<h3 class="font-semibold text-gray-800 mb-1">No plan chosen yet</h3>
        <p class="text-sm text-gray-600">This workspace has not picked a plan. Every screen here already enforces the <strong>${curName || 'Free'}</strong> limits, so nothing is blocked — the tiers below are what you can move to.</p>`}
      </div>
      ${S.usage ? html`<div class="card" style="margin-bottom:16px" data-usage-strip="1">
        <h3 class="font-semibold text-gray-800 mb-2">Your usage${usagePlanName() ? (' — ' + usagePlanName() + ' plan') : ''}</h3>
        <p class="text-sm text-gray-600">What this workspace holds right now, each counter read against the ceiling the server enforces, and the credits left to spend on runs. Every figure is the server's own count, read fresh on each visit.</p>
        <div class="grid grid-cols-2 md:grid-cols-5 gap-3 mt-3">
          ${S.usage.credits != null ? html`<div class="border rounded-lg p-3" data-usage-key="credits">
            <div class="text-lg font-bold text-gray-900">${fmtAmt(S.usage.credits)}${usageCreditMonth() != null ? (' of ' + fmtLimit(usageCreditMonth())) : ''}</div>
            <div class="text-xs text-gray-500 mt-0.5">Credits remaining</div>
          </div>` : ''}
          ${USAGE_ROWS.filter(r => S.usage[r.key] != null).map(r => html`<div class="border rounded-lg p-3" data-usage-key="${r.key}">
            <div class="text-lg font-bold text-gray-900">${fmtAmt(S.usage[r.key])}${usageLimitFor(r.key) != null ? (' of ' + fmtLimit(usageLimitFor(r.key))) : ''}</div>
            <div class="text-xs text-gray-500 mt-0.5">${r.label}</div>
          </div>`)}
        </div>
      </div>` : ''}
      ${S.usageTried && !S.usage ? html`<div class="card" style="margin-bottom:16px"><p class="text-sm text-gray-600">Your usage figures could not be read just now.</p></div>` : ''}
      ${S.checkoutSessions ? PayHistory() : ''}
      ${S.invoices ? Invoices() : ''}
      ${(S.checkoutStatus && S.checkoutStatus.can_purchase === false) ? html`<div class="card" id="billing-till-closed" style="margin-bottom:16px;border-left:4px solid #f59e0b"><p class="text-sm text-gray-700"><strong>Card payment is not switched on for this installation yet.</strong> Nothing can be charged here, so the buttons below ask our team to switch your workspace instead of opening a payment page.</p></div>` : ''}
      ${(S.checkoutStatus && String(S.checkoutStatus.payment_instructions || '').trim()) ? html`<div class="card" id="billing-how-to-pay" data-how-to-pay="1" style="margin-bottom:16px;border-left:4px solid #2563eb">
        <h3 class="font-semibold text-gray-800 mb-1">How to pay now</h3>
        <p class="text-sm text-gray-700" style="white-space:pre-wrap" data-how-to-pay-text="1">${String(S.checkoutStatus.payment_instructions).trim()}</p>
        <p class="text-xs text-gray-500 mt-2">Request a plan below and the same words are emailed to you. Nothing is charged until a person on our team confirms your payment.</p>
      </div>` : ''}
      ${S.checkoutMsg ? html`<div class="card" style="margin-bottom:16px;border-left:4px solid #f59e0b"><p class="text-sm text-gray-700">${S.checkoutMsg}</p></div>` : ''}
      ${S.requestForPlan ? html`<div class="card" id="billing-request" style="margin-bottom:16px;border-left:4px solid #2563eb">
        <h3 class="font-semibold text-gray-800 mb-1">Ask our team to switch you to ${(S.requestForPlan.name || S.requestForPlan.slug)}</h3>
        <p class="text-sm text-gray-600">Checkout is not open on this workspace yet. Send the request and our team makes the switch for you — nothing is charged now.</p>
        <div class="mt-3"><button class="btn text-sm" id="billing-request-btn" onClick=${requestPlan} disabled=${S.requestPlanBusy}>${S.requestPlanBusy ? 'Sending…' : ('Request the ' + (S.requestForPlan.name || S.requestForPlan.slug) + ' plan')}</button></div>
      </div>` : ''}
      ${S.requestPlanMsg ? html`<div class="card" id="billing-request-msg" style="margin-bottom:16px;border-left:4px solid #16a34a"><p class="text-sm text-gray-700">${S.requestPlanMsg}</p></div>` : ''}
      ${(S.planReqs && S.planReqs.length) ? html`<div class="card" id="billing-my-requests" style="margin-bottom:16px">
        <h3 class="font-semibold text-gray-800 mb-1">Your plan requests</h3>
        <p class="text-sm text-gray-600">What this workspace has asked our team for, and where each request stands. Nothing here has been charged.</p>
        <div class="mt-3" style="display:flex;flex-direction:column;gap:8px">
          ${S.planReqs.map(q => html`<div class="border rounded-lg p-3" data-plan-request="${q.id}" style="display:flex;align-items:flex-start;justify-content:space-between;gap:12px;flex-wrap:wrap">
            <div>
              <div class="font-semibold text-gray-900">${planReqName(q)}</div>
              <div class="text-xs text-gray-500">Asked on ${planReqDate(q.created_at)} \u2014 ${planReqState(q)}</div>
            </div>
            ${planReqOpen(q) ? html`<button class="btn-outline text-sm" data-withdraw="${q.id}" onClick=${() => withdrawPlanRequest(q)} disabled=${S.planReqWithdrawBusy}>${S.planReqWithdrawBusy ? 'Withdrawing\u2026' : 'Withdraw'}</button>` : ''}
          </div>`)}
        </div>
      </div>` : ''}
      ${S.planReqMsg ? html`<div class="card" id="billing-request-list-msg" style="margin-bottom:16px;border-left:4px solid #16a34a"><p class="text-sm text-gray-700">${S.planReqMsg}</p></div>` : ''}
      ${tiers.length === 0 ? html`<div class="empty">No plans are published for this install yet.</div>` : html`
      <div class="grid grid-cols-1 md:grid-cols-2 gap-3">
        ${tiers.map(p => html`
          <div class="card" style="border:${isCurrent(p) ? '2px solid #2563eb' : '1px solid #e2e8f0'}">
            <div class="flex items-center justify-between">
              <div class="font-bold text-gray-900">${p.name || p.slug}</div>
              <div class="text-right">
                <div class="text-lg font-extrabold text-gray-900">$${fmtAmt(p.price_monthly)}<span class="text-xs text-gray-500 font-normal">/mo</span></div>
                ${Number(p.price_yearly) > 0 ? html`<div class="text-xs text-gray-500" data-plan-yearly=${String(p.price_yearly)}>$${fmtAmt(p.price_yearly)} billed yearly</div>` : ''}
                ${railPriceNote(p, 'monthly')}
                ${railPriceNote(p, 'yearly')}
              </div>
            </div>
            ${p.description ? html`<p class="text-xs text-gray-500 mt-1">${p.description}</p>` : ''}
            <div class="mt-3 flex gap-2" style="flex-wrap:wrap">
              ${isCurrent(p)
                ? html`<span class="chip">Current plan</span>`
                : (planTerms(p).length
                    ? html`
                      ${planPayUrl(p) ? html`<a class="btn text-sm" data-pay-link=${p.id} href=${planPayUrl(p)} target="_blank" rel="noopener">${'Open payment page — ' + (p.name || p.slug)}</a>` : ''}
                      ${railButton(p, 'card')}
                      ${railButton(p, 'paypal')}
                      ${(railAvailable('card') || railAvailable('paypal'))
                        ? ''
                        : planTerms(p).map(t => html`<button class="${planPayUrl(p) ? 'btn-outline' : 'btn'} text-sm" data-ask-plan="${p.id}" data-plan-term="${t.term}" onClick=${() => askForPlan(p, t.term)}>${(planPayUrl(p) ? 'Ask for ' : 'Request ') + (p.name || p.slug)} — ${t.label}</button>`)}
                    `
                    : html`<span class="text-xs text-gray-400">Free — no payment needed</span>`)}
            </div>
          </div>`)}
      </div>`}
    </div>`;
};
// ── PAYMENT HISTORY (2026-11-18) ─────────────────────────────────────────────────────────────────
// GET /api/v1/checkout/sessions is this app's own read of what the workspace has TRIED to buy (the
// handler scopes every row to the caller's account, so it can only return our own). The API client
// carried the method and no page rendered it: four sibling apps show this card, and here a workspace
// whose press never reached a till — or whose plan was bought on the operator's own payment page —
// had no screen that said so. Nothing is computed here: the amount, its currency and the outcome are
// the row's own values; an outcome this build does not know is printed as the server wrote it; and a
// FAILED read paints NOTHING, so an error is never dressed up as "no payments yet".

const PAY_STATE = { completed: 'Paid', paid: 'Paid', succeeded: 'Paid',
  pending: 'Waiting for payment', payment_link: 'Payment page opened',
  provider_missing: 'Could not start — payments are not switched on yet',
  // A CONFIGURED provider that refused the session (2026-11-19). The row exists so the buyer can
  // see their attempt was taken; the operator has already been told through the same request. The
  // fallback would print the API token ("provider error") at a customer.
  provider_error: 'Could not start — the payment provider refused the request',
  expired: 'Payment link expired', failed: 'Did not go through',
  refunded: 'Refunded', cancelled: 'Cancelled', canceled: 'Cancelled' };

const payState = (r) => {
  const st = String((r && r.status) || '').trim().toLowerCase();
  return PAY_STATE[st] || (st ? st.replace(/_/g, ' ') : '—');
};

const payMoney = (r) => {
  const raw = r && r.amount, cur = String((r && r.currency) || 'USD').toUpperCase();
  if (raw === null || raw === undefined || raw === '') return '—';
  const n = Number(raw);
  if (isNaN(n)) return String(raw) + (cur && cur !== 'USD' ? ' ' + cur : '');
  return (cur === 'USD' || !cur) ? '$' + n.toFixed(2) : n.toFixed(2) + ' ' + cur;
};

const payWhat = (r) => {
  const t = String((r && r.purchasable_type) || '').toLowerCase();
  const id = String((r && r.purchasable_id) || '');
  const tiers = (S.plans && (S.plans.plans || S.plans)) || [];
  const hit = id ? tiers.find(p => p && String(p.id) === id) : null;
  if (hit && hit.name) return hit.name + ' plan';
  if (t === 'plan') return 'Plan subscription';
  if (t.indexOf('credit') === 0) return 'Credit pack';
  return t ? t.replace(/[_-]/g, ' ').replace(/\b\w/g, c => c.toUpperCase()) : 'Purchase';
};

const PayHistory = () => {
  const rows = (S.checkoutSessions && Array.isArray(S.checkoutSessions.sessions))
    ? S.checkoutSessions.sessions : [];
  return html`<div class="card" id="payment-history" data-payment-history="1" style="margin-bottom:16px">
    <h3 class="font-semibold text-gray-800 mb-1">Payment history</h3>
    ${rows.length === 0
      ? html`<p class="text-sm text-gray-600">Nothing has been charged on this workspace yet. When a plan is bought — or a payment is attempted — it appears here with its date, amount and outcome.</p>`
      : html`<p class="text-sm text-gray-600">Newest first. The amount and the outcome are the ones the payment record carries.</p>
        <div style="overflow-x:auto"><table class="mt-3" style="width:100%;border-collapse:collapse;font-size:13px"><thead><tr>
          ${['Date', 'What for', 'Amount', 'What happened'].map(c => html`<th style="text-align:left;padding:6px 8px;border-bottom:1px solid #e2e8f0;color:var(--ink);font-weight:600">${c}</th>`)}
        </tr></thead><tbody>
          ${rows.map(r => html`<tr data-payment-row=${String(r.id || '')}>
            <td style="padding:6px 8px;border-bottom:1px solid #f1f5f9">${planReqDate(r.created_at)}</td>
            <td style="padding:6px 8px;border-bottom:1px solid #f1f5f9">${payWhat(r)}</td>
            <td style="padding:6px 8px;border-bottom:1px solid #f1f5f9">${payMoney(r)}</td>
            <td style="padding:6px 8px;border-bottom:1px solid #f1f5f9">${payState(r)}</td>
          </tr>`)}
        </tbody></table></div>`}
  </div>`;
};

const loadCheckoutSessions = async () => {
  try { S.checkoutSessions = await API.listCheckoutSessions(); }
  catch (e) { S.checkoutSessions = null; }
  renderApp();
};
// ── INVOICES (2026-11-23) ───────────────────────────────────────────────────────────────────────
// The customer's own copy of what the operator has billed. Card payment is off on this install, so
// an invoice IS the bill: the operator raises one from the admin console after a plan request and
// marks it paid when the money arrives. Nothing is computed here — the amount, the plan name, the
// due date and the paid date are the row's own values — and a FAILED read paints NOTHING, so an
// error is never dressed up as "no invoices yet".

const INV_STATE = { pending: 'Awaiting payment', paid: 'Paid', void: 'Cancelled' };

const invState = (r) => {
  const st = String((r && r.status) || '').trim().toLowerCase();
  const w = INV_STATE[st] || (st ? st.replace(/_/g, ' ') : '—');
  return (st === 'paid' && r && r.paid_at) ? (w + ' on ' + planReqDate(r.paid_at)) : w;
};

const Invoices = () => {
  const rows = (S.invoices && Array.isArray(S.invoices.invoices)) ? S.invoices.invoices : [];
  return html`<div class="card" id="my-invoices" data-my-invoices="1" style="margin-bottom:16px">
    <h3 class="font-semibold text-gray-800 mb-1">Invoices</h3>
    ${rows.length === 0
      ? html`<p class="text-sm text-gray-600">No invoices yet. When you ask to switch plans, our team raises the bill here so you have a record of what you owe and what you have paid.</p>`
      : html`<p class="text-sm text-gray-600">What this workspace has been billed. Newest first.</p>
        <div style="overflow-x:auto"><table class="mt-3" style="width:100%;border-collapse:collapse;font-size:13px"><thead><tr>
          ${['Raised', 'Plan', 'Amount', 'Due', 'Status'].map(c => html`<th style="text-align:left;padding:6px 8px;border-bottom:1px solid #e2e8f0;color:var(--ink);font-weight:600">${c}</th>`)}
        </tr></thead><tbody>
          ${rows.map(r => html`<tr data-invoice-row=${String(r.id || '')}>
            <td style="padding:6px 8px;border-bottom:1px solid #f1f5f9">${planReqDate(r.created_at)}</td>
            <td style="padding:6px 8px;border-bottom:1px solid #f1f5f9">${String(r.plan_name || 'Plan')}</td>
            <td style="padding:6px 8px;border-bottom:1px solid #f1f5f9">${payMoney(r)}</td>
            <td style="padding:6px 8px;border-bottom:1px solid #f1f5f9">${r.due_date ? planReqDate(r.due_date) : '—'}</td>
            <td style="padding:6px 8px;border-bottom:1px solid #f1f5f9">${invState(r)}</td>
          </tr>`)}
        </tbody></table></div>`}
  </div>`;
};

const loadInvoices = async () => {
  try { S.invoices = await API.listMyInvoices(); }
  catch (e) { S.invoices = null; }
  renderApp();
};

const loadPlans = async () => {
  if (S.loading) return;
  S.loading = true; renderApp();
  try { S.plans = await API.listPlans(); } catch (e) { S.plans = null; toast(e.message, 'err'); }
  S.loading = false; renderApp();
};
// ASK THE TILL BEFORE INVITING A PURCHASE (2026-11-08, parity with FunnelSwift's checkout/status
// gate). GET /checkout/status answers whether a provider is armed and whether any active tier
// carries a usable hosted payment page — the two arms `create_checkout_session` can actually sell
// through. Until now this screen offered "Upgrade to <plan>" on every paid tier and only learned
// the install cannot sell after the customer pressed it and the sale refused. A failed or absent
// read leaves the old behaviour in place: the refusal path below is honest, so the screen must
// not hide a working purchase because a status call was slow.
// ONE BUTTON PER TERM THE TIER REALLY CARRIES (2026-11-10). The card has always printed both
// prices, but the single Upgrade button only ever sent `price_monthly`, so the yearly offer in the
// catalogue could not be bought at all. `planTerms` is the one place that decides what is on sale.

const planTerms = (p) => {
  const out = [];
  const m = Number(p.price_monthly) || 0, y = Number(p.price_yearly) || 0;
  if (m > 0) out.push({ term: 'monthly', amount: m, label: 'monthly — $' + fmtAmt(m) + '/mo' });
  if (y > 0) out.push({ term: 'yearly', amount: y, label: 'yearly — $' + fmtAmt(y) + '/yr' });
  return out;
};
// A plan's hosted payment page (operator pastes it per plan in admin > Plans; GET /api/v1/plans
// already returns it). Only an absolute http(s) address is ever rendered — anything else is
// treated as "no page set", never as a link a buyer could be sent to.

const planPayUrl = (p) => {
  const raw = (p && typeof p.checkout_url === 'string') ? p.checkout_url.trim() : '';
  if (!raw) return '';
  try { const u = new URL(raw); return (u.protocol === 'https:' || u.protocol === 'http:') ? raw : ''; } catch (e) { return ''; }
};

// TWO RAILS AT THE TILL (ARCHITECTURE 4.17). The plan's own price is the CARD price (list − 5%);
// the list price PayPal pays is served by GET /api/v1/plans as integer cents (`pricing.<term>`), so
// the console never re-derives the percentage — it only prints what the API sent. The two buttons
// are painted ONLY for a rail the till reports available (GET /checkout/status → `rails.*`): a card
// button is never shipped on an install that cannot take a card.

const fmtCents = (c) => {
  const n = Number(c);
  if (c === null || c === undefined || isNaN(n)) return '—';
  return '$' + (n / 100).toFixed(2);
};

const railPrices = (p, term) => {
  const pr = p && p.pricing && p.pricing[term];
  if (!pr || pr.card_cents == null || pr.list_cents == null) return null;
  return { card: pr.card_cents, list: pr.list_cents };
};

const railAvailable = (rail) => !!(S.checkoutStatus && S.checkoutStatus.rails
  && S.checkoutStatus.rails[rail] && S.checkoutStatus.rails[rail].available);

const railDiscountCopy = () => (S.checkoutStatus && S.checkoutStatus.card_discount_copy)
  || '5% off when you pay by card';

const railPriceNote = (p, term) => {
  const pr = railPrices(p, term);
  if (!pr) return '';
  const unit = term === 'yearly' ? 'year' : 'month';
  return html`<div class="text-xs text-gray-500 mt-0.5" data-rail-note="${term}" data-rail-list=${pr.list} data-rail-card=${pr.card}>Card ${fmtCents(pr.card)}/${unit} (${railDiscountCopy()}) · PayPal ${fmtCents(pr.list)}/${unit}</div>`;
};

const railButton = (p, rail) => {
  if (!railAvailable(rail)) return [];
  return planTerms(p).map(t => {
    const pr = railPrices(p, t.term);
    if (!pr) return null;
    const cents = rail === 'paypal' ? pr.list : pr.card;
    const unit = t.term === 'yearly' ? '/yr' : '/mo';
    const label = (rail === 'paypal' ? 'PayPal — ' : 'Credit card — ') + fmtCents(cents) + unit
      + (rail === 'card' ? ' (' + railDiscountCopy() + ')' : '');
    return html`<button class="btn text-sm" data-plan-rail="${rail}" data-plan-term="${t.term}" onClick=${() => startCheckout(p, t.term, rail)} disabled=${S.checkoutBusy}>${S.checkoutBusy ? 'Starting…' : label}</button>`;
  }).filter(Boolean);
};

const loadCheckoutStatus = async () => {
  try { S.checkoutStatus = await API.checkoutStatus(); } catch (e) { S.checkoutStatus = null; }
  renderApp();
};

const askForPlan = (p, term) => {
  // The chosen term travels with the ask, so the request the team receives names the price the
  // customer actually picked (monthly or yearly) instead of assuming monthly.
  S.checkoutMsg = null; S.requestPlanMsg = null;
  S.requestForPlan = Object.assign({}, p, { _term: (term === 'yearly' ? 'yearly' : 'monthly') });
  renderApp();
  setTimeout(() => {
    const el = document.getElementById('billing-request');
    if (el && el.scrollIntoView) el.scrollIntoView({ behavior: 'smooth', block: 'center' });
  }, 0);
};
// `create_checkout_session` judges the amount against the CATALOGUE price of the TERM the buyer
// chose, so the console sends `price_monthly` or `price_yearly` — never an invented figure — and
// names the term (2026-11-10).

const startCheckout = async (p, term, rail) => {
  if (S.checkoutBusy) return;
  const chosen = planTerms(p).find(t => t.term === (term === 'yearly' ? 'yearly' : 'monthly'));
  if (!chosen) return;
  S.checkoutBusy = true; S.checkoutMsg = null; S.requestForPlan = null; S.requestPlanMsg = null; renderApp();
  try {
    // The rail is chosen at the till — the button the buyer pressed. It is never remembered in a
    // cookie and never defaulted to PayPal. The server charges the card rail list − 5% and PayPal
    // the list price; this console sends today's price (the card price) and lets the server derive
    // the list, so the percentage lives in exactly one place.
    const r = await API.createCheckout({
      purchasable_type: 'plan', purchasable_id: p.id, rail: (rail === 'paypal' ? 'paypal' : 'card'),
      amount: chosen.amount, currency: 'USD', billing_cycle: chosen.term,
      success_url: '/', cancel_url: '/',
    });
    if (r && r.checkout_url) { S.checkoutMsg = 'Opening the secure checkout…'; window.location = r.checkout_url; return; }
    S.checkoutMsg = 'The checkout was created but no payment page came back.';
  } catch (e) {
    // kanban t_1762f2c4-adjacent (2026-10-15): a refused purchase must not answer the BUYER in the
    // operator's words. This arm used to print the server's own sentence verbatim, which on an
    // install with no payment provider is "No active stripe provider configured" — measured live in
    // Chromium on app.workflowswift.com/dashboard (real mouse click on "Upgrade to Starter" -> 400
    // POST /api/v1/checkout/create, message card read the server words). That names the one thing a
    // customer cannot act on, and reads like something they broke. Fleet convention, taken from the
    // sentence IncentiveSwift's Plan & Billing already ships: lead with the customer's own line and
    // the fact that nothing was charged, then the server's detail unchanged. A refused
    // /checkout/create never creates a session, so "nothing was charged" holds on every arm.
    const detail = (e && e.message) ? String(e.message) : '';
    const config = /provider|not configured/i.test(detail);
    // THE SERVER'S OWN FACT BEATS THE CLIENT'S GUESS (cron 2026-10-29). POST /checkout/create
    // answers 503 with `request_recorded: true` on an install with no payment provider, because
    // the handler has ALREADY filed the ask as a ticket (source 'plan_request', deduped on the
    // open workspace+plan pair — measured live on this app: one press -> one row, and the
    // console's own follow-up POST /tickets answers already_open:true). This screen ignored that
    // fact and filed the request a SECOND time through /tickets; when that twin call failed the
    // buyer was told "The request could not be sent ... Please try again." about a request the
    // server HAD recorded. Read the server's fact instead, and do not file a twin.
    const rb = (e && e.body && typeof e.body === 'object') ? e.body : {};
    const recorded = rb.request_recorded === true;
    if (recorded) {
      const alreadyOpen = !!(rb.plan_request && rb.plan_request.already_open);
      S.checkoutMsg = 'Request recorded \u2014 nothing was charged. Our team will switch this workspace to '
        + (p.name || p.slug) + ' and email you when it is on.'
        // The server emails a receipt for THIS ask (`receipt_emailed`, measured live 2026-11-05) and
        // its own refusal sentence says so; this screen replaces that sentence with the line above, so
        // without this arm the buyer was never told a copy exists. Claimed only on the server's flag.
        + (rb.receipt_emailed === true ? ' A copy of your request has been emailed to you.' : '')
        + (alreadyOpen ? ' (You had already asked for this plan \u2014 the request below is that one.)' : '');
      // The list under this card reads the server's own rows; it now has the one just written.
      S.planReqsTried = false;
    } else
    // The provider's own sentence is NOT the buyer's to act on (measured live 2026-10-21 in
    // Chromium on app.workflowswift.com/dashboard: pressing "Upgrade to Starter" answered 400
    // /api/v1/checkout/create and the card read "Upgrades are not open on this workspace yet,
    // nothing was charged. No active stripe provider configured" \u2014 an instruction for whoever
    // configures the provider). On the config arm the customer keeps the one line they can act on
    // and the refusal stays in the server log; the sentence is still appended on every OTHER
    // failure, where it is the only description of what went wrong.
    S.checkoutMsg = (config
      ? 'Upgrades are not open on this workspace yet \u2014 nothing was charged.'
      : 'The upgrade could not be started \u2014 nothing was charged.'
        + (detail ? ' ' + detail : ''));
    // kanban t_45efa679 — a refused self-serve upgrade left the tenant with a sentence and no way to
    // act. The console already owns the ticket backend (POST /api/v1/tickets, previously reachable
    // only from the Tickets screen), so the refusal now carries a one-click request the team can see
    // and complete. Rendered only AFTER a refusal, so an install whose checkout works never shows it.
    // Not when the server already recorded the ask: the card would offer to file what exists.
    // The fallback request must name the TERM the buyer pressed: a refused YEARLY purchase that
    // files a "monthly" request would have the team invoice the wrong amount (2026-11-10).
    if (!recorded) S.requestForPlan = Object.assign({}, p, { _term: chosen.term });
    // ONE PRESS FILES IT (cron 2026-10-20). Measured LIVE in Chromium on app.workflowswift.com
    // before this change: pressing "Upgrade to Starter" answered 400 /api/v1/checkout/create and
    // only RENDERED the request button — GET /api/v1/tickets still returned 0, so a buyer who
    // pressed Upgrade once had asked for nothing. The request is filed here, on that same press;
    // the button stays on screen for the failure case, when requestPlan's catch arm leaves it
    // rendered and re-enabled so pressing it retries.
    if (config && !recorded) await requestPlan();
  }
  S.checkoutBusy = false; renderApp();
};
// Files the billing request through the app's own ticket route (source 'billing' distinguishes it from
// a console ticket on the Tickets screen). No price change is promised: the team performs the switch.

const requestPlan = async () => {
  const p = S.requestForPlan;
  if (!p || S.requestPlanBusy) return;
  S.requestPlanBusy = true; S.requestPlanMsg = null; renderApp();
  const name = p.name || p.slug;
  const term = (p._term === 'yearly') ? 'yearly' : 'monthly';
  const chosen = planTerms(p).find(t => t.term === term) || planTerms(p)[0] || { amount: Number(p.price_monthly) || 0, term: 'monthly' };
  try {
    const res = await API.post('/tickets', {
      subject: 'Upgrade request: ' + name + ' plan (' + term + ')',
      description: 'This workspace asked to move to the ' + name + ' plan ($' + fmtAmt(chosen.amount)
        + '/' + (term === 'yearly' ? 'year' : 'month') + ') from Plan & Billing. Self-serve checkout is not open yet, so the switch has to be'
        + ' made by the team.',
      priority: 'medium',
      // 'plan_request' (not 'billing'): it is the source the operator's Plan requests screen
      // queries, and the label the handler and that screen both document. A 'billing' ticket is
      // acknowledged by email but is INVISIBLE in the upgrade queue (measured 2026-10-20: the queue
      // asks /admin/tickets?source=plan_request, an exact match).
      source: 'plan_request',
      // The TIER, not just words in the subject (cron 2026-10-20). Without it the operator's resolve
      // had nothing to switch the workspace onto: the request moved to 'resolved' and the account
      // stayed on the free plan while the customer was told it was handled. The handler validates
      // this slug against the live catalogue, so an unknown tier is refused at filing time.
      plan_slug: p.slug,
    });
    S.requestForPlan = null;
    // ONE press, ONE answer (measured live 2026-10-21 in Chromium on app.workflowswift.com): the
    // amber refusal card and this green card rendered TOGETHER after a single click, so the buyer
    // read "Upgrades are not open on this workspace yet, nothing was charged" and "Request sent" at
    // the same moment and could not tell whether the press had counted. The filed request is what
    // the press produced: it clears the refusal, and it carries the "nothing was charged" fact.
    S.checkoutMsg = null;
    S.requestPlanMsg = 'Request sent \u2014 our team will switch this workspace to ' + name
      + ' and confirm here. Nothing was charged.'
      + ((res && res.acknowledged === true) ? ' We have emailed you a copy of this request.' : '');
    // The card below lists it on the same screen, so the buyer can see the ask exist.
    S.planReqsTried = false;
  } catch (e) {
    S.requestPlanMsg = 'The request could not be sent' + ((e && e.message) ? ': ' + e.message : '')
      + '. Please try again.';
  }
  S.requestPlanBusy = false; renderApp();
};

// The customer's OWN plan requests (cron 2026-10-27). Pressing Upgrade on an install with no
// payment provider files a request through POST /tickets (source 'plan_request'), and until this
// card the buyer had no way to see, on the screen where they asked, whether it was picked up or
// still waiting — the only trace was a generic line on the Tickets screen. The list reads the
// app's own tenant-scoped GET /api/v1/tickets and Withdraw uses DELETE /api/v1/tickets/{id},
// which the handler scopes to the caller's account, so no new route was needed.

const planReqName = (q) => {
  const slug = String(q.plan_slug || '');
  if (!slug) return 'Plan change';
  const tiers = (S.plans && (S.plans.plans || S.plans)) || [];
  const hit = tiers.find(p => p && p.slug === slug);
  if (hit && hit.name) return hit.name + ' plan';
  return slug.replace(/[-_]/g, ' ').replace(/\b\w/g, c => c.toUpperCase()) + ' plan';
};

const planReqOpen = (q) => ['resolved', 'closed', 'done'].indexOf(String(q.status || '').toLowerCase()) === -1;

const planReqDate = (t) => {
  if (!t) return 'recently';
  const d = new Date(t);
  return isNaN(d.getTime()) ? 'recently'
    : d.toLocaleDateString(undefined, { year: 'numeric', month: 'short', day: 'numeric' });
};

const planReqState = (q) => {
  if (q.plan_applied_at) return 'this workspace was switched on ' + planReqDate(q.plan_applied_at);
  const st = String(q.status || 'open').toLowerCase();
  if (st === 'resolved' || st === 'closed' || st === 'done') return 'closed';
  return 'with our team, who make the switch by hand';
};

const loadPlanRequests = async () => {
  try {
    const r = await API.get('/tickets');
    const all = r.items || r.tickets || [];
    S.planReqs = all.filter(t => String(t.source || '').toLowerCase() === 'plan_request');
  } catch (e) {
    S.planReqs = [];
  }
  renderApp();
};

const withdrawPlanRequest = async (q) => {
  if (S.planReqWithdrawBusy) return;
  if (!confirm('Withdraw this plan request? Nothing has been charged, and you can ask again later.')) return;
  S.planReqWithdrawBusy = true; S.planReqMsg = null; renderApp();
  try {
    await API.del('/tickets/' + encodeURIComponent(q.id));
    S.planReqs = (S.planReqs || []).filter(x => x.id !== q.id);
    S.planReqMsg = 'That request is withdrawn. Nothing was charged, and you can ask again any time.';
  } catch (e) {
    S.planReqMsg = 'The request could not be withdrawn' + ((e && e.message) ? ': ' + e.message : '') + '. Please try again.';
  }
  S.planReqWithdrawBusy = false; renderApp();
};

// ===== Tickets =====
