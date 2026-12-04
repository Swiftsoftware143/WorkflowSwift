"use strict";
// ── AI cost visibility (kanban t_f16cf7ef) ───────────────────────────────────────────────────────
// The product rule this module makes visible, in David's words: "AI only where judgement is needed".
//
// Exactly ONE step type spends a billable AI call — `ai-action` — and it does so on the TENANT'S OWN
// provider key (BYOK: the provider bills them at its own rate, no credit markup from us). Every other
// step type the engine runs (data-card, condition, notify/webhook/email/sms, delay, fork, http-request,
// action, render_*, manual) is deterministic and makes no AI call at all.
//
// This file is the ONE place that vocabulary lives, so the Builder chip, the workflow estimate, the
// step dialog and the run report in the Instances screen can never disagree about what costs money.
// `ai-prompt`/`ai_prompt` are accepted as aliases of the same thing because the card that asked for
// this feature named them; this app only ever WRITES `ai-action` (src/execution.rs
// EXECUTABLE_STEP_TYPES), but a legacy row spelled `ai_prompt` is still a paid call and must not be
// painted "free".
const AI_STEP_TYPES = ['ai-action', 'ai_action', 'ai-prompt', 'ai_prompt'];

const stepUsesAi = (stepType) => AI_STEP_TYPES.indexOf(String(stepType || '').toLowerCase()) !== -1;

// The workflow's run estimate. One AI Action step = at most one call per pass, so "N AI calls" is the
// honest floor; the other steps are free.
const workflowCost = (steps) => {
  const list = steps || [];
  const ai = list.filter(s => stepUsesAi(s && s.step_type)).length;
  return { steps: list.length, ai: ai, free: list.length - ai };
};

// A log row's output_data arrives as an object, but a legacy row can carry it as a JSON string.
const logOutputJson = (log) => {
  const o = log && log.output_data;
  if (o == null) return {};
  if (typeof o === 'string') { try { const p = JSON.parse(o); return (p && typeof p === 'object') ? p : {}; } catch (e) { return {}; } }
  return (typeof o === 'object') ? o : {};
};

// A provider ANSWER — not merely an attempt. The engine stores the provider's HTTP status as a NUMBER
// for a call that was really made; a skipped AI step (`no key`, `no provider`, blank prompt) carries
// `status: "skipped"` and made no call, so it costs nothing and must not be counted as spend.
const aiCallWasMade = (log) => stepUsesAi(log && log.step_type) && typeof logOutputJson(log).status === 'number';

// Tokens only when the PROVIDER reported them (src/ai_llm.rs::extract_usage). Absent stays absent:
// this surface never estimates a token count it does not have.
const aiTokensIn = (log) => { const t = logOutputJson(log).tokens; return (t && typeof t.total === 'number') ? t.total : null; };

const runCost = (logs) => {
  const out = { aiCalls: 0, aiSteps: 0, aiSkipped: 0, tokens: null, tokensKnown: true, freeSteps: 0 };
  (logs || []).forEach((l) => {
    if (stepUsesAi(l && l.step_type)) {
      out.aiSteps += 1;
      if (aiCallWasMade(l)) {
        out.aiCalls += 1;
        const t = aiTokensIn(l);
        if (t == null) out.tokensKnown = false; else out.tokens = (out.tokens || 0) + t;
      } else { out.aiSkipped += 1; }
    } else if (l && l.status === 'completed') { out.freeSteps += 1; }
  });
  if (!out.tokensKnown) out.tokens = null;
  return out;
};

const fmtTokenCount = (n) => (typeof n === 'number' ? n.toLocaleString('en-US') : '—');

const costChipStyle = (ai) => 'display:inline-block;padding:1px 7px;border-radius:999px;font-size:11px;font-weight:600;white-space:nowrap;'
  + (ai ? 'background:#fef3c7;color:#92400e;border:1px solid #fcd34d' : 'background:#d1fae5;color:#065f46;border:1px solid #6ee7b7');

// One step, one fact: does it spend a paid AI call, or is it free?
const StepCostChip = ({ stepType }) => stepUsesAi(stepType)
  ? html`<span style=${costChipStyle(true)} title="Makes one billable call on your own provider key">AI call · paid</span>`
  : html`<span style=${costChipStyle(false)} title="Deterministic — this step makes no AI call">Free</span>`;

// The same fact said in a sentence, beside the step-type picker so the choice is made with the cost
// in view (the AI step is labelled as the one that costs money; the free path is named as free).
const StepCostNotice = ({ stepType }) => stepUsesAi(stepType)
  ? html`<div class="mb-4" style="border-left:3px solid #f59e0b;background:#fffbeb;padding:8px 10px;border-radius:6px">
      <div class="text-xs" style="color:#92400e"><b>This step spends a paid AI call.</b> It runs on the provider key you connect under
      Provider Keys, at that provider's own price — we add no credit markup. Use it only where judgement is needed; if a rule can
      decide it, a <b>Condition</b> step does the same job for free.</div></div>`
  : html`<div class="mb-4" style="border-left:3px solid #10b981;background:#ecfdf5;padding:8px 10px;border-radius:6px">
      <div class="text-xs" style="color:#065f46"><b>Free — this step makes no AI call.</b> It is deterministic: the same input
      produces the same result on every run.</div></div>`;

const BuilderCostEstimate = ({ steps }) => {
  const c = workflowCost(steps);
  if (!c.steps) return null;
  return html`<div class="card mb-4" style="border-left:4px solid ${c.ai ? '#f59e0b' : '#10b981'}">
    <div class="font-semibold mb-1">What this run spends</div>
    ${c.ai === 0
      ? html`<div class="text-sm text-gray-700">This run makes <b>0 AI calls</b> — every step is deterministic and free.</div>`
      : html`<div class="text-sm text-gray-700">This run makes <b>${c.ai} AI call${c.ai === 1 ? '' : 's'}</b> on your own provider key; the other <b>${c.free}</b> step${c.free === 1 ? ' is' : 's are'} free.</div>`}
    <div class="text-xs text-gray-500 mt-1">AI only where judgement is needed: a rule you can write ("does this lead carry the vip tag?", "did the amount clear the limit?") belongs in a <b>Condition</b> step, which costs nothing. Reserve the AI Action for work that needs judgement — tone, intent, a drafted reply.</div>
  </div>`;
};

// The inline help inside the Builder (David: "the inline guide inside the builder"). Open the first
// time a builder screen is seen, closable, and reopenable — never a modal wall.
const BuilderCostHelp = () => {
  const open = S.costHelpOpen !== false;
  return html`<div class="card mb-4" id="builder-ai-cost-help" style="border-left:4px solid #6366f1">
    <div class="flex items-start justify-between gap-3 flex-wrap">
      <div class="font-semibold">AI only where judgement is needed</div>
      <button class="btn-outline text-xs" onClick=${() => { S.costHelpOpen = !open; renderApp(); }}>${open ? 'Hide this help' : 'Why some steps are paid?'}</button>
    </div>
    ${open ? html`<div class="text-sm text-gray-700 mt-2">
      <p class="mb-2">Most steps are deterministic and make <b>no AI call</b>: Data Card, Condition, Notify (webhook, email, SMS),
      Delay, Fork, HTTP Request, Action and Webhook. The Builder tags each one <b>Free</b>. Only an <b>AI Action</b> spends a paid AI
      call, and the Builder tags it <b>AI call · paid</b>.</p>
      <p class="mb-2"><b>Tag check vs sentiment — the example that decides most workflows.</b> Checking whether a lead already
      carries the <b>vip</b> tag is a <b>Condition</b>: one rule, free on every run. Judging whether that lead's message sounds
      happy, angry or neutral is an <b>AI Action</b>: one paid call, and only where judgement is genuinely needed. If a rule can
      decide it, it is a Condition.</p>
      <p><b>Your key, no markup (BYOK).</b> An AI Action runs on the provider key you connect on the
      <a href="#" onClick=${(e) => { e.preventDefault(); setView('provider-keys'); }}>Provider Keys</a> screen. Your provider bills you
      at its own rate and we add no credit markup, so spending less is a choice you can make rather than a margin we lose. Nothing
      runs on a platform key.</p>
    </div>` : null}
  </div>`;
};

// The run report's spend panel: what the run ACTUALLY spent, beside what the deterministic path saved.
const RunCostPanel = ({ logs }) => {
  if (!logs) return null;
  const c = runCost(logs);
  const tokenText = c.aiCalls === 0 ? null
    : (c.tokens != null ? fmtTokenCount(c.tokens) + ' tokens reported by the provider' : 'token count not reported by the provider');
  return html`<div class="card mb-3" style="border-left:4px solid ${c.aiCalls ? '#f59e0b' : '#10b981'}">
    <div class="font-semibold mb-1">What this run spent</div>
    <div class="text-sm text-gray-700"><b>${c.aiCalls}</b> AI call${c.aiCalls === 1 ? '' : 's'} made${tokenText ? ' · ' + tokenText : ''}${c.aiSkipped ? html` · <b>${c.aiSkipped}</b> AI step${c.aiSkipped === 1 ? '' : 's'} skipped (no call made)` : null}</div>
    <div class="text-sm text-gray-700"><b>${c.freeSteps}</b> deterministic step${c.freeSteps === 1 ? '' : 's'} completed with no AI call — ${c.freeSteps === 1 ? 'that is 1 paid call the deterministic path avoided' : 'those are ' + c.freeSteps + ' paid calls the deterministic path avoided'}.</div>
    ${c.aiCalls === 0 && c.freeSteps > 0 ? html`<div class="text-xs text-gray-500 mt-1">Handled entirely by rules, with no AI spend.</div>` : null}
  </div>`;
};
